//! 存储的「storyboard」部分：故事板的状态与云端动作，写成 `impl AppStore` 的方法；
//! 修改段落、集与项目设置时先改本地再请求，失败时恢复并给出提示

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::PathBuf;

use shotpoet_core::agent::MediaSource;
use shotpoet_core::agent::{Mention, MessageInput, ProjectPatch, SegmentQuote, ShotContentPatch, ShotSettings};
use shotpoet_core::api::models::Model;

use super::*;
use crate::i18n::{t, t_with, translate_server};
use crate::stages::storyboard::logic;

mod transfer;

/// 故事板的状态
#[derive(Default)]
pub struct StoryboardState {
    /// 视频模型目录
    pub models: Vec<Model>,
    models_loading: bool,
    /// 段落按当前设置的报价，以段落标识为键；还没读到或读取失败时为空
    pub quotes: Option<HashMap<String, SegmentQuote>>,
    pub quote_failed: bool,
    quote_id: u64,
    saving: usize,
    project_epoch: u64,
    /// 正在发起生成的段落
    pub launching: HashSet<String>,
    /// 正在发送到画布的段落
    pub sending_to_canvas: HashSet<String>,
    /// 资源库里的视频（从资源库选择视频时用），没读到时为空
    pub library: Option<Vec<LibraryVideo>>,
    /// 同步按钮正在发送
    pub syncing: bool,
    /// 视频上传或加入中的段落
    pub uploading: HashSet<String>,
    /// 正在更换站位图或视频版本的段落
    pub adopting: HashSet<String>,
    /// 聊天里定位到段落的请求：段落标识与序号，故事板读取后清空
    pub focus: Option<(String, u64)>,
    focus_id: u64,
    /// 提示条：序号与文字
    pub notice: Option<(u64, String)>,
    notice_id: u64,
}

impl StoryboardState {
    pub(super) fn reset_requests(&mut self) {
        self.project_epoch = self.project_epoch.wrapping_add(1);
        self.saving = 0;
        self.quotes = None;
        self.quote_failed = false;
        self.syncing = false;
        self.launching.clear();
        self.uploading.clear();
        self.adopting.clear();
    }

    fn invalidate_quotes(&mut self) {
        self.quote_id = self.quote_id.wrapping_add(1);
        self.quotes = None;
        self.quote_failed = false;
    }

    fn saving_settings(&mut self) {
        self.saving += 1;
        self.invalidate_quotes();
    }
}

/// 资源库里的一个视频：`id` 是资源库的文件名，`poster` 是封面的站内地址
#[derive(Clone, Debug)]
pub struct LibraryVideo {
    pub id: String,
    pub poster: Option<String>,
}

/// 接口的失败原因：站点给出了原因时用它（英文提示按界面语言翻译），否则用 `fallback`
pub fn failure_text(error: &Error, fallback: &str) -> String {
    match error {
        Error::Status { message, .. } if !message.is_empty() => translate_server(message),
        Error::Server(message) if !message.is_empty() => translate_server(message),
        _ => fallback.to_owned(),
    }
}

impl AppStore {
    fn shot_mut(&mut self, key: &str) -> Option<&mut shotpoet_core::agent::Shot> {
        self.board.as_mut()?.shots.iter_mut().find(|shot| shot.key == key)
    }

