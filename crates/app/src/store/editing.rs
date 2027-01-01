//! 存储的「editing」部分：剪辑方案的编辑状态、撤销重做、防抖保存与冲突处理，以及时间线上的各项编辑动作。
//!
//! 与预览的约定：播放头 `editing.playhead`（秒）与播放状态 `editing.playing` 由本区域的操作（定位、播放暂停）写入，
//! 预览播放时由预览一侧推进 `playhead`；当前方案的时间线、布局与选中的片段用 `current_timeline`、`current_layout`、`editing.selected` 读取

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use shotpoet_core::agent::{EditCreate, EditPlan, SaveEditError, TranscriptionQuote};
use shotpoet_editor::{
    DropTarget, Edit, Effect, Item, Layout, Material, MaterialKind, Opening, SourceKind, TextPresetKey, Timeline, Track, TrackKind,
    TransitionKind, TransitionPlace, apply_transition, duplicate_item, edit_fx, empty_timeline, follow_main, layout_timeline, main_track,
    new_key, place_in, remove_items, split_item,
};
use shotpoet_engine::{Pack, PackKind};

use super::*;
use crate::i18n::{t, t_with, translate_server};

mod bookmarks;
mod canvas;
mod chosen;
mod erase;
mod jobs;
pub mod library;
mod local;
mod review;
pub(crate) mod rough;
mod speech;
pub(crate) use canvas::SaveIssue;

/// 撤销与重做至多保留的步数
const HISTORY_LIMIT: usize = 100;
/// 同一操作（如拖动滑块）在这段时间内的连续修改并为一步
const COALESCE: Duration = Duration::from_millis(1000);
/// 保存的防抖时间
const SAVE_DELAY: Duration = Duration::from_millis(500);

/// 撤销记录：`revision` 为记录所基于的方案版本，方案在别处保存过（版本变了）时从新内容重新开始
struct History {
    past: Vec<Timeline>,
    future: Vec<Timeline>,
    tag: Option<String>,
    at: Instant,
    revision: Option<i64>,
}

impl History {
    fn new(revision: Option<i64>) -> Self {
        Self { past: Vec::new(), future: Vec::new(), tag: None, at: Instant::now(), revision }
    }
}

type OnSaved = Box<dyn FnOnce(&mut AppStore, Option<Edit>, &mut Context<AppStore>)>;

#[derive(Default)]
struct Saver {
    waiters: Vec<OnSaved>,
    /// 已受理任务的写入回执随网络重试保留，准备发起新任务的回调只等一次
    receipts: Vec<OnSaved>,
    client_key: Option<String>,
    failures: u32,
    in_flight: bool,
    dirty: bool,
    generation: u64,
}

impl Saver {
    // 首次请求明确被拒时，下次直接带上时间线新建
    fn rejected_create(&mut self, error: &Error) {
        if matches!(
            error,
            Error::Status { status: 400..=407 | 409..=499, .. }
                | Error::Unauthorized
                | Error::RateLimited { .. }
                | Error::PaymentRequired { .. }
                | Error::WorkspaceGone
        ) {
            self.client_key = None;
        }
    }
}

/// 复制的片段：所在轨道的类型与标识、是否在主轨与在时间线上的起点
#[derive(Clone)]
pub struct Copied {
    pub item: Item,
    pub kind: TrackKind,
    pub track: String,
    pub main: bool,
    pub start: f64,
}

/// 剪辑区域的状态
pub struct EditingState {
    /// 选中的范围：`None` 为第一集，`Some("")` 为合集
    scope: Option<String>,
    /// 各范围上次打开的方案
    chosen: HashMap<String, String>,
    /// 默认方案在改名输入期间首次保存，输入框仍按原标识寻找同一方案
    adopted: HashMap<String, String>,
    pub selected: Vec<String>,
    pub zoom: f64,
    pub auto_zoom: bool,
    pub snapping: bool,
    /// 主轨片段移动时，落在它上面的叠加、字幕与音频一起移动
    pub linked: bool,
    /// 各方案时间线上的书签（秒），只存在本机
    pub(super) bookmarks: HashMap<String, Vec<f64>>,
    pub playhead: f64,
    pub playing: bool,
    /// 预览里选中播放的成片版本，`None` 为剪辑预览
    pub version: Option<String>,
    histories: HashMap<String, History>,
    savers: HashMap<String, Saver>,
    /// 还没保存完的本地时间线与它基于的版本
    held: HashMap<String, (Timeline, Option<i64>)>,
    pub clipboard: Vec<Copied>,
    pub quote: Option<TranscriptionQuote>,
    quote_request: u64,
    pub transcribing: bool,
    pub cuts_ready: bool,
    pub cuts_failed: bool,
    pub(crate) cut_name_drafts: HashMap<String, String>,
    pub roughing: bool,
    comparisons: Vec<rough::Comparison>,
    pub(crate) submitting_erasures: usize,
    pub erase_quote: Option<shotpoet_core::api::canvas::erase::EraseQuote>,
    cuts: canvas::Cuts,
    /// 资源库里上传的音频，新的在前
    pub audios: Vec<shotpoet_core::api::library::Upload>,
    pub library: library::MediaLibrary,
    /// 读文件得到的素材时长（秒），键为产物标识，用于站点没有给出时长的文件
    seconds: HashMap<String, f64>,
    pub audios_loaded: bool,
    /// 分享与导出按钮的点击次数，由预览与导出一侧读取
    pub share_requests: u64,
    pub export_requests: u64,
    pub uploading: usize,
}

/// 主轨的片段、次序或时长有没有变化
fn main_moved(before: &Timeline, after: &Timeline) -> bool {
    let key = |timeline: &Timeline| {
        timeline.main_track().map(|track| {
            let items = track.items.iter();

            items
                .map(|item| {
                    (item.key.clone(), item.source_in, item.source_out, item.duration, item.speed, item.transition, item.fx.clone())
                })
                .collect::<Vec<_>>()
        })
    };

    key(before) != key(after)
}

impl EditingState {
    pub(crate) fn save_retrying(&self) -> bool {
        !self.cuts.blocked.is_empty() || self.savers.values().any(|s| s.failures != 0)
    }
}

impl Default for EditingState {
    fn default() -> Self {
        Self {
            scope: None,
            chosen: HashMap::new(),
            adopted: HashMap::new(),
            selected: Vec::new(),
            zoom: DEFAULT_ZOOM,
            auto_zoom: true,
            snapping: true,
            linked: true,
            bookmarks: HashMap::new(),
            playhead: 0.0,
            playing: false,
            version: None,
            histories: HashMap::new(),
            savers: HashMap::new(),
            held: HashMap::new(),
            clipboard: Vec::new(),
            quote: None,
            quote_request: 0,
            transcribing: false,
            cuts_ready: false,
            cuts_failed: false,
            roughing: false,
            comparisons: Vec::new(),
            submitting_erasures: 0,
            erase_quote: None,
            cuts: canvas::Cuts::default(),
            cut_name_drafts: HashMap::new(),
            audios: Vec::new(),
            library: library::MediaLibrary::default(),
            seconds: HashMap::new(),
            audios_loaded: false,
            share_requests: 0,
            export_requests: 0,
            uploading: 0,
        }
    }
}

/// 时间轴的缩放范围与默认值：每秒的像素数
pub const ZOOM_RANGE: (f64, f64) = (4.0, 400.0);
pub const DEFAULT_ZOOM: f64 = 54.0;
/// 入点出点、逐帧与分割按 24 帧对齐
pub const FPS: f64 = 24.0;

/// 方案的标识：保存过的为服务端的标识，还没保存过的默认方案按集生成
pub fn edit_id(edit: &Edit) -> String {
    if edit.key.is_empty() { format!("default:{}", edit.episode) } else { edit.key.clone() }
}

