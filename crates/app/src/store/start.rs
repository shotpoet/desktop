//! 存储的「start」部分：项目列表、起始页新建项目、项目改名与删除、技能与风格、偏好记忆，写成 `impl AppStore` 的方法

use std::path::PathBuf;

use shotpoet_core::agent::{AgentSkill, AgentStyle, Attachment, MessageInput, Preference, Project, ProjectPatch};
use shotpoet_core::api::{Error, models::Model};

use super::*;

/// 起始页与项目管理的状态
#[derive(Default)]
pub struct StartState {
    /// 选择新页面后，旧的创建请求只更新项目列表
    pub(crate) navigation: u64,
    pub(super) loading: Option<Task<()>>,
    /// 项目列表读到过一次（成功或失败）
    pub loaded: bool,
    pub failed: bool,
    pub skills: Vec<AgentSkill>,
    pub models: Vec<Model>,
    /// 风格库，没读到前为 `None`
    pub styles: Option<Vec<AgentStyle>>,
    pub styles_failed: bool,
    /// 正在新建空白画布或 Agent 项目
    pub creating: bool,
    /// 起始输入框正在发送
    pub sending: bool,
    /// 有自带渠道（项目设置里才显示「使用自带渠道」）
    pub own_channels: bool,
}

/// 起始输入框发出的内容
#[derive(Default)]
pub struct StartInput {
    pub text: String,
    pub skill: String,
    pub style: String,
    pub image_model: String,
    pub video_model: String,
    pub files: Vec<PathBuf>,
}

/// 本机文件的类型：`image`、`video`、`audio`、`text`，与上限（字节）
pub fn file_kind(path: &std::path::Path) -> Option<(&'static str, &'static str, u64)> {
    let ext = path.extension()?.to_string_lossy().to_lowercase();

    Some(match ext.as_str() {
        "png" => ("image", "image/png", 20 << 20),
        "jpg" | "jpeg" => ("image", "image/jpeg", 20 << 20),
        "webp" => ("image", "image/webp", 20 << 20),
        "mp4" => ("video", "video/mp4", 30 << 20),
        "webm" => ("video", "video/webm", 30 << 20),
        "mp3" => ("audio", "audio/mpeg", 30 << 20),
        "wav" => ("audio", "audio/wav", 30 << 20),
        "ogg" => ("audio", "audio/ogg", 30 << 20),
        "txt" => ("text", "text/plain", 1 << 20),
        "md" => ("text", "text/markdown", 1 << 20),
        _ => return None,
    })
}

/// 完成回调推迟到存储更新结束之后执行：回调里会再改存储或别的视图，不能在存储更新期间进行
fn later<A: 'static>(done: impl FnOnce(A, &mut App) + 'static) -> impl FnOnce(A, &mut App) + 'static {
    move |arg, cx| cx.defer(move |cx| done(arg, cx))
}

/// 项目名称取自开场消息的第一行，至多 40 个字符
pub fn project_name(text: &str) -> String {
    let line = text.lines().next().unwrap_or_default().trim();

    if line.chars().count() > 40 { format!("{}…", line.chars().take(39).collect::<String>().trim_end()) } else { line.to_owned() }
}

impl AppStore {
    /// 重新读取项目列表
    pub fn reload_projects(&mut self, cx: &mut Context<Self>) {
        self.load_projects(cx);
    }

    /// 动作失败的提示：走共用的提示条
    pub fn toast(&mut self, text: String, cx: &mut Context<Self>) {
        crate::ui::toast::error(cx, text);
    }

    fn project_created(&mut self, result: Result<Project, Error>, done: impl FnOnce(String, &mut App), cx: &mut Context<Self>) {
        cx.notify();
        match result {
            Ok(project) => {
                let key = project.key.clone();
                self.projects.retain(|item| item.key != key);
                self.projects.insert(0, project);
                self.refresh_if_loading(cx);
                done(key, cx);
            }
            Err(Error::Unauthorized) => cx.emit(SessionExpired),
            Err(error) => self.toast(error_text(&error, "agent.projects.createFailed"), cx),
        }
    }

    fn refresh_if_loading(&mut self, cx: &mut Context<Self>) {
        if self.start.loading.is_some() {
            self.load_projects(cx);
        }
    }