    /// 在后台执行云端请求，完成后回到界面线程处理结果
    fn run<T: Send + 'static>(
        &mut self,
        cx: &mut Context<Self>,
        request: impl Future<Output = Result<T, Error>> + Send + 'static,
        done: impl FnOnce(&mut AppStore, Result<T, Error>, &mut Context<AppStore>) + 'static,
    ) {
        let project_epoch = self.storyboard.project_epoch;
        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(request).await.unwrap_or_else(|_| Err(Error::Server(String::new())));
            let _ = this.update(cx, |this, cx| {
                if this.storyboard.project_epoch != project_epoch {
                    return;
                }

                done(this, result, cx);
            });
        })
        .detach();
    }

    /// 显示一条提示，三秒后自动消失
    pub fn sb_toast(&mut self, text: String, cx: &mut Context<Self>) {
        self.storyboard.notice_id += 1;
        let id = self.storyboard.notice_id;
        self.storyboard.notice = Some((id, text));
        cx.notify();

        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(3000)).await;
            let _ = this.update(cx, |this, cx| {
                if this.storyboard.notice.as_ref().is_some_and(|(current, _)| *current == id) {
                    this.storyboard.notice = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 读取视频模型目录
    pub fn sb_load_models(&mut self, cx: &mut Context<Self>) {
        if self.storyboard.models_loading || !self.storyboard.models.is_empty() {
            return;
        }

        self.storyboard.models_loading = true;
        let client = self.client.clone();

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.models().await }).await;
            let _ = this.update(cx, |this, cx| {
                this.storyboard.models_loading = false;

                if let Ok(Ok(models)) = result {
                    this.storyboard.models = models;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn settings_saved(&mut self, cx: &mut Context<Self>) {
        self.storyboard.saving -= 1;
        if self.storyboard.saving == 0 {
            self.check_board(cx);
            self.requote(cx);
        }
        cx.notify();
    }

    /// 只采用最新一轮报价，保存设置期间停用生成操作
    pub fn requote(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.project.clone() else { return };
        let client = self.client.clone();

        if self.storyboard.saving > 0 || self.board.is_none() {
            return;
        }
        self.storyboard.invalidate_quotes();
        let id = self.storyboard.quote_id;
        cx.notify();

        self.run(cx, async move { client.quote_segments(&project).await }, move |this, result, cx| {
            if this.storyboard.quote_id != id {
                return;
            }

            if matches!(result, Err(Error::Unauthorized)) {
                cx.emit(SessionExpired);
            }
            this.storyboard.quote_failed = result.is_err();
            this.storyboard.quotes = result.ok().map(|list| list.into_iter().map(|quote| (quote.shot.clone(), quote)).collect());
            cx.notify();
        });
    }

    /// 修改段落：先改本地再请求，失败时恢复改过的字段并提示；`done` 收到是否保存成功
    pub fn save_shot(
        &mut self,
        key: &str,
        patch: ShotContentPatch,
        failure: String,
        done: impl FnOnce(bool, &mut AppStore, &mut Context<AppStore>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(previous) = self.board.as_ref().and_then(|board| board.shots.iter().find(|shot| shot.key == key)).cloned() else {
            return done(false, self, cx);
        };
        let reprices = patch.seconds.is_some() || patch.prompt.is_some() || patch.assets.is_some() || patch.scene.is_some();
        if reprices {
            self.storyboard.saving_settings();
        }
        if let Some(shot) = self.shot_mut(key) {
            logic::apply_patch(shot, &patch);
        }
        cx.notify();

        let client = self.client.clone();
        let target = key.to_owned();
        let sent = patch.clone();
        let key = key.to_owned();

        self.run(cx, async move { client.update_shot(&target, &sent).await }, move |this, result, cx| {
            if reprices {
                this.settings_saved(cx);
            } else if result.is_ok() {
                this.check_board(cx);
            }
            match result {
                Ok(()) => done(true, this, cx),
                Err(error) => {
                    if let Some(shot) = this.shot_mut(&key) {
                        let restore = logic::restore_patch(&patch, &previous, shot);

                        logic::apply_patch(shot, &restore);
                    }
                    this.toast(failure_text(&error, &failure), cx);
                    done(false, this, cx);
                }
            }
        });
    }

    /// 修改段落自选的视频模型与分辨率：成功后重新报价
    pub fn save_shot_settings(&mut self, key: &str, settings: ShotSettings, cx: &mut Context<Self>) {
        let Some(previous) = self.board.as_ref().and_then(|board| board.shots.iter().find(|shot| shot.key == key)).cloned() else { return };

        self.storyboard.saving_settings();
        if let Some(shot) = self.shot_mut(key) {
            if let Some(model) = &settings.video_model {
                shot.video_model = Some(model.clone());
            }
            if let Some(resolution) = &settings.resolution {
                shot.resolution = Some(resolution.clone());
            }
        }
        cx.notify();

        let client = self.client.clone();
        let target = key.to_owned();
        let key = key.to_owned();

        let sent = settings.clone();
        self.run(cx, async move { client.update_shot_settings(&target, &sent).await }, move |this, result, cx| {
            this.settings_saved(cx);
            if let Err(error) = result {
                if let Some(shot) = this.shot_mut(&key) {
                    if settings.video_model.is_some() && shot.video_model == settings.video_model {
                        shot.video_model = previous.video_model;
                    }
                    if settings.resolution.is_some() && shot.resolution == settings.resolution {
                        shot.resolution = previous.resolution;
                    }
                }
                this.toast(failure_text(&error, &t("agent.storyboard.shotSettingsFailed")), cx);
            }
        });
    }

    /// 修改项目的视频模型、比例、分辨率与段落是否统一设置：成功后重新报价
    pub fn save_video_settings(&mut self, patch: ProjectPatch, cx: &mut Context<Self>) {
        let Some(project) = self.project.clone() else { return };
        let Some(previous) = self.board.as_ref().map(|board| board.project.clone()) else { return };

        self.storyboard.saving_settings();
        if let Some(board) = self.board.as_mut() {
            if let Some(value) = &patch.video_model {
                board.project.video_model = value.clone();
            }
            if let Some(value) = &patch.ratio {
                board.project.ratio = value.clone();
            }
            if let Some(value) = &patch.resolution {
                board.project.resolution = value.clone();
            }
            if let Some(value) = patch.segment_locked {
                board.project.segment_locked = value;
            }
        }
        cx.notify();

        let client = self.client.clone();

        let sent = patch.clone();
        self.run(cx, async move { client.update_project(&project, &sent).await }, move |this, result, cx| {
            this.settings_saved(cx);
            if let Err(error) = result {
                if let Some(board) = this.board.as_mut() {
                    let current = &mut board.project;
                    if patch.video_model.as_ref() == Some(&current.video_model) {
                        current.video_model = previous.video_model;
                    }
                    if patch.ratio.as_ref() == Some(&current.ratio) {
                        current.ratio = previous.ratio;
                    }
                    if patch.resolution.as_ref() == Some(&current.resolution) {
                        current.resolution = previous.resolution;
                    }
                    if patch.segment_locked == Some(current.segment_locked) {
                        current.segment_locked = previous.segment_locked;
                    }
                }
                this.toast(failure_text(&error, &t("agent.storyboard.settingsFailed")), cx);
            }
        });
    }

    /// 在一集的第 `index` 个位置插入空段落，成功后重新读取工作台并交回新段落的标识
    pub fn add_segment(
        &mut self,
        episode: &str,
        index: usize,
        done: impl FnOnce(Option<String>, &mut AppStore, &mut Context<AppStore>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let client = self.client.clone();
        let episode = episode.to_owned();

        self.run(cx, async move { client.add_segment(&episode, index).await }, move |this, result, cx| match result {
            Ok(key) => {
                this.reload_board_then(cx, move |this, cx| done(Some(key), this, cx));
            }
            Err(error) => {
                this.toast(failure_text(&error, &t("agent.storyboard.addSegmentFailed")), cx);
                done(None, this, cx);
            }
        });
    }

    /// 重新读取工作台，读到后再执行 `then`
    pub fn reload_board_then(&mut self, cx: &mut Context<Self>, then: impl FnOnce(&mut AppStore, &mut Context<AppStore>) + 'static) {
        let Some(project) = self.project.clone() else { return };
        let client = self.client.clone();

        self.run(cx, async move { client.workspace(&project).await }, move |this, result, cx| {
            if let Ok(board) = result {
                this.board = Some(board);
                this.rebuild_sources();
                this.prefetch(cx);
            }

            then(this, cx);
            cx.notify();
        });
    }

    /// 按给出的顺序排列一集的段落，失败时恢复
    pub fn reorder_shots(&mut self, episode: &str, keys: Vec<String>, cx: &mut Context<Self>) {
        let Some(board) = self.board.as_mut() else { return };
        let previous = board.shots.clone();

        logic::apply_order(&mut board.shots, episode, &keys);
        cx.notify();

        let client = self.client.clone();
        let episode = episode.to_owned();

        self.run(cx, async move { client.reorder_shots(&episode, &keys).await }, move |this, result, cx| match result {
            Ok(()) => this.check_board(cx),
            Err(error) => {
                if let Some(board) = this.board.as_mut() {
                    board.shots = previous;
                }
                this.toast(failure_text(&error, &t("agent.storyboard.reorderFailed")), cx);
            }
        });
    }

    /// 删除段落：服务端删除成功后同集其后的段落依次前移，`done` 收到是否删除成功
    pub fn delete_shot(
        &mut self,
        key: &str,
        done: impl FnOnce(bool, &mut AppStore, &mut Context<AppStore>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let client = self.client.clone();
        let target = key.to_owned();
        let key = key.to_owned();

        self.run(cx, async move { client.delete_shot(&target).await }, move |this, result, cx| match result {
            Ok(()) => {
                if let Some(board) = this.board.as_mut() {
                    logic::remove_shot(&mut board.shots, &key);
                    this.selection.prune(board);
                }
                this.reload_board(cx);
                done(true, this, cx);
            }
            Err(error) => {
                this.toast(failure_text(&error, &t("agent.storyboard.deleteSegmentFailed")), cx);
                done(false, this, cx);
            }
        });
    }

    /// 在第 `index` 个位置插入新的一集，成功后交回它的标识
    pub fn sb_insert_episode(
        &mut self,
        index: usize,
        done: impl FnOnce(Option<String>, &mut AppStore, &mut Context<AppStore>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project.clone() else { return };
        let client = self.client.clone();

        self.run(cx, async move { client.insert_episode(&project, index, "").await }, move |this, result, cx| match result {
            Ok(episode) => {
                let key = episode.key.clone();

                if let Some(board) = this.board.as_mut() {
                    logic::insert_episode_at(&mut board.episodes, episode, index);
                }
                this.reload_board(cx);
                done(Some(key), this, cx);
            }
            Err(error) => {
                this.toast(failure_text(&error, &t("agent.storyboard.addEpisodeFailed")), cx);
                done(None, this, cx);
            }
        });
    }

    pub fn sb_reorder_episodes(&mut self, keys: Vec<String>, cx: &mut Context<Self>) {
        let Some(project) = self.project.clone() else { return };
        let Some(board) = self.board.as_mut() else { return };
        let previous = board.episodes.clone();

        board.episodes.sort_by_key(|episode| keys.iter().position(|key| key == &episode.key).unwrap_or(usize::MAX));
        for (position, episode) in board.episodes.iter_mut().enumerate() {
            episode.number = position as i64 + 1;
        }
        cx.notify();

        let client = self.client.clone();

        self.run(cx, async move { client.reorder_episodes(&project, &keys).await }, move |this, result, cx| match result {
            Ok(()) => this.check_board(cx),
            Err(error) => {
                if let Some(board) = this.board.as_mut() {
                    board.episodes = previous;
                }
                this.toast(failure_text(&error, &t("agent.storyboard.reorderEpisodesFailed")), cx);
            }
        });
    }

    /// 删除一集：成功后移除它的段落并重新读取工作台，`done` 收到是否删除成功
    pub fn sb_delete_episode(
        &mut self,
        key: &str,
        done: impl FnOnce(bool, &mut AppStore, &mut Context<AppStore>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let client = self.client.clone();
        let target = key.to_owned();
        let key = key.to_owned();

        self.run(cx, async move { client.delete_episode(&target).await }, move |this, result, cx| match result {
            Ok(()) => {
                if let Some(board) = this.board.as_mut() {
                    board.episodes.retain(|item| item.key != key);
                    board.episodes.sort_by_key(|item| item.number);
                    for (position, item) in board.episodes.iter_mut().enumerate() {
                        item.number = position as i64 + 1;
                    }
                    board.shots.retain(|shot| shot.episode != key);
                    this.selection.prune(board);
                }
                this.reload_board(cx);
                done(true, this, cx);
            }
            Err(error) => {
                this.toast(failure_text(&error, &t("agent.storyboard.deleteEpisodeFailed")), cx);
                done(false, this, cx);
            }
        });
    }

    /// 采用站位图或视频版本，失败时只恢复本次改动的采用状态
    pub fn adopt_media(&mut self, shot: &str, media: &str, cx: &mut Context<Self>) {
        if !self.agent_available()
            || self.storyboard.launching.contains(shot)
            || self.storyboard.uploading.contains(shot)
            || self.storyboard.adopting.contains(shot)
        {
            return;
        }
        let Some(board) = self.board.as_ref() else { return };
        let Some(item) = board.shots.iter().find(|item| item.key == shot) else { return };
        let Some(version) = item.media.iter().find(|version| version.key == media) else { return };
        if version.adopted {
            return;
        }
        if version.status != "ready"
            || logic::media_view(board, version, &self.assets.paths).is_none()
            || board.media_output(version).is_some_and(|output| output.deleted_at.is_some() || self.assets.missing.contains(&output.id))
        {
            return self.toast(t("agent.storyboard.versionUnavailable"), cx);
        }
        let kind = version.kind.clone();
        let previous = item.media.iter().filter(|m| m.kind == kind && m.adopted).map(|m| m.key.clone()).collect::<Vec<_>>();
        let key = media.to_owned();

        self.storyboard.adopting.insert(shot.to_owned());
        self.storyboard.saving_settings();
        if let Some(item) = self.shot_mut(shot) {
            logic::set_adopted(item, &key);
        }
        cx.notify();

        let client = self.client.clone();
        let target = shot.to_owned();
        let shot = shot.to_owned();

        let sent = key.clone();
        self.run(cx, async move { client.adopt_shot_media(&target, &sent).await }, move |this, result, cx| {
            this.storyboard.adopting.remove(&shot);
            if let Err(error) = result {
                if let Some(item) = this.shot_mut(&shot)
                    && item.media.iter().any(|m| m.key == key && m.adopted)
                {
                    for version in item.media.iter_mut().filter(|m| m.kind == kind) {
                        version.adopted = previous.contains(&version.key);
                    }
                }
                this.toast(failure_text(&error, &t("agent.storyboard.adoptFailed")), cx);
            }
            this.settings_saved(cx);
        });
    }

    /// 上传一段视频并直接采用：只接受 MP4 与 WebM，100 MB 以内
    pub fn upload_video(&mut self, shot: &str, path: PathBuf, cx: &mut Context<Self>) {
        let mime = match path.extension().and_then(|ext| ext.to_str()).map(str::to_lowercase).as_deref() {
            Some("mp4") => "video/mp4",
            Some("webm") => "video/webm",
            _ => return self.toast(t("agent.storyboard.unsupportedVideo"), cx),
        };

        if std::fs::metadata(&path).map(|meta| meta.len() > 100 << 20).unwrap_or(false) {
            return self.toast(t("agent.storyboard.videoTooLarge"), cx);
        }

        self.storyboard.uploading.insert(shot.to_owned());
        cx.notify();

        let client = self.client.clone();
        let target = shot.to_owned();
        let shot = shot.to_owned();
        let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| "video".to_owned());

        self.run(
            cx,
            async move {
                let bytes = std::fs::read(&path)?;

                client.add_shot_media(&target, "video", &MediaSource::File { name, mime: mime.to_owned(), bytes }).await
            },
            move |this, result, cx| this.finish_attach(&shot, result.map(|_| ()), cx),
        );
    }

    /// 把资源库里的视频加入段落并直接采用
    pub fn attach_library_video(&mut self, shot: &str, file: &str, cx: &mut Context<Self>) {
        self.storyboard.uploading.insert(shot.to_owned());
        cx.notify();

        let client = self.client.clone();
        let target = shot.to_owned();
        let shot = shot.to_owned();
        let file = file.to_owned();

        self.run(cx, async move { client.add_shot_media(&target, "video", &MediaSource::Library(file)).await }, move |this, result, cx| {
            this.finish_attach(&shot, result.map(|_| ()), cx)
        });
    }

    fn finish_attach(&mut self, shot: &str, result: Result<(), Error>, cx: &mut Context<Self>) {
        let shot = shot.to_owned();

        match result {
            Ok(()) => self.reload_board_then(cx, move |this, _| {
                this.storyboard.uploading.remove(&shot);
            }),
            Err(error) => {
                self.storyboard.uploading.remove(&shot);
                self.toast(failure_text(&error, &t("agent.storyboard.addVideoFailed")), cx);
            }
        }
    }

    /// 不经计划卡按当前设置生成这些段落的视频：成功后切到写入生成块的对话并重新读取工作台，结束后重新报价
    pub fn generate_segments(&mut self, keys: Vec<String>, expected: i64, cx: &mut Context<Self>) {
        let Some(project) = self.project.clone() else { return };
        let Some(board) = self.board.as_ref() else { return };
        let Some(quotes) = self.storyboard.quotes.as_ref() else { return };
        let index = logic::VideoIndex::build(&self.messages);
        let total = keys.iter().try_fold(0_i64, |sum, key| {
            let shot = board.shots.iter().find(|shot| &shot.key == key)?;
            if shot.status == "skipped"
                || self.storyboard.launching.contains(key)
                || self.storyboard.adopting.contains(key)
                || self.storyboard.uploading.contains(key)
                || matches!(logic::video_state(shot, &index), logic::VideoState::Generating)
            {
                return None;
            }
            sum.checked_add(logic::quote_credits(quotes.get(key))?)
        });
        if keys.is_empty() || total != Some(expected) || logic::credit_short(board, expected).is_some() {
            return;
        }

        self.storyboard.launching.extend(keys.iter().cloned());
        cx.notify();

        let client = self.client.clone();
        let session = self.session.as_ref().map(|session| session.key.clone());
        let launched = keys.clone();
        let epoch = self.epoch;

        self.run(
            cx,
            async move { client.generate_segments(&project, session.as_deref(), &keys, expected).await },
            move |this, result, cx| {
                for key in &launched {
                    this.storyboard.launching.remove(key);
                }

                match result {
                    Ok(_) if this.epoch != epoch => this.reload_board(cx),
                    Ok(session) => {
                        this.reload_board(cx);

                        if !session.is_empty() && this.session.as_ref().map(|current| current.key.as_str()) != Some(session.as_str()) {
                            if this.sessions.iter().any(|item| item.key == session) {
                                this.select_session(&session, cx);
                            }
                        } else {
                            let epoch = this.epoch;
                            let after = this.messages.last().map_or(0, |message| message.seq);
                            this.fetch(epoch, after, cx);
                        }
                    }
                    Err(error) => this.toast(failure_text(&error, &t("agent.storyboard.generateFailed")), cx),
                }

                this.requote(cx);
                cx.notify();
            },
        );
    }

    /// 请 Agent 按最新的剧本更新故事板
    pub fn sync_storyboard(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.session.as_ref().map(|session| session.key.clone()) else { return };

        self.storyboard.syncing = true;
        cx.notify();

        let client = self.client.clone();
        let text = t("agent.storyboard.syncText");

        let epoch = self.epoch;
        self.run(cx, async move { client.send_message(&session, &text).await }, move |this, result, cx| {
            this.storyboard.syncing = false;
            if this.epoch != epoch {
                cx.notify();
                return;
            }

            match result {
                Ok(message) => {
                    if !this.messages.iter().any(|item| item.seq == message.seq) {
                        this.messages.push(message);
                        this.messages.sort_by_key(|message| message.seq);
                    }
                    cx.emit(StoreEvent::ScrollToBottom);
                }
                Err(error) => this.toast(failure_text(&error, &t("agent.storyboard.syncFailed")), cx),
            }

            cx.notify();
        });
    }

    /// 带着这个段落的引用向 Agent 发一条消息
    pub fn ask_agent_about_shot(&mut self, shot: &str, text: String, cx: &mut Context<Self>) {
        let Some(session) = self.session.as_ref().map(|session| session.key.clone()) else { return };
        let text = text.trim().to_owned();

        if text.is_empty() {
            return;
        }

        let client = self.client.clone();
        let input =
            MessageInput { text, mentions: vec![Mention { shot: Some(shot.to_owned()), ..Default::default() }], ..Default::default() };

        let epoch = self.epoch;
        self.run(cx, async move { client.post_message(&session, &input, Vec::new()).await }, move |this, result, cx| match result {
            _ if this.epoch != epoch => {}
            Ok(message) => {
                if !this.messages.iter().any(|item| item.seq == message.seq) {
                    this.messages.push(message);
                    this.messages.sort_by_key(|message| message.seq);
                }
                cx.emit(StoreEvent::ScrollToBottom);
                cx.notify();
            }
            Err(error) => this.toast(failure_text(&error, &t("agent.storyboard.syncFailed")), cx),
        });
    }

    /// 站内文件的播放来源：完整地址与带登录会话的请求头
    pub fn file_source(&self, path: &str) -> (String, Vec<(String, String)>) {
        self.client.file_source(path)
    }
}

impl AppStore {
    /// 把站内文件另存到用户选的位置
    pub fn download_file(&mut self, path: String, name: String, local: bool, cx: &mut Context<Self>) {
        let dir = directories::UserDirs::new()
            .and_then(|dirs| dirs.download_dir().map(|dir| dir.to_path_buf()))
            .unwrap_or_else(std::env::temp_dir);
        let chosen = cx.prompt_for_new_path(&dir, Some(&name));
        let client = self.client.clone();

        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(target))) = chosen.await else { return };
            let result = shotpoet_core::spawn(async move {
                if !local {
                    let (bytes, _) = client.bytes(&path).await?;

                    std::fs::write(&target, bytes)?;
                } else {
                    std::fs::copy(&path, &target)?;
                }

                Ok::<(), Error>(())
            })
            .await;

            if let Ok(Err(error)) = result {
                let _ = this.update(cx, |this, cx| this.toast(failure_text(&error, &t("agent.storyboard.saveFailed")), cx));
            }
        })
        .detach();
    }
}

impl AppStore {
    /// 读取资源库里的视频：每次打开选择面板时重新读取
    pub fn load_library_videos(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();

        self.run(cx, async move { client.uploads().await }, |this, result, cx| {
            let Ok(uploads) = result else { return };
            let videos: Vec<LibraryVideo> = uploads
                .into_iter()
                .filter(|upload| upload.output.kind == shotpoet_core::api::library::MediaKind::Video && upload.output.deleted_at.is_none())
                .map(|upload| LibraryVideo { id: upload.output.id.clone(), poster: upload.output.image.clone() })
                .collect();
            let paths: Vec<String> = videos.iter().filter_map(|video| video.poster.clone()).collect();

            this.storyboard.library = Some(videos);
            this.ensure_images(paths, cx);
            cx.notify();
        });
    }

    /// 读取还没缓存的预览图
    pub fn ensure_images(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        for path in paths {
            let Some(finish) = self.images.request(&path) else { continue };

            let client = self.client.clone();

            cx.spawn(async move |this, cx| {
                let result = shotpoet_core::spawn(async move { client.bytes(&path).await }).await;
                let image = match result {
                    Ok(Ok((bytes, content_type))) => images::decode(bytes, content_type.as_deref()),
                    _ => None,
                };

                let _ = this.update(cx, |this, cx| {
                    if finish(&this.images, image) {
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }
}

impl AppStore {
    /// 请求把故事板定位到某个段落：切到它所在的集、选中它并滚到可见位置，详情块短暂高亮
    pub fn focus_shot(&mut self, key: &str, cx: &mut Context<Self>) {
        self.storyboard.focus_id += 1;
        self.storyboard.focus = Some((key.to_owned(), self.storyboard.focus_id));
        cx.notify();
    }
}

impl AppStore {
    /// 读取视频模型的厂商图标：单色图标按当前深浅色着色后各存一份
    pub fn ensure_model_icons(&mut self, dark: bool, color: Rgba, cx: &mut Context<Self>) {
        let wanted: Vec<(String, String, bool)> = self
            .storyboard
            .models
            .iter()
            .filter_map(|model| model.icon.as_ref())
            .filter(|icon| !icon.url.is_empty())
            .map(|icon| (icon.url.clone(), crate::ui::model_icon::cache_key(&icon.url, icon.mono, dark), icon.mono))
            .collect();

        for (url, key, mono) in wanted {
            if !self.images.claim(&key) {
                continue;
            }

            let client = self.client.clone();
            let fetch = url.clone();

            cx.spawn(async move |this, cx| {
                let result = shotpoet_core::spawn(async move { client.bytes(&fetch).await }).await;
                let image = match result {
                    Ok(Ok((bytes, content_type))) => {
                        let bytes = if mono { crate::ui::model_icon::tint(&bytes, color) } else { bytes };

                        if bytes.windows(4).take(256).any(|window| window == b"<svg") {
                            Some(std::sync::Arc::new(Image::from_bytes(ImageFormat::Svg, bytes)))
                        } else {
                            images::decode(bytes, content_type.as_deref())
                        }
                    }
                    _ => None,
                };

                let _ = this.update(cx, |this, cx| {
                    this.images.finish(&key, image);
                    cx.notify();
                });
            })
            .detach();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{OpenCanvas, failure_text};
    use crate::i18n::translate_server;
    use shotpoet_core::api::Error;

    #[test]
    fn opens_only_a_canvas_slug_with_the_sent_nodes() {
        let target = OpenCanvas::new("rain".into(), vec!["n1".into(), "n2".into()]).unwrap();
        assert_eq!(target.slug, "rain");
        assert_eq!(target.selected, ["n1", "n2"]);
        assert!(OpenCanvas::new("//other.invalid".into(), Vec::new()).is_none());
    }

    #[test]
    fn failure_text_prefers_the_site_reason() {
        let status = Error::Status { status: 409, message: "The segment has an adopted video".into() };
        let empty = Error::Status { status: 500, message: String::new() };

        assert_eq!(failure_text(&status, "fallback"), translate_server("The segment has an adopted video"));
        assert_eq!(failure_text(&empty, "fallback"), "fallback");
        assert_eq!(failure_text(&Error::Server("boom".into()), "fallback"), translate_server("boom"));
    }
}