impl AppStore {
    pub(crate) fn has_pending_edits(&self) -> bool {
        !self.editing.held.is_empty() || !self.editing.cuts.deleting.is_empty()
    }

    /// 当前范围：集的标识，合集为空；没有选过时取第一集
    pub fn editing_scope(&self) -> String {
        let Some(board) = self.board.as_ref() else { return String::new() };

        match &self.editing.scope {
            Some(scope) if scope.is_empty() => String::new(),
            Some(scope) if board.episodes.iter().any(|episode| &episode.key == scope) => scope.clone(),
            _ => board.episodes.iter().min_by_key(|episode| episode.number).map(|episode| episode.key.clone()).unwrap_or_default(),
        }
    }

    pub fn set_editing_scope(&mut self, scope: &str, cx: &mut Context<Self>) {
        self.flush_all(cx);
        self.editing.scope = Some(scope.to_owned());
        self.editing_reset_view(cx);
    }

    /// 换方案或换范围：取消选中、回到开头
    fn editing_reset_view(&mut self, cx: &mut Context<Self>) {
        self.editing.selected.clear();
        self.editing.playhead = 0.0;
        self.editing.playing = false;
        self.editing.version = None;
        self.editing.auto_zoom = true;
        cx.notify();
    }

    /// 当前范围的方案，还没保存过的默认方案按界面语言命名
    pub fn scope_edits(&self) -> Vec<Edit> {
        let Some(board) = self.board.as_ref() else { return Vec::new() };
        let scope = self.editing_scope();

        board
            .edits
            .iter()
            .filter(|edit| edit.episode == scope)
            .map(|edit| {
                if edit.key.is_empty() {
                    Edit { name: t_with("agent.editing.cutName", &[("number", "1".to_owned())]), ..edit.clone() }
                } else {
                    edit.clone()
                }
            })
            .collect()
    }

    pub(crate) fn current_edit_ref(&self) -> Option<&Edit> {
        let scope = self.editing_scope();
        let edits = &self.board.as_ref()?.edits;
        let mut matching = edits.iter().filter(|edit| edit.episode == scope);
        let chosen = self.editing.chosen.get(&scope);

        chosen.and_then(|id| matching.clone().find(|edit| &edit_id(edit) == id)).or_else(|| matching.next())
    }

    pub fn current_edit(&self) -> Option<Edit> {
        let mut edit = self.current_edit_ref()?.clone();
        if edit.key.is_empty() {
            edit.name = t_with("agent.editing.cutName", &[("number", "1".to_owned())]);
        }
        Some(edit)
    }

    pub(crate) fn cut_matches(&self, edit: &Edit, id: &str) -> bool {
        edit_id(edit) == id
            || (self.editing.adopted.get(id) == Some(&edit.key)
                && !self.board.iter().flat_map(|board| &board.edits).any(|other| edit_id(other) == id))
    }

    /// 读文件、上传等异步操作开始时记下的方案，完成后用 `cut_is_open` 核对
    pub(crate) fn open_cut_id(&self) -> Option<String> {
        self.current_edit_ref().map(edit_id)
    }

    /// 默认方案首次保存换了标识，仍是同一套方案
    pub(crate) fn cut_is_open(&self, id: &str) -> bool {
        self.current_edit_ref().is_some_and(|edit| self.cut_matches(edit, id))
    }

    pub fn current_timeline(&self) -> Timeline {
        self.current_edit_ref().map(|edit| edit.timeline.clone()).unwrap_or_else(empty_timeline)
    }

    pub fn current_layout(&self, timeline: &Timeline) -> Layout {
        layout_timeline(timeline, |item| self.sources.get(&item.key))
    }

    fn canvas_seconds(&self, timeline: &Timeline) -> Option<f64> {
        if self.canvas_board.is_none() || self.local_cuts() {
            return None;
        }
        canvas::cut_seconds(self.board.as_ref()?, timeline)
    }

    pub fn choose_edit(&mut self, id: &str, cx: &mut Context<Self>) {
        self.flush_all(cx);
        let scope = self.editing_scope();
        self.set_chosen_cut(scope, id.to_owned());
        if self.canvas_board.is_some() {
            self.editing.cuts.opening = None;
            self.rebuild_sources();
            self.prefetch_clip_images(cx);
        }
        self.editing_reset_view(cx);
        self.resume_transcription(cx);
    }

    pub fn can_undo(&self) -> bool {
        self.current_edit().and_then(|edit| self.editing.histories.get(&edit_id(&edit))).is_some_and(|history| !history.past.is_empty())
    }

    pub fn can_redo(&self) -> bool {
        self.current_edit().and_then(|edit| self.editing.histories.get(&edit_id(&edit))).is_some_and(|history| !history.future.is_empty())
    }

    /// 提示条（统一的 `ui::toast`）
    pub fn notify_editing(&mut self, text: String, ok: bool, cx: &mut Context<Self>) {
        crate::ui::toast::show(cx, text, ok);
    }

    fn failure(&mut self, error: &Error, fallback: &str, cx: &mut Context<Self>) {
        let text = match error {
            Error::Server(message)
            | Error::Status { message, .. }
            | Error::PaymentRequired { message }
            | Error::RateLimited { message, .. }
                if !message.is_empty() =>
            {
                translate_server(message)
            }
            Error::RateLimited { .. } => t("errors.http.tooManyRequests"),
            Error::WorkspaceGone => t("errors.team.workspaceGone"),
            _ => t(fallback),
        };
        self.notify_editing(text, false, cx);
    }

    // —— 修改、撤销与保存 ——

    /// 修改当前方案的时间线：`tag` 相同且相隔不到 1 秒的连续修改并为一步撤销；以 `gesture:` 开头的标记表示一次拖动，整个拖动为一步
    pub fn change(&mut self, timeline: Timeline, tag: Option<String>, cx: &mut Context<Self>) {
        self.try_change(timeline, tag, cx);
    }

    fn try_change(&mut self, timeline: Timeline, tag: Option<String>, cx: &mut Context<Self>) -> bool {
        let Some(edit) = self.current_edit() else { return false };
        if !self.timeline_fits(&edit.timeline, &timeline, cx) {
            return false;
        }
        let id = edit_id(&edit);
        let history = self.editing.histories.entry(id.clone()).or_insert_with(|| History::new(edit.revision));
        let now = Instant::now();
        let gesture = tag.as_deref().is_some_and(|tag| tag.starts_with("gesture:"));

        if tag.is_none() || tag != history.tag || (!gesture && now.duration_since(history.at) > COALESCE) {
            history.past.push(edit.timeline.clone());

            if history.past.len() > HISTORY_LIMIT {
                history.past.remove(0);
            }
        }

        history.future.clear();
        history.tag = tag;
        history.at = now;

        let timeline = if self.editing.linked && main_moved(&edit.timeline, &timeline) {
            let base = history.past.last().unwrap_or(&edit.timeline);

            follow_main(base, &edit.timeline, timeline, |item| self.sources.get(&item.key))
        } else {
            timeline
        };

        self.editing.version = None;
        self.apply_timeline(&id, timeline, cx);
        true
    }

    /// 修改时间线并选中新加入的片段，轨道或片段数超出上限时保留原来的选中
    fn change_selecting(&mut self, timeline: Timeline, created: Vec<String>, cx: &mut Context<Self>) -> bool {
        let changed = self.try_change(timeline, None, cx);

        if changed {
            self.editing.selected = created;
            cx.notify();
        }

        changed
    }

    pub fn undo(&mut self, cx: &mut Context<Self>) {
        self.step(true, cx);
    }