    /// 新建空白 Agent 项目并打开
    pub fn create_blank_project(&mut self, done: impl FnOnce(&str, &mut App) + 'static, cx: &mut Context<Self>) {
        if !self.agent_available() || self.start.creating || self.start.sending {
            return;
        }

        let origin = cx.weak_entity();
        let navigation = self.start.navigation;
        let done = later(move |key: String, cx: &mut App| {
            if origin.upgrade().is_some_and(|store| store.read(cx).start.navigation == navigation) {
                done(&key, cx);
            }
        });
        self.start.creating = true;
        cx.notify();

        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.create_project(&t("agent.projects.untitled")).await }).await;
            let _ = this.update(cx, |this, cx| {
                this.start.creating = false;
                this.project_created(result.unwrap_or_else(|_| Err(Error::Server(t("agent.projects.createFailed")))), done, cx);
            });
        })
        .detach();
    }

    /// 起始输入框发送：新建项目（名称取第一行文字），按所选模型与风格写入设置，新建对话并发出这条消息，随后打开项目
    pub fn start_project(
        &mut self,
        input: StartInput,
        skill_name: String,
        done: impl FnOnce(&str, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        let done = later(move |key: String, cx: &mut App| done(&key, cx));
        if !self.agent_available() || self.start.sending || self.start.creating {
            return;
        }

        self.start.sending = true;
        cx.notify();

        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move {
                let name = project_name(&input.text);
                let project = client.create_project(if name.is_empty() { &skill_name } else { &name }).await?;

                let patch = ProjectPatch {
                    image_model: (!input.image_model.is_empty() && input.image_model != "auto"
                        || !input.video_model.is_empty() && input.video_model != "auto")
                        .then(|| if input.image_model.is_empty() { "auto".to_owned() } else { input.image_model.clone() }),
                    video_model: (!input.image_model.is_empty() && input.image_model != "auto"
                        || !input.video_model.is_empty() && input.video_model != "auto")
                        .then(|| if input.video_model.is_empty() { "auto".to_owned() } else { input.video_model.clone() }),
                    style: (!input.style.is_empty()).then(|| input.style.clone()),
                    ..Default::default()
                };

                // 设置写不进去（如所选风格已停用）时删掉刚建的空项目，重试不会留下多个空项目
                if (patch.image_model.is_some() || patch.style.is_some())
                    && let Err(error) = client.update_project(&project.key, &patch).await
                {
                    let _ = client.delete_project(&project.key).await;
                    return Err(error);
                }

                let session = client.create_session(&project.key, "").await?;
                let mut attachments = Vec::new();

                for path in &input.files {
                    let Some((_, mime, _)) = file_kind(path) else { continue };
                    let data = std::fs::read(path).map_err(|error| Error::Server(error.to_string()))?;
                    let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();

                    attachments.push(Attachment { name, mime: mime.to_owned(), data });
                }

                let message = MessageInput { text: input.text.clone(), skill: input.skill.clone(), ..Default::default() };
                client.post_message(&session.key, &message, attachments).await?;

                Ok::<_, Error>(project)
            })
            .await;

            let _ = this.update(cx, |this, cx| {
                this.start.sending = false;
                this.project_created(result.unwrap_or_else(|_| Err(Error::Server(t("agent.projects.createFailed")))), done, cx);
            });
        })
        .detach();
    }

    /// 项目改名：改名会更新修改时间，项目移到最前；`done` 带回是否成功
    pub fn rename_project(&mut self, key: &str, name: String, done: impl FnOnce(bool, &mut App) + 'static, cx: &mut Context<Self>) {
        let done = later(done);
        let client = self.client.clone();
        let key = key.to_owned();
        let name_for_board = name.clone();

        cx.spawn(async move |this, cx| {
            let target = key.clone();
            let result = shotpoet_core::spawn(async move {
                client.update_project(&target, &ProjectPatch { name: Some(name), ..Default::default() }).await
            })
            .await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Ok(project)) => {
                    if this.project.as_deref() == Some(key.as_str()) {
                        this.rename_current(&name_for_board);
                    }
                    let previous = this.project_of(&key);
                    this.projects.retain(|item| item.key != key);
                    this.projects.insert(0, merge_project(project, previous));
                    this.refresh_if_loading(cx);
                    cx.notify();
                    done(true, cx);
                }
                Ok(Err(error)) => {
                    this.toast(error_text(&error, "agent.projects.renameFailed"), cx);
                    done(false, cx);
                }
                Err(_) => done(false, cx),
            });
        })
        .detach();
    }

    fn project_of(&self, key: &str) -> Option<Project> {
        self.projects.iter().find(|project| project.key == key).cloned()
    }

    /// 删除项目；删除的是当前项目时清空当前选择
    pub fn delete_project(&mut self, key: &str, done: impl FnOnce(bool, &mut App) + 'static, cx: &mut Context<Self>) {
        let done = later(done);
        let client = self.client.clone();
        let key = key.to_owned();

        cx.spawn(async move |this, cx| {
            let target = key.clone();
            let result = shotpoet_core::spawn(async move { client.delete_project(&target).await }).await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Ok(())) => {
                    this.projects.retain(|item| item.key != key);
                    this.refresh_if_loading(cx);
                    if this.project.as_deref() == Some(key.as_str()) {
                        this.clear_project(cx);
                    }
                    this.discard_conversation(super::chat::Conversation { project: key, session: String::new() }, cx);
                    cx.notify();
                    done(true, cx);
                }
                Ok(Err(error)) => {
                    this.toast(error_text(&error, "agent.projects.deleteFailed"), cx);
                    done(false, cx);
                }
                Err(_) => done(false, cx),
            });
        })
        .detach();
    }

    /// 离开项目：清空当前项目、对话与工作台
    pub fn clear_project(&mut self, cx: &mut Context<Self>) {
        self.reset_project(None, cx);
    }

    /// 在项目里新建对话：已打开的项目直接切到新对话，其他项目打开工作台（对话按最近更新排列，新对话排在最前）
    pub fn new_session_in(&mut self, key: &str, done: impl FnOnce(&mut App) + 'static, cx: &mut Context<Self>) {
        if !self.agent_available() {
            return;
        }
        let done = later(move |_: (), cx: &mut App| done(cx));
        if self.project.as_deref() == Some(key) {
            self.create_session(cx);
            done((), cx);
            return;
        }

        let client = self.client.clone();
        let key = key.to_owned();
        let epoch = self.epoch;

        cx.spawn(async move |this, cx| {
            let target = key.clone();
            let result = shotpoet_core::spawn(async move { client.create_session(&target, "").await }).await;
            let _ = this.update(cx, |this, cx| {
                if this.epoch != epoch {
                    return;
                }
                match result {
                    Ok(Ok(_)) => {
                        this.select_project(&key, cx);
                        done((), cx);
                    }
                    Ok(Err(error)) => this.toast(error_text(&error, "agent.chat.createFailed"), cx),
                    Err(_) => {}
                }
            });
        })
        .detach();
    }

    /// 读取技能、风格与账户是否有自带渠道，起始页与项目设置用
    pub fn load_start(&mut self, cx: &mut Context<Self>) {
        if !self.agent_available() {
            return;
        }
        let client = self.client.clone();

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move {
                let skills = client.skills().await.unwrap_or_default();
                let channels = client.channels().await.map(|items| !items.is_empty()).unwrap_or(false);
                let models = client.models().await.unwrap_or_default();

                (skills, channels, models)
            })
            .await;

            let _ = this.update(cx, |this, cx| {
                if let Ok((skills, channels, models)) = result {
                    this.start.skills = skills;
                    this.start.models = models;
                    this.start.own_channels = channels;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 读取风格库；已读到时不重复读取
    pub fn load_styles(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.start.styles.is_some() && !force {
            return;
        }

        self.start.styles_failed = false;
        let client = self.client.clone();

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.styles().await }).await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(styles)) => {
                        this.start.styles = Some(styles);
                        this.prefetch_covers(cx);
                    }
                    _ => this.start.styles_failed = true,
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 读取风格封面与项目封面这类站内预览图
    pub fn prefetch_paths(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        for path in paths {
            if path.is_empty() || !self.images.claim(&path) {
                continue;
            }

            let client = self.client.clone();
            let key = path.clone();

            cx.spawn(async move |this, cx| {
                let result = shotpoet_core::spawn(async move { client.bytes(&key).await }).await;
                let image = match result {
                    Ok(Ok((bytes, content_type))) => images::decode(bytes, content_type.as_deref()),
                    _ => None,
                };

                let _ = this.update(cx, |this, cx| {
                    this.images.finish(&path, image);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    fn prefetch_covers(&mut self, cx: &mut Context<Self>) {
        let paths = self.start.styles.iter().flatten().map(|style| style.cover.clone()).collect();
        self.prefetch_paths(paths, cx);
    }

    /// 项目列表封面：最近的至多四张产物
    pub fn prefetch_project_covers(&mut self, cx: &mut Context<Self>) {
        let paths = self.projects.iter().flat_map(|project| project.covers.iter().filter_map(|output| output.image.clone())).collect();
        self.prefetch_paths(paths, cx);
    }

    /// 偏好记忆
    pub fn load_preferences(&mut self, done: impl FnOnce(Option<Vec<Preference>>, &mut App) + 'static, cx: &mut Context<Self>) {
        let done = later(done);
        let client = self.client.clone();

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.preferences().await }).await;
            let _ = this.update(cx, |_, cx| done(result.ok().and_then(Result::ok), cx));
        })
        .detach();
    }

    pub fn remove_preference(&mut self, key: &str, done: impl FnOnce(bool, &mut App) + 'static, cx: &mut Context<Self>) {
        let done = later(done);
        let client = self.client.clone();
        let key = key.to_owned();

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.delete_preference(&key).await }).await;
            let _ = this.update(cx, |this, cx| {
                let ok = matches!(result, Ok(Ok(())));
                if !ok {
                    this.toast(t("agent.preferences.removeFailed"), cx);
                }
                done(ok, cx);
            });
        })
        .detach();
    }

    /// 保存项目默认的画幅、分辨率与自带渠道，写回当前工作台；`episode` 给出时只改这一集（与项目相同时保存为沿用项目）
    pub fn save_project_settings(
        &mut self,
        ratio: String,
        resolution: String,
        own_channel: Option<bool>,
        done: impl FnOnce(bool, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        let done = later(done);
        let Some(key) = self.project.clone() else { return };
        let client = self.client.clone();

        cx.spawn(async move |this, cx| {
            let patch = ProjectPatch { ratio: Some(ratio), resolution: Some(resolution), own_channel, ..Default::default() };
            let result = shotpoet_core::spawn(async move { client.update_project(&key, &patch).await }).await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Ok(project)) => {
                    if let Some(board) = this.board.as_mut() {
                        board.project.ratio = project.ratio.clone();
                        board.project.resolution = project.resolution.clone();
                        if let Some(own) = own_channel {
                            board.project.own_channel = own;
                        }
                    }
                    cx.notify();
                    done(true, cx);
                }
                Ok(Err(error)) => {
                    this.toast(error_text(&error, "agent.workspace.settingsFailed"), cx);
                    done(false, cx);
                }
                Err(_) => done(false, cx),
            });
        })
        .detach();
    }

    /// 保存一集的画幅与分辨率：与项目相同时保存为沿用项目
    pub fn save_episode_settings(
        &mut self,
        episode: &str,
        ratio: String,
        resolution: String,
        done: impl FnOnce(bool, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        let done = later(done);
        let client = self.client.clone();
        let key = episode.to_owned();
        let (project_ratio, project_resolution) =
            self.board.as_ref().map(|board| (board.project.ratio.clone(), board.project.resolution.clone())).unwrap_or_default();
        let ratio = if ratio == project_ratio { String::new() } else { ratio };
        let resolution = if resolution == project_resolution { String::new() } else { resolution };

        cx.spawn(async move |this, cx| {
            let target = key.clone();
            let (patch_ratio, patch_resolution) = (ratio.clone(), resolution.clone());
            let result = shotpoet_core::spawn(async move {
                client
                    .update_episode(
                        &target,
                        &shotpoet_core::agent::EpisodeSettings {
                            ratio: Some(patch_ratio),
                            resolution: Some(patch_resolution),
                            ..Default::default()
                        },
                    )
                    .await
            })
            .await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Ok(())) => {
                    if let Some(episode) = this.board.as_mut().and_then(|board| board.episodes.iter_mut().find(|item| item.key == key)) {
                        episode.ratio = (!ratio.is_empty()).then(|| ratio.clone());
                        episode.resolution = (!resolution.is_empty()).then(|| resolution.clone());
                    }
                    cx.notify();
                    done(true, cx);
                }
                Ok(Err(error)) => {
                    this.toast(error_text(&error, "agent.workspace.settingsFailed"), cx);
                    done(false, cx);
                }
                Err(_) => done(false, cx),
            });
        })
        .detach();
    }

    /// 当前工作台项目的名称与默认规格
    pub fn current_project(&self) -> Option<&shotpoet_core::agent::ProjectDetail> {
        self.board.as_ref().map(|board| &board.project)
    }

    /// 改当前项目的名称后写回工作台与列表
    pub fn rename_current(&mut self, name: &str) {
        if let Some(board) = self.board.as_mut() {
            board.project.name = name.to_owned();
        }
    }
}

/// 改名接口只返回项目的基本字段，封面等沿用原项目
fn merge_project(mut next: Project, old: Option<Project>) -> Project {
    if let Some(old) = old {
        if next.covers.is_empty() {
            next.covers = old.covers;
        }
        if next.assets == 0 {
            next.assets = old.assets;
        }
    }

    next
}

/// 失败提示：服务端给出原因时显示原因，否则用默认文案
pub fn error_text(error: &Error, fallback: &str) -> String {
    let message = error.to_string();

    match error {
        Error::Server(_) | Error::Status { .. } | Error::RateLimited { .. } | Error::PaymentRequired { .. } if !message.is_empty() => {
            translate_server(&message)
        }
        _ => t(fallback),
    }
}