    pub fn redo(&mut self, cx: &mut Context<Self>) {
        self.step(false, cx);
    }

    fn step(&mut self, undo: bool, cx: &mut Context<Self>) {
        let Some(edit) = self.current_edit() else { return };
        let id = edit_id(&edit);
        let Some(history) = self.editing.histories.get_mut(&id) else { return };

        let next = if undo { history.past.pop() } else { history.future.pop() };
        let Some(next) = next else { return };

        if undo {
            history.future.push(edit.timeline.clone());
        } else {
            history.past.push(edit.timeline.clone());
        }

        history.tag = None;
        self.apply_timeline(&id, next, cx);
    }

    /// 写入本地的时间线并排队保存
    fn apply_timeline(&mut self, id: &str, timeline: Timeline, cx: &mut Context<Self>) {
        let Some(board) = self.board.as_mut() else { return };
        let Some(edit) = board.edits.iter_mut().find(|edit| edit_id(edit) == id) else { return };

        if self.canvas_board.is_some() && !self.editing.held.contains_key(id) && !edit.key.is_empty() {
            self.editing.cuts.saved.insert(id.to_owned(), edit.clone());
        }
        edit.timeline = timeline.clone();
        let revision = edit.revision;

        self.editing.held.insert(id.to_owned(), (timeline, revision));
        self.rebuild_sources();
        if self.canvas_board.is_some() {
            self.resume_cut_saves(cx);
        }
        self.prefetch_clip_images(cx);

        // 选中的片段被删掉后不再选中
        let alive: HashSet<String> =
            self.current_timeline().tracks.iter().flat_map(|track| track.items.iter().map(|item| item.key.clone())).collect();
        self.editing.selected.retain(|key| alive.contains(key));

        self.schedule_save(id, cx);
        cx.notify();
    }

    fn schedule_save(&mut self, id: &str, cx: &mut Context<Self>) {
        let saver = self.editing.savers.entry(id.to_owned()).or_default();
        if saver.in_flight {
            saver.dirty = true;
            return;
        }
        if self.editing.cuts.blocked.contains_key(id) || saver.failures > 0 {
            return;
        }
        self.save_after(id, SAVE_DELAY, cx);
    }

    fn save_after(&mut self, id: &str, delay: Duration, cx: &mut Context<Self>) {
        let saver = self.editing.savers.entry(id.to_owned()).or_default();
        saver.generation += 1;
        let generation = saver.generation;
        let id = id.to_owned();

        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |this, cx| {
                if this.editing.savers.get(&id).is_some_and(|saver| saver.generation == generation) {
                    this.flush(&id, cx);
                }
            });
        })
        .detach();
    }

    /// 立即保存所有还没保存的修改
    pub fn flush_all(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<String> = self.editing.held.keys().cloned().collect();

        for id in ids {
            self.flush(&id, cx);
        }
    }

    /// 保存方案：同一方案的保存依次进行；还没保存过的默认方案第一次保存时新建，之后带上本地的版本整体保存时间线
    pub fn flush(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.editing.cuts.blocked.contains_key(id) || self.editing.cuts.deleting.contains(id) {
            return;
        }
        if self.canvas_board.is_some()
            && !self.local_cuts()
            && !self.editing.savers.get(id).is_some_and(|saver| saver.in_flight)
            && self.editing.held.get(id).is_some_and(|(timeline, _)| self.missing_cut_files(timeline))
        {
            self.block_cut_save(id, SaveIssue::MissingFiles, cx);
            self.find_cut_files(false, cx);
            return;
        }
        let saver = self.editing.savers.entry(id.to_owned()).or_default();

        if saver.in_flight {
            return;
        }

        let Some(project) = self.project.clone() else { return };
        let Some(edit) = self.board.as_ref().and_then(|board| board.edits.iter().find(|edit| edit_id(edit) == id)).cloned() else { return };
        let Some((timeline, _)) = self.editing.held.get(id).cloned() else { return };

        saver.in_flight = true;
        saver.dirty = false;
        saver.generation += 1;

        let file = self.editing.cuts.file.clone();
        let canvas = self.canvas_board.is_some();
        let recover = canvas && saver.client_key.is_some();
        let client_key = if edit.key.is_empty() {
            saver.client_key.get_or_insert_with(shotpoet_core::api::canvas::new_key).clone()
        } else {
            String::new()
        };
        let client = self.client.clone();
        let id = id.to_owned();
        let epoch = self.epoch;
        let name = t_with("agent.editing.cutName", &[("number", "1".to_owned())]);
        let seconds = self.canvas_seconds(&timeline);

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move {
                if let Some(file) = file {
                    let mut edit = edit;
                    if edit.key.is_empty() {
                        edit.key = client_key;
                        edit.name = name;
                    }
                    edit.timeline = timeline;
                    return file.save(edit).await;
                }
                if recover && edit.key.is_empty() {
                    return client.recover_canvas_edit(&project, &client_key, &name, &timeline, seconds).await;
                }
                let client = client.edit_api(canvas).with_seconds(seconds);
                if edit.key.is_empty() {
                    let input = EditCreate { episode: edit.episode.clone(), name, timeline: Some(timeline), client_key };
                    client.create_edit(&project, &input).await.map_err(SaveEditError::Api)
                } else {
                    client.save_edit(&edit.key, &timeline, edit.revision).await
                }
            })
            .await;

            let _ = this.update(cx, |this, cx| {
                if this.epoch != epoch {
                    return;
                }

                let result = result.unwrap_or_else(|_| Err(SaveEditError::Api(Error::Server(String::new()))));
                if canvas
                    && !recover
                    && let Err(SaveEditError::Api(error)) = &result
                    && let Some(saver) = this.editing.savers.get_mut(&id)
                {
                    saver.rejected_create(error);
                }
                this.finish_save(&id, result, cx);
            });
        })
        .detach();
    }

    fn finish_save(&mut self, id: &str, result: Result<EditPlan, SaveEditError>, cx: &mut Context<Self>) {
        // 上一次保存的响应丢失时，重试可能带着旧版本，服务端已有相同时间线即可确认保存
        let result = match result {
            Err(SaveEditError::Conflict { edit, .. })
                if self.canvas_board.is_some()
                    && self.editing.held.get(id).is_some_and(|(timeline, _)| timeline == &edit.edit.timeline) =>
            {
                if let Some(saver) = self.editing.savers.get_mut(id) {
                    saver.dirty = false;
                }
                Ok(*edit)
            }
            other => other,
        };
        let saver = self.editing.savers.entry(id.to_owned()).or_default();
        saver.in_flight = false;
        let dirty = saver.dirty;
        if result.is_err() {
            for done in std::mem::take(&mut saver.waiters) {
                done(self, None, cx);
            }
        } else {
            saver.failures = 0;
            saver.client_key = None;
        }

        match result {
            Ok(plan) => {
                let to = edit_id(&plan.edit);
                if self.canvas_board.is_some() && to != id && self.editing.held.contains_key(&to) {
                    self.block_cut_save(id, SaveIssue::Changed, cx);
                    return;
                }
                let revision = plan.edit.revision;
                let incomplete = self.canvas_board.is_some() && !dirty && self.cut_lost_media(id, &plan.edit.timeline);
                if self.canvas_board.is_some() {
                    self.editing.cuts.saved.remove(id);
                    if dirty || incomplete {
                        self.editing.cuts.saved.insert(to.clone(), plan.edit.clone());
                    }
                }

                if to != id
                    && let Some(board) = self.board.as_mut()
                {
                    board.edits.retain(|edit| edit.key != to);
                }
                if let Some(board) = self.board.as_mut()
                    && let Some(edit) = board.edits.iter_mut().find(|edit| edit_id(edit) == id)
                {
                    edit.revision = revision;
                    edit.created_at = plan.edit.created_at.or(edit.created_at);

                    if to != id || self.canvas_board.is_some() {
                        edit.key = plan.edit.key.clone();
                        edit.name = plan.edit.name.clone();
                    }

                    if !dirty && !incomplete {
                        edit.timeline = plan.edit.timeline.clone();
                    }
                }

                if to != id {
                    self.adopt_id(id, &to);
                }

                if let Some((_, held)) = self.editing.held.get_mut(&to) {
                    *held = revision;
                }

                if let Some(history) = self.editing.histories.get_mut(&to) {
                    history.revision = revision;
                }

                if incomplete {
                    self.block_cut_save(&to, SaveIssue::Incomplete, cx);
                } else if dirty {
                    self.flush(&to, cx);
                } else {
                    self.editing.held.remove(&to);
                    self.rebuild_sources();
                    let saver = self.editing.savers.entry(to).or_default();
                    saver.waiters.append(&mut saver.receipts);
                    for done in std::mem::take(&mut saver.waiters) {
                        done(self, Some(plan.edit.clone()), cx);
                    }
                }
            }
            Err(SaveEditError::Conflict { edit, .. }) if self.canvas_board.is_some() => {
                if edit_id(&edit.edit) == id {
                    self.editing.cuts.saved.insert(id.to_owned(), edit.edit);
                } else {
                    // 未确认的新方案仍是本机草稿，队友已修改的方案按站点标识单独显示
                    self.editing.cuts.saved.remove(id);
                    self.edit_reload_board(cx);
                }
                self.block_cut_save(id, SaveIssue::Changed, cx);
            }
            Err(SaveEditError::Conflict { edit: latest, .. }) => {
                if let Some(board) = self.board.as_mut()
                    && let Some(edit) = board.edits.iter_mut().find(|edit| edit_id(edit) == id)
                {
                    *edit = latest.edit.clone();
                }

                self.editing.held.remove(id);
                self.editing.histories.insert(id.to_owned(), History::new(latest.edit.revision));
                self.editing.savers.entry(id.to_owned()).or_default().dirty = false;
                self.rebuild_sources();
                self.prefetch_clip_images(cx);
                self.notify_editing(t("agent.editing.saveConflict"), false, cx);
            }
            Err(SaveEditError::Api(error)) => {
                if self.retry_canvas_save(id, &error, cx) {
                    return;
                }
                if self.canvas_board.is_some() {
                    let missing = matches!(error, Error::Status { status: 404 | 409, .. });
                    if missing {
                        self.editing.cuts.saved.remove(id);
                        self.block_cut_save(id, SaveIssue::Missing, cx);
                    } else {
                        if matches!(error, Error::Unauthorized) {
                            cx.emit(SessionExpired);
                        }
                        self.failure(&error, "agent.editing.saveFailed", cx);
                        self.block_cut_save(id, SaveIssue::Rejected, cx);
                    }
                    return;
                }
                self.editing.held.remove(id);
                self.editing.savers.remove(id);
                self.failure(&error, "agent.editing.saveFailed", cx);
                self.edit_reload_board(cx);
            }
        }

        cx.notify();
    }

    /// 默认方案保存后有了服务端的标识：选中、撤销记录、待保存的内容与保存状态都换到新标识
    fn adopt_id(&mut self, from: &str, to: &str) {
        if from.starts_with("default:") {
            self.editing.adopted.insert(from.to_owned(), to.to_owned());
        }
        if let Some(draft) = self.editing.cut_name_drafts.remove(from) {
            self.editing.cut_name_drafts.insert(to.to_owned(), draft);
        }
        let scopes: Vec<_> = self.editing.chosen.iter().filter(|(_, id)| *id == from).map(|(scope, _)| scope.clone()).collect();
        for scope in scopes {
            self.set_chosen_cut(scope, to.to_owned());
        }

        if let Some(history) = self.editing.histories.remove(from) {
            self.editing.histories.insert(to.to_owned(), history);
        }

        if let Some(held) = self.editing.held.remove(from) {
            self.editing.held.insert(to.to_owned(), held);
        }

        if let Some(saver) = self.editing.savers.remove(from) {
            self.editing.savers.insert(to.to_owned(), saver);
        }
    }

    /// 重新读取工作台，本地还没保存的时间线保留
    pub fn edit_reload_board(&mut self, cx: &mut Context<Self>) {
        if let Some(board) = self.canvas_board.clone() {
            self.load_canvas_cuts(board, cx);
            return;
        }
        let Some(project) = self.project.clone() else { return };
        let client = self.client.clone();
        let epoch = self.epoch;

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.workspace(&project).await }).await;
            let _ = this.update(cx, |this, cx| {
                if this.epoch != epoch {
                    return;
                }

                if let Ok(Ok(board)) = result {
                    this.board = Some(board);
                    this.restore_held_edits();
                    this.rebuild_sources();
                    this.prefetch(cx);
                    this.prefetch_clip_images(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 工作台重新读取后：还没保存的本地时间线与版本覆盖回去，其余方案的版本变了时撤销记录从新内容重新开始
    pub fn restore_held_edits(&mut self) {
        let Some(board) = self.board.as_mut() else { return };

        for edit in &mut board.edits {
            let id = edit_id(edit);

            if let Some((timeline, revision)) = self.editing.held.get(&id) {
                edit.timeline = timeline.clone();
                edit.revision = *revision;
            } else if let Some(history) = self.editing.histories.get_mut(&id)
                && history.revision != edit.revision
            {
                *history = History::new(edit.revision);
            }
        }
    }

    // —— 方案管理 ——

    pub(crate) fn cut_copy_name(&self, edit: &Edit) -> String {
        let label = |name: String| t_with("agent.editing.copyName", &[("name", name)]);
        let names: HashSet<_> = self
            .board
            .iter()
            .flat_map(|board| &board.edits)
            .filter(|other| other.episode == edit.episode)
            .map(|other| other.name.as_str())
            .collect();
        let available = 80usize.saturating_sub(label(String::new()).chars().count());
        let mut number = 1;
        loop {
            let suffix = if number == 1 { String::new() } else { format!(" {number}") };
            let name = label(edit.name.chars().take(available.saturating_sub(suffix.len())).collect()) + &suffix;
            if !names.contains(name.as_str()) {
                return name;
            }
            number += 1;
        }
    }

    /// 新建方案：给出时间线时用它（复制），否则用默认内容；还没保存过的默认方案先存下来
    pub fn create_cut(&mut self, name: Option<String>, timeline: Option<Timeline>, cx: &mut Context<Self>) {
        let file = self.editing.cuts.file.clone();
        let canvas = self.canvas_board.is_some();
        if canvas && self.current_edit_needs_save() {
            self.ensure_canvas_edit(move |this, _, cx| this.create_cut(name, timeline, cx), cx);
            return;
        }
        let Some(project) = self.project.clone() else { return };
        self.flush_all(cx);

        let scope = self.editing_scope();
        let count =
            self.board.as_ref().map_or(0, |board| board.edits.iter().filter(|edit| edit.episode == scope && !edit.key.is_empty()).count());
        let name = name.unwrap_or_else(|| t_with("agent.editing.cutName", &[("number", (count + 1).to_string())]));
        let client = self.client.clone();
        let epoch = self.epoch;
        let default =
            self.board.as_ref().and_then(|board| board.edits.iter().find(|edit| edit.episode == scope && edit.key.is_empty()).cloned());
        let default_seconds = default.as_ref().and_then(|edit| self.canvas_seconds(&edit.timeline));
        let seconds = timeline.as_ref().and_then(|timeline| self.canvas_seconds(timeline));

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move {
                if let Some(file) = file {
                    let edit = Edit {
                        key: new_key(),
                        episode: scope,
                        name,
                        timeline: timeline.unwrap_or_else(empty_timeline),
                        revision: None,
                        created_at: None,
                    };
                    return file.save(edit).await.map_err(local::as_api);
                }
                // 默认方案还没保存过时先新建它，再新建这一套
                if let Some(default) = default
                    && let Some(timeline) = Some(default.timeline.clone())
                {
                    let first = EditCreate {
                        episode: default.episode.clone(),
                        name: t("agent.editing.cutName").replace("{number}", "1"),
                        timeline: Some(timeline),
                        client_key: String::new(),
                    };
                    client.edit_api(canvas).with_seconds(default_seconds).create_edit(&project, &first).await?;
                }

                let client = client.edit_api(canvas).with_seconds(seconds);
                client.create_edit(&project, &EditCreate { episode: scope.clone(), name, timeline, client_key: String::new() }).await
            })
            .await;

            let _ = this.update(cx, |this, cx| {
                if this.epoch != epoch {
                    return;
                }

                match result {
                    Ok(Ok(plan)) => {
                        let scope = plan.edit.episode.clone();
                        let id = edit_id(&plan.edit);

                        if let Some(board) = this.board.as_mut() {
                            board.edits.retain(|edit| !(edit.episode == scope && edit.key.is_empty()));
                            board.edits.push(plan.edit);
                        }

                        this.set_chosen_cut(scope, id);
                        this.editing_reset_view(cx);
                        this.edit_reload_board(cx);
                    }
                    Ok(Err(error)) => this.failure(&error, "agent.editing.createFailed", cx),
                    Err(_) => {}
                }
            });
        })
        .detach();
    }

    pub(crate) fn rename_cut(&mut self, edit: Edit, name: String, cx: &mut Context<Self>) {
        let name = name.trim().to_owned();

        if name.is_empty() || name == edit.name {
            return;
        }

        let file = self.editing.cuts.file.clone();
        let canvas = self.canvas_board.is_some();
        let id = edit_id(&edit);
        if self.editing.cuts.blocked.contains_key(&id) || self.editing.cuts.deleting.contains(&id) {
            self.editing.cut_name_drafts.insert(id, name);
            self.notify_editing(t("canvasCuts.resolveFirst"), false, cx);
            return;
        }
        if (canvas && edit.key.is_empty()) || self.editing.held.contains_key(&id) {
            self.editing.cut_name_drafts.insert(id, name.clone());
            let previous = (!edit.key.is_empty()).then(|| edit.name.clone());
            self.after_cut_saved(
                edit,
                move |this, saved, cx| {
                    if saved.name == name {
                        this.editing.cut_name_drafts.remove(&edit_id(&saved));
                        return;
                    }
                    if previous.is_some_and(|before| saved.name != before) {
                        this.notify_editing(t("canvas.history.renameConflict"), false, cx);
                        return;
                    }
                    this.rename_cut(saved, name, cx)
                },
                cx,
            );
            return;
        }
        if canvas {
            self.hold_cut_name(&id, &edit);
        }
        if let Some(board) = self.board.as_mut()
            && let Some(item) = board.edits.iter_mut().find(|item| edit_id(item) == id)
        {
            item.name = name.clone();
        }

        cx.notify();

        let client = self.client.clone();
        let project = self.project.clone();
        let epoch = self.epoch;
        let previous = edit.name.clone();
        let previous_timeline = canvas.then(|| edit.timeline.clone());
        let requested = name.clone();
        let seconds = edit.key.is_empty().then(|| self.canvas_seconds(&edit.timeline)).flatten();

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move {
                if let Some(file) = file {
                    let mut edit = edit;
                    edit.name = name;
                    return file.save(edit).await.map_err(local::as_api);
                }
                if canvas && !edit.key.is_empty() {
                    return canvas::rename_cut(&client, project.as_deref().unwrap_or_default(), &edit, &name).await;
                }
                let client = client.edit_api(canvas).with_seconds(seconds);
                if edit.key.is_empty() {
                    let input = EditCreate {
                        episode: edit.episode.clone(),
                        name,
                        timeline: Some(edit.timeline.clone()),
                        client_key: String::new(),
                    };
                    client.create_edit(&project.unwrap_or_default(), &input).await
                } else {
                    client.rename_edit(&edit.key, &name).await
                }
            })
            .await;

            let _ = this.update(cx, |this, cx| {
                if this.epoch != epoch {
                    return;
                }

                match result {
                    Ok(Ok(plan)) => {
                        let to = edit_id(&plan.edit);
                        if this.editing.cut_name_drafts.get(&id) == Some(&requested) {
                            this.editing.cut_name_drafts.remove(&id);
                        }
                        if previous_timeline.as_ref().is_some_and(|timeline| *timeline != plan.edit.timeline) {
                            if this.editing.savers.get(&id).is_some_and(|saver| saver.dirty) {
                                this.finish_save(&id, Err(SaveEditError::Conflict { message: String::new(), edit: Box::new(plan) }), cx);
                                return;
                            }
                            this.editing.histories.remove(&id);
                        }

                        if let Some(board) = this.board.as_mut()
                            && let Some(item) = board.edits.iter_mut().find(|item| edit_id(item) == id)
                        {
                            item.key = plan.edit.key.clone();
                            item.name = plan.edit.name.clone();
                            item.revision = plan.edit.revision;
                            item.created_at = plan.edit.created_at.or(item.created_at);
                        }

                        if canvas {
                            this.finish_save(&id, Ok(plan), cx);
                            return;
                        }
                        if to != id {
                            this.adopt_id(&id, &to);
                        }

                        if let Some(history) = this.editing.histories.get_mut(&to) {
                            history.revision = plan.edit.revision;
                        }

                        cx.notify();
                    }
                    error => {
                        if let Some(board) = this.board.as_mut()
                            && let Some(item) = board.edits.iter_mut().find(|item| edit_id(item) == id)
                        {
                            item.name = previous;
                        }
                        if canvas {
                            this.editing.cut_name_drafts.entry(id.clone()).or_insert(requested);
                            this.release_cut_name(&id, cx);
                        }
                        if let Ok(Err(error)) = error {
                            this.failure(&error, "agent.editing.renameCutFailed", cx);
                            if canvas && matches!(error, Error::Status { status: 404 | 409, .. }) {
                                this.edit_reload_board(cx);
                            }
                        } else {
                            this.notify_editing(t("agent.editing.renameCutFailed"), false, cx);
                        }
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    pub fn delete_cut(&mut self, cx: &mut Context<Self>) {
        let Some(edit) = self.current_edit() else { return };

        if edit.key.is_empty() {
            return;
        }

        let file = self.editing.cuts.file.clone();
        let canvas = self.canvas_board.is_some();
        if canvas && self.current_edit_needs_save() {
            self.ensure_canvas_edit(|this, _, cx| this.delete_cut(cx), cx);
            return;
        }
        if canvas && !self.editing.cuts.deleting.insert(edit.key.clone()) {
            return;
        }
        self.flush_all(cx);

        let client = self.client.clone();
        let board = self.canvas_board.clone();
        let epoch = self.epoch;

        cx.spawn(async move |this, cx| {
            let key = edit.key.clone();
            let revision = edit.revision;
            let result = shotpoet_core::spawn(async move {
                if let Some(file) = file {
                    return file.delete(key, revision).await;
                }
                if let Some(board) = board {
                    canvas::check_cut_version(&client, &board, &key, revision).await?;
                }
                client.edit_api(canvas).delete_edit(&key).await
            })
            .await;

            let _ = this.update(cx, |this, cx| {
                if this.epoch != epoch {
                    return;
                }

                this.editing.cuts.deleting.remove(&edit.key);
                cx.notify();
                match result {
                    Ok(Ok(())) => {
                        if canvas && this.editing.held.contains_key(&edit.key) {
                            this.editing.cuts.saved.remove(&edit.key);
                            this.block_cut_save(&edit.key, SaveIssue::Missing, cx);
                            return;
                        }
                        let selected = this.current_edit_ref().is_some_and(|e| e.key == edit.key);
                        if let Some(board) = this.board.as_mut() {
                            board.edits.retain(|item| item.key != edit.key);
                        }

                        let scope = this.editing_scope();
                        if !canvas || selected {
                            this.editing.chosen.remove(&scope);
                            this.editing_reset_view(cx);
                        }
                        this.editing.histories.remove(&edit.key);
                        this.editing.held.remove(&edit.key);
                        this.editing.savers.remove(&edit.key);
                        if canvas {
                            this.editing.cuts_ready = this.board.as_ref().is_some_and(|board| !board.edits.is_empty());
                            this.rebuild_sources();
                        }
                        this.edit_reload_board(cx);
                    }
                    Ok(Err(error)) => {
                        this.failure(&error, "agent.editing.deleteCutFailed", cx);
                        if canvas && matches!(error, Error::Status { status: 404 | 409, .. }) {
                            this.edit_reload_board(cx);
                        }
                    }
                    Err(_) => {}
                }
                if canvas && this.editing.held.contains_key(&edit.key) {
                    this.flush(&edit.key, cx);
                }
            });
        })
        .detach();
    }

    // —— 播放头与选中 ——

    pub fn seek(&mut self, time: f64, cx: &mut Context<Self>) {
        let duration = self.current_layout(&self.current_timeline()).duration;

        self.editing.version = None;
        self.editing.playing = false;
        self.editing.playhead = time.clamp(0.0, duration.max(0.0));
        cx.notify();
    }

    /// 已停在成片末尾
    pub fn cut_finished(&self) -> bool {
        let duration = self.current_layout(&self.current_timeline()).duration;
        !self.editing.playing && duration > 0. && self.editing.playhead >= duration - 0.05
    }

    pub fn toggle_play(&mut self, cx: &mut Context<Self>) {
        self.editing.version = None;
        self.editing.playing = !self.editing.playing;
        cx.notify();
    }

    /// 选中片段；只选中一个时，播放头不在它上面就停到它的起点
    pub fn select_items(&mut self, keys: Vec<String>, cx: &mut Context<Self>) {
        self.editing.selected = keys.clone();

        if let [key] = keys.as_slice() {
            self.editing.version = None;

            let layout = self.current_layout(&self.current_timeline());

            if let Some(place) = layout.placements.get(key)
                && (self.editing.playhead < place.start || self.editing.playhead >= place.start + place.length)
            {
                self.editing.playing = false;
                self.editing.playhead = place.start;
            }
        }

        cx.notify();
    }

    pub fn set_zoom(&mut self, zoom: f64, manual: bool, cx: &mut Context<Self>) {
        self.editing.zoom = zoom.clamp(ZOOM_RANGE.0, ZOOM_RANGE.1);

        if manual {
            self.editing.auto_zoom = false;
        }

        cx.notify();
    }

    // —— 时间线编辑动作 ——

    fn selected_or_playhead(&self, timeline: &Timeline, layout: &Layout) -> Vec<String> {
        if !self.editing.selected.is_empty() {
            return self.editing.selected.clone();
        }

        let time = self.editing.playhead;

        main_track(timeline)
            .map(|main| {
                main.items
                    .iter()
                    .filter(|item| {
                        layout.placements.get(&item.key).is_some_and(|place| time > place.start && time < place.start + place.length)
                    })
                    .map(|item| item.key.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// 在播放头处分割：选中的片段，没有选中时为主轨上播放头所在的片段
    pub fn split_at_playhead(&mut self, cx: &mut Context<Self>) {
        let timeline = self.current_timeline();
        let layout = self.current_layout(&timeline);
        let keys = self.selected_or_playhead(&timeline, &layout);
        let mut next = timeline.clone();
        let mut created = Vec::new();
        let sources = self.sources.clone();

        for key in keys {
            let current_layout = layout_timeline(&next, |item| sources.get(&item.key));
            let _ = current_layout;

            if let Some(result) = split_item(&next, &key, self.editing.playhead, |item| sources.get(&item.key)) {
                next = result.timeline;
                created.push(result.created);
            }
        }

        if !created.is_empty() {
            self.change_selecting(next, created, cx);
        }
    }

    pub fn remove_selected(&mut self, cx: &mut Context<Self>) {
        if self.editing.selected.is_empty() {
            return;
        }

        let keys: HashSet<String> = self.editing.selected.iter().cloned().collect();
        let next = remove_items(&self.current_timeline(), &keys);

        self.editing.selected.clear();
        self.change(next, None, cx);
    }

    pub fn duplicate_selected(&mut self, cx: &mut Context<Self>) {
        let [key] = self.editing.selected.as_slice() else { return };
        let sources = self.sources.clone();

        if let Some(result) = duplicate_item(&self.current_timeline(), key, |item| sources.get(&item.key)) {
            self.change_selecting(result.timeline, vec![result.created], cx);
        }
    }

    pub fn copy_selected(&mut self) {
        let timeline = self.current_timeline();
        let layout = self.current_layout(&timeline);
        let selected = &self.editing.selected;

        self.editing.clipboard = timeline
            .tracks
            .iter()
            .flat_map(|track| {
                let layout = &layout;

                track.items.iter().filter(|item| selected.contains(&item.key)).map(move |item| Copied {
                    item: item.clone(),
                    kind: track.kind,
                    track: track.key.clone(),
                    main: track.is_main(),
                    start: layout.placements.get(&item.key).map_or(0.0, |place| place.start),
                })
            })
            .collect();
    }

    /// 粘贴到播放头处：主轨的片段插到播放头所在片段之后，其余片段保持彼此的相对时间，放回原来的轨道或同类的空闲轨道
    pub fn paste(&mut self, cx: &mut Context<Self>) {
        let clipboard = self.editing.clipboard.clone();

        if clipboard.is_empty() {
            return;
        }

        let timeline = self.current_timeline();
        let layout = self.current_layout(&timeline);
        let time = self.editing.playhead;
        let mut tracks = timeline.tracks.clone();
        let first = clipboard.iter().map(|entry| entry.start).fold(f64::INFINITY, f64::min);
        let mut created = Vec::new();

        let copies: Vec<Item> = clipboard
            .iter()
            .filter(|entry| entry.main)
            .map(|entry| Item { key: new_key(), transition: None, ..entry.item.clone() })
            .collect();

        if let Some(main) = tracks.iter_mut().find(|track| track.is_main())
            && !copies.is_empty()
        {
            let index =
                main.items.iter().position(|item| layout.placements.get(&item.key).is_some_and(|place| time < place.start + place.length));
            let at = index.map_or(main.items.len(), |index| index + 1);

            created.extend(copies.iter().map(|item| item.key.clone()));

            for (offset, item) in copies.into_iter().enumerate() {
                main.items.insert(at + offset, item);
            }
        }

        for entry in clipboard.iter().filter(|entry| !entry.main) {
            let start = ((time + entry.start - first) * 1000.0).round() / 1000.0;
            let item = Item { key: new_key(), start: Some(start), ..entry.item.clone() };
            let length = layout.placements.get(&entry.item.key).map_or(3.0, |place| place.length);
            let original = tracks.iter().position(|track| track.key == entry.track && !track.locked.unwrap_or(false));

            created.push(item.key.clone());

            if let Some(index) = original
                && shotpoet_editor::free_track(
                    &tracks[index..=index],
                    entry.kind,
                    start,
                    start + length,
                    &layout,
                    item.subtitle.unwrap_or(false),
                )
                .is_some()
            {
                tracks[index].items.push(item);
            } else {
                place_in(&mut tracks, entry.kind, item, length, &layout);
            }
        }

        self.change_selecting(Timeline { tracks, ratio: timeline.ratio }, created, cx);
    }

    /// 加入素材：没有 `target` 时视频与图片接在主轨末尾，其余放到播放头处；放到时间轴上时按放下的位置
    pub fn insert_material(&mut self, material: &Material, target: Option<&DropTarget>, cx: &mut Context<Self>) {
        self.register_source(&material.item);

        let timeline = self.current_timeline();
        let layout = self.current_layout(&timeline);

        if let Some(result) = shotpoet_editor::insert_material(&timeline, &layout, material, target, self.editing.playhead) {
            self.change_selecting(result.timeline, vec![result.created], cx);
        }
    }

    pub fn add_overlay(&mut self, material: &Material, cx: &mut Context<Self>) {
        self.register_source(&material.item);

        let timeline = self.current_timeline();
        let layout = self.current_layout(&timeline);
        let result = shotpoet_editor::add_overlay(&timeline, &layout, material, self.editing.playhead);

        self.change_selecting(result.timeline, vec![result.created], cx);
    }

    pub fn add_text(&mut self, preset: TextPresetKey, cx: &mut Context<Self>) {
        let timeline = self.current_timeline();
        let layout = self.current_layout(&timeline);
        let result = shotpoet_editor::add_text(&timeline, &layout, preset, self.editing.playhead);

        self.change_selecting(result.timeline, vec![result.created], cx);
    }

    /// 加入片头模板，选中标题并定位到文字都已显示的一刻
    pub fn add_opening(&mut self, opening: &Opening, cx: &mut Context<Self>) {
        let timeline = self.current_timeline();
        let layout = self.current_layout(&timeline);
        let label = |role: TextPresetKey| t(&format!("agent.editing.preset.{}", role.as_str()));
        let (result, shown) = shotpoet_editor::add_opening(&timeline, &layout, opening, label);

        if self.change_selecting(result.timeline, vec![result.created], cx) {
            self.seek(shown, cx);
        }
    }

    pub fn detach_audio(&mut self, key: &str, cx: &mut Context<Self>) {
        let timeline = self.current_timeline();
        let layout = self.current_layout(&timeline);

        if let Some(result) = shotpoet_editor::detach_audio(&timeline, &layout, key) {
            self.change_selecting(result.timeline, vec![result.created], cx);
        }
    }

    /// 转场：片头与片尾记在主轨上，跟随第一段与最后一段；接缝用到选中的主轨片段（没有时为播放头所在的接缝），`all` 为真时用到全部接缝
    /// `pack` 为接缝使用的转场包
    pub fn apply_transition(
        &mut self,
        kind: Option<TransitionKind>,
        place: TransitionPlace,
        all: bool,
        pack: Option<&Effect>,
        cx: &mut Context<Self>,
    ) {
        let timeline = self.current_timeline();
        let layout = self.current_layout(&timeline);
        let main = main_track(&timeline).cloned();
        let target = if place == TransitionPlace::Join {
            shotpoet_editor::join_at(&timeline, &layout, &self.editing.selected, self.editing.playhead)
        } else {
            None
        };

        if place == TransitionPlace::Join && !all && target.is_none() {
            return;
        }

        if let Some(next) = apply_transition(&timeline, kind, place, target.as_deref(), all, pack) {
            self.change(next, None, cx);

            let edge = main.as_ref().and_then(|main| match place {
                TransitionPlace::Intro => main.items.first(),
                TransitionPlace::Outro => main.items.last(),
                TransitionPlace::Join => None,
            });

            if let Some(edge) = edge {
                self.select_items(vec![edge.key.clone()], cx);
            } else if let Some(target) = target
                && !all
            {
                self.editing.selected = vec![target];
                cx.notify();
            }
        }
    }

    /// 效果作用的片段：选中的画面片段（`sound` 为真时为有声音的片段），没有选中时为播放头处的主轨片段
    pub fn effect_targets(&self, timeline: &Timeline, sound: bool) -> Vec<String> {
        let fits = |track: &Track, item: &Item| match track.kind {
            TrackKind::Text => false,
            TrackKind::Audio => sound,
            TrackKind::Video => !sound || self.sources.get(&item.key).is_none_or(|source| source.kind != SourceKind::Image),
        };
        let keys: Vec<String> = timeline
            .tracks
            .iter()
            .flat_map(|track| track.items.iter().filter(move |item| fits(track, item)))
            .filter(|item| self.editing.selected.contains(&item.key))
            .map(|item| item.key.clone())
            .collect();

        if !keys.is_empty() {
            return keys;
        }

        let layout = self.current_layout(timeline);
        let time = self.editing.playhead;
        let Some(main) = main_track(timeline) else { return keys };

        main.items
            .iter()
            .filter(|item| fits(main, item))
            .find(|item| layout.placements.get(&item.key).is_some_and(|place| time >= place.start && time < place.start + place.length))
            .map(|item| item.key.clone())
            .into_iter()
            .collect()
    }

    fn edit_targets(&mut self, sound: bool, cx: &mut Context<Self>, change: impl Fn(&Item) -> Item) {
        let mut timeline = self.current_timeline();
        let keys = self.effect_targets(&timeline, sound);

        if keys.is_empty() {
            return;
        }

        for item in timeline.tracks.iter_mut().flat_map(|track| &mut track.items).filter(|item| keys.contains(&item.key)) {
            *item = change(item);
        }

        self.change(timeline, None, cx);
    }

    /// 滤镜：用到选中的画面片段，没有选中时用到播放头处的主轨片段
    pub fn apply_filter(&mut self, preset: Option<&str>, cx: &mut Context<Self>) {
        self.edit_targets(false, cx, |item| shotpoet_editor::apply_filter(item, preset));
    }

    /// 效果包：第一个目标片段上没有时加上，已有时移除；滤镜包同时只用一个
    pub fn apply_pack(&mut self, pack: &Pack, cx: &mut Context<Self>) {
        let sound = pack.kind == PackKind::Audio;
        let timeline = self.current_timeline();
        let target = self.effect_targets(&timeline, sound).into_iter().next();
        let used = timeline.tracks.iter().flat_map(|track| &track.items).any(|item| {
            Some(&item.key) == target.as_ref() && item.fx.as_ref().is_some_and(|fx| fx.effects.iter().any(|effect| effect.id == pack.id))
        });

        self.edit_targets(sound, cx, |item| {
            edit_fx(item, |fx| {
                fx.effects.retain(|effect| {
                    effect.id != pack.id
                        && (used
                            || pack.kind != PackKind::Filter
                            || shotpoet_engine::pack(&effect.id).is_none_or(|other| other.kind != PackKind::Filter))
                });

                if !used {
                    fx.effects.push(Effect { id: pack.id.clone(), ..Default::default() });
                }
            })
        });
    }

    /// 读取工作台里片段素材的预览图（缩略图与封面）
    pub fn prefetch_clip_images(&mut self, cx: &mut Context<Self>) {
        let Some(board) = self.board.as_ref() else { return };
        let visible: HashSet<_> = self
            .sources
            .values()
            .filter(|source| source.kind != shotpoet_editor::SourceKind::Audio && !source.src.is_empty())
            .map(|source| source.src.as_str())
            .collect();
        let outputs = board.uploads.iter().map(|upload| &upload.output).chain(board.generations.iter().flat_map(|g| &g.outputs));
        for output in outputs {
            let path = match output.kind.as_str() {
                "image" => output.image.as_ref().or(output.file.as_ref()),
                "video" => output.image.as_ref(),
                _ => None,
            };
            let Some(path) = path.filter(|path| output.deleted_at.is_none() && visible.contains(path.as_str())) else { continue };
            let Some(finish) = self.images.request(path) else { continue };
            let files = self.media_files();
            let image = super::Material { id: output.id.clone(), file: path.clone() };
            cx.spawn(async move |this, cx| {
                let result = shotpoet_core::spawn(async move {
                    let path = files.file_of(&image).await?;
                    let bytes = tokio::fs::read(path).await.ok()?;
                    files.active().then_some(bytes)
                })
                .await;
                let image = result.ok().flatten().and_then(|bytes| images::decode(bytes, None));
                let _ = this.update(cx, |this, cx| {
                    if finish(&this.images, image) {
                        cx.notify()
                    }
                });
            })
            .detach();
        }
    }

    /// 读取语音识别的报价（进入剪辑台时一次）
    pub fn load_quote(&mut self, cx: &mut Context<Self>) {
        if self.local_cuts() {
            return;
        }
        if self.canvas_board.is_some() && self.editing.erase_quote.is_none() {
            self.load_erase_quote(cx);
        }
        if self.editing.quote.is_some() {
            return;
        }

        let client = self.client.clone();

        let canvas = self.canvas_board.is_some();
        self.editing.quote_request += 1;
        let request = self.editing.quote_request;
        let epoch = self.epoch;
        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.edit_api(canvas).transcription_quote().await }).await;
            let _ = this.update(cx, |this, cx| {
                if this.epoch != epoch || request != this.editing.quote_request {
                    return;
                }
                if let Ok(Ok(quote)) = result {
                    this.editing.quote = Some(quote);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 读取资源库里上传的音频
    pub fn load_audios(&mut self, cx: &mut Context<Self>) {
        if self.editing.audios_loaded {
            return;
        }

        self.editing.audios_loaded = true;
        let client = self.client.clone();

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.uploads().await }).await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Ok(uploads)) => {
                    use shotpoet_core::api::library::MediaKind;

                    let usable: Vec<_> =
                        uploads.into_iter().filter(|upload| upload.output.file.is_some() && upload.output.deleted_at.is_none()).collect();

                    if this.canvas_board.is_some() {
                        this.add_uploads(&usable);
                        this.resume_cut_saves(cx);
                        this.prefetch_clip_images(cx);
                    }
                    this.editing.audios = usable.into_iter().filter(|upload| upload.output.kind == MediaKind::Audio).collect();
                    cx.notify();
                }
                _ => this.editing.audios_loaded = false,
            });
        })
        .detach();
    }

    /// 上传本机文件到资源库并加入方案 `cut` 的时间线，上传期间换了方案时只存入资源库
    pub fn upload_material(&mut self, path: std::path::PathBuf, cut: Option<String>, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let epoch = self.epoch;
        self.editing.uploading += 1;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let file = shotpoet_core::api::library::UploadFile::path(&path);
            let result = shotpoet_core::spawn(async move { client.upload(&file).await }).await;

            let _ = this.update(cx, |this, cx| {
                this.editing.uploading = this.editing.uploading.saturating_sub(1);

                if this.epoch != epoch {
                    return;
                }

                match result {
                    Ok(Ok(upload)) => {
                        use shotpoet_core::api::library::MediaKind;

                        let kind = upload.output.kind;
                        let id = upload.output.id.clone();
                        let material = Material {
                            kind: match kind {
                                MediaKind::Image => MaterialKind::Image,
                                MediaKind::Audio => MaterialKind::Audio,
                                MediaKind::Video => MaterialKind::Video,
                            },
                            item: if kind == MediaKind::Image {
                                Item { upload: Some(id), duration: Some(3.0), ..Item::default() }
                            } else {
                                Item { upload: Some(id), source_in: Some(0.0), ..Item::default() }
                            },
                            seconds: upload.output.duration as f64,
                        };

                        this.add_uploads(std::slice::from_ref(&upload));
                        if kind == MediaKind::Audio {
                            this.editing.audios.insert(0, upload);
                        }

                        if cut.is_some_and(|cut| this.cut_is_open(&cut)) {
                            this.insert_material(&material, None, cx);
                        }
                        cx.notify();
                    }
                    Ok(Err(error)) => this.failure(&error, "agent.editing.uploadFailed", cx),
                    Err(_) => {}
                }
            });
        })
        .detach();
    }

    // —— 字幕 ——

    /// 由段落提示词里的台词生成字幕：`shotpoet.com` 先核对剧本是否由 AI 写过，字幕带上同样的标记
    pub fn subtitles_from_dialogue(&mut self, cx: &mut Context<Self>) {
        if !self.client.is_com() {
            return self.write_dialogue(false, cx);
        }

        let edit = self.current_edit_ref().map(|edit| edit.key.clone());
        let epoch = self.epoch;
        let versions = self.script_versions(cx);

        cx.spawn(async move |this, cx| {
            let generated = versions.await.is_ok_and(|versions| versions.iter().any(|version| version.author == "agent"));
            let _ = this.update(cx, |this, cx| {
                if this.epoch == epoch && this.current_edit_ref().map(|edit| &edit.key) == edit.as_ref() {
                    this.write_dialogue(generated, cx);
                }
            });
        })
        .detach();
    }

    /// 主轨上每个段落片段的台词按长度分到这个片段的时间里，替换字幕轨的内容
    fn write_dialogue(&mut self, ai_generated: bool, cx: &mut Context<Self>) {
        let timeline = self.current_timeline();
        let layout = self.current_layout(&timeline);
        let Some(board) = self.board.as_ref() else { return };
        let cues: Vec<shotpoet_editor::Cue> = main_track(&timeline)
            .map(|main| {
                main.items
                    .iter()
                    .flat_map(|item| {
                        let shot = item.shot.as_deref().and_then(|key| board.shots.iter().find(|shot| shot.key == key));
                        let place = layout.placements.get(&item.key);

                        match (shot, place) {
                            (Some(shot), Some(place)) => {
                                let mut cues =
                                    shotpoet_editor::distribute(&shotpoet_editor::dialogue_lines(&shot.prompt), place.start, place.length);

                                cues.iter_mut().for_each(|cue| cue.ai_generated = ai_generated);
                                cues
                            }
                            _ => Vec::new(),
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();

        if cues.is_empty() {
            self.notify_editing(t("agent.editing.noDialogue"), false, cx);
            return;
        }

        self.write_subtitles(&timeline, &cues, cx);
    }

    /// 选取字幕文件期间换了方案时不写入
    pub fn import_srt(&mut self, content: &str, cut: &str, cx: &mut Context<Self>) {
        if !self.cut_is_open(cut) {
            self.notify_editing(t("canvasCuts.review"), false, cx);
            return;
        }

        let cues = shotpoet_editor::parse_srt(content);

        if cues.is_empty() {
            self.notify_editing(t("agent.editing.srtInvalid"), false, cx);
            return;
        }

        self.write_subtitles(&self.current_timeline(), &cues, cx);
    }

    fn write_subtitles(&mut self, timeline: &Timeline, cues: &[shotpoet_editor::Cue], cx: &mut Context<Self>) {
        if self.try_change(shotpoet_editor::with_subtitles(timeline, cues), None, cx) {
            self.notify_editing(t_with("agent.editing.subtitlesCreated", &[("count", cues.len().to_string())]), true, cx);
        }
    }
}
