//! 剪辑阶段：剪辑台（顶栏、素材栏、预览、属性面板与多轨时间轴）。
//! 视图是一个实体，各部分的渲染与交互写在同目录的文件里：`timeline`（时间轴）、`material`（素材面板）、`inspector`（片段属性）、`draft`（草稿参数）、
//! `panels`（文本页与字幕页）、`effects`（转场、特效与调节页）、`media`（素材探测、缩略图与波形）、`widgets`（基础部件）、`bar`（顶栏与弹层）

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::Rc,
};

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_editor::{Layout, Timeline, TrackKind};

use crate::i18n::t;
use crate::store::editing::FPS;
use crate::store::{AppStore, PreviewEvent};
use crate::theme::{Palette, ThemeExt, Typography, scoped};

mod bar;
mod color;
mod cut;
mod draft;
pub(crate) mod effects;
pub(crate) mod erase;
mod external;
mod rough;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum CutView {
    #[default]
    Closed,
    Dock,
    Full,
}
impl EventEmitter<CutView> for EditingStage {}
pub mod export;
pub mod export_center;
pub mod export_versions;
mod inspector;
mod material;
mod media;
mod panels;
mod player;
pub mod preview;
pub(crate) mod timeline;
pub(crate) mod widgets;

pub(crate) use cut::RATIOS;
use export::{ExportDialog, ExportDialogEvent};
use export_versions::VersionMenu;
use material::{MaterialDrag, MaterialSort};
use preview::{PreviewView, PreviewViewEvent};
pub(crate) use rough::RoughDialog;
use timeline::{ClipDrag, Marquee, TrimDrag};
use widgets::{NumberEdit, SliderTarget};

/// 时间轴的尺寸：时间尺高、轨道间的分隔线、轨道左端留白、时间线末尾的空白与轨道头宽
pub const RULER: f32 = 32.;
pub const LANE_GAP: f32 = 1.;
pub const INSET: f32 = 16.;
pub const TAIL: f32 = 48.;
pub const HEADER: f32 = 139.;
/// 各面板之间的间隔，以及与外框的距离
pub const GAP: f32 = 8.;

/// 拖动中的操作：鼠标在窗口里的移动与松开交给它处理
pub enum Gesture {
    Slider(SliderTarget),
    /// 在数值框上左右拖动：每 1 像素一级，没有移动时松开后开始输入
    Number {
        target: SliderTarget,
        factor: f64,
        origin: f32,
        start: f64,
        moved: bool,
    },
    Scrub,
    Clip(ClipDrag),
    Trim(TrimDrag),
    Marquee(Marquee),
    Splitter {
        origin: f32,
        start: f32,
    },
    /// 拖动时间轴的横向滚动条：指针移动 1 像素，内容移动 `factor` 像素
    Scrollbar {
        origin: f32,
        start: f32,
        factor: f32,
    },
    Material(Box<MaterialDrag>),
    Color {
        hue: bool,
    },
}

/// 弹出的菜单
#[derive(Clone)]
pub enum Menu {
    Scope,
    /// 方案菜单，参数为触发处的量取键
    Cuts(&'static str),
    Updates,
    Compare,
    /// 一组操作
    Actions {
        anchor: String,
        width: f32,
        rows: Rc<Vec<bar::Action>>,
    },
    Choice(Choice),
    Color(color::ColorPick),
}

/// 选中某一项后的回调：参数为选项的值
pub type PickCallback = Rc<dyn Fn(&mut EditingStage, &str, &mut Context<EditingStage>)>;

/// 一组选项的下拉：`anchor` 为触发处的量取键
#[derive(Clone)]
pub struct Choice {
    pub anchor: String,
    pub options: Vec<(String, String)>,
    pub current: String,
    pub on_pick: PickCallback,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Dialog {
    DeleteCut,
    Transcribe,
}

/// 素材面板的页签
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum MaterialTab {
    Media,
    Audio,
    Text,
    Subtitle,
    Transition,
    Effect,
    Adjust,
}

/// 参数面板里片段属性的页签
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PropTab {
    Text,
    Picture,
    Audio,
    Speed,
    Motion,
    Adjust,
}

/// 画面页的分段
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Basic,
    Mask,
    Cutout,
}

pub(crate) struct CutRename {
    id: String,
    original: String,
    restored: bool,
}

pub struct EditingStage {
    pub(crate) cut_view: CutView,
    transfer: Option<external::Transfer>,
    rough: Option<Entity<rough::RoughDialog>>,
    erase: Option<Entity<erase::EraseDialog>>,
    pub(crate) store: Entity<AppStore>,
    pub(crate) focus: FocusHandle,
    pub(crate) bounds: Rc<RefCell<HashMap<String, Bounds<Pixels>>>>,
    pub(crate) media: media::MediaCache,
    pub(crate) gesture: Option<Gesture>,
    pub(crate) menu: Option<Menu>,
    pub(crate) dialog: Option<Dialog>,
    pub(crate) renaming: Option<CutRename>,
    pub(crate) name_input: Entity<InputState>,
    pub(super) color_input: Entity<InputState>,
    pub(crate) text_input: Entity<TextareaState>,
    /// 文字输入框现在显示的片段
    pub(crate) text_for: Option<String>,
    /// 文字输入框的内容正由界面写入，不当作用户的修改
    pub(crate) text_syncing: bool,
    pub(crate) tab: MaterialTab,
    /// 各页签选中的分栏
    pub(crate) sides: HashMap<MaterialTab, usize>,
    pub(crate) search: Entity<InputState>,
    pub(crate) sort: MaterialSort,
    /// 素材按列表显示
    pub(crate) listing: bool,
    /// 资源库已列出的数量
    pub(crate) listed: usize,
    pub(crate) prop: PropTab,
    pub(crate) look: Look,
    /// 属性分组的折叠状态，没有记录的为展开
    pub(crate) folds: HashMap<&'static str, bool>,
    /// 正在输入的数值框
    pub(crate) number: Option<NumberEdit>,
    pub(crate) number_input: Entity<InputState>,
    /// 草稿参数处于修改状态
    pub(crate) drafting: bool,
    /// 浮层顶栏左侧的留白
    pub(crate) lead: Pixels,
    pub(crate) place: shotpoet_editor::TransitionPlace,
    pub(crate) all_joins: bool,
    /// 时间轴的滚动位置与高度
    pub(crate) scroll: Point<f32>,
    /// 播放时跟随播放头要滚动到的位置
    follow: Option<f32>,
    /// 拖动到时间轴两端时持续滚动的任务与指针位置
    edge_task: Option<Task<()>>,
    edge_pointer: Point<Pixels>,
    pub(crate) timeline_height: Option<f32>,
    pub(crate) trimming: Option<(String, bool)>,
    pub(crate) inspector_scroll: ScrollHandle,
    pub(crate) material_scroll: ScrollHandle,
    /// 素材栏的效果页
    effects: effects::EffectsPage,
    pub(crate) last_size: Size<Pixels>,
    /// 素材拖到时间轴上时的落点与宽度
    pub(crate) incoming: Option<(shotpoet_editor::DropTarget, f32)>,
    pub(crate) fit_for: Option<(Option<String>, i64, bool)>,
    pub(crate) focus_text: bool,
    /// 预览、导出对话框与成片版本下拉
    pub(crate) preview: Entity<PreviewView>,
    pub(crate) version_menu: Entity<VersionMenu>,
    export_dialog: Option<Entity<ExportDialog>>,
    /// 已处理的导出与分享请求次数
    seen_exports: u64,
    seen_shares: u64,
    /// 默认方案要先保存才有标识，保存好后再打开导出对话框
    pending_export: bool,
    /// 预览与编辑状态上次对齐的播放头与播放状态，对齐时只发出有变化的指令
    synced_head: f64,
    synced_playing: bool,
    /// 预览汇报播放头时重画本视图的节流
    painted: std::time::Instant,
}

impl EditingStage {
    pub fn new(store: Entity<AppStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self::watch_comparisons(&store, window, cx);
        cx.observe_global::<crate::theme::Theme>(|_, cx| cx.notify()).detach();
        cx.observe_global::<crate::editors::Settings>(|_, cx| cx.notify()).detach();
        cx.subscribe(&store, |this, _, event: &crate::store::StoreEvent, cx| {
            if matches!(event, crate::store::StoreEvent::ProjectChanged) {
                this.transfer = None;
                cx.notify();
            }
        })
        .detach();

        let name_input = cx.new(|cx| InputState::new(window, cx));
        let text_input = cx.new(|cx| TextareaState::new(window, cx).placeholder(t("agent.editing.textDefault")));

        cx.subscribe(&name_input, |this, _, event: &InputEvent, cx| match event {
            InputEvent::PressEnter { .. } => {
                this.finish_rename(Some(event), cx);
                this.drafting = false;
            }
            InputEvent::Blur => this.finish_rename(Some(event), cx),
            InputEvent::Focus if this.drafting && this.renaming.is_none() => this.start_draft_name(cx),
            _ => {}
        })
        .detach();

        cx.subscribe(&text_input, |this, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) && !this.text_syncing {
                let value = input.read(cx).value().to_string();
                this.edit_text_content(value, cx);
            }
        })
        .detach();

        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t("desktop.cut.search")));

        cx.subscribe(&search, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.reset_listing();
                cx.notify();
            }
        })
        .detach();

        let preview = cx.new(|cx| PreviewView::new(store.clone(), cx));
        let version_menu = cx.new(|cx| VersionMenu::new(store.clone(), "", "", cx));

        // 预览汇报的播放状态写回编辑状态（不重画整个存储，只按 30 帧的节奏重画剪辑台）
        cx.subscribe(&store, |this, store, event: &PreviewEvent, cx| {
            if !matches!(event, PreviewEvent::Changed) {
                return;
            }

            let state = store.read(cx).export.preview;
            let version = store.read(cx).editing.version.is_some();

            store.update(cx, |store, _| {
                if !version {
                    store.editing.playhead = state.position;
                }

                store.editing.playing = state.playing;
            });

            if !version {
                this.synced_head = state.position;
            }

            this.synced_playing = state.playing;
            this.follow_playhead(cx);

            if this.painted.elapsed() >= std::time::Duration::from_millis(33) {
                this.painted = std::time::Instant::now();
                cx.notify();
            }
        })
        .detach();

        // 预览里的选择、拖动与双击文字交给编辑状态
        cx.subscribe(&preview, |this, _, event: &PreviewViewEvent, cx| match event {
            PreviewViewEvent::Select(key) => {
                let keys = key.iter().cloned().collect();

                this.store.update(cx, |store, cx| store.select_items(keys, cx));
            }
            PreviewViewEvent::Change { timeline, tag } => {
                let (timeline, tag) = (timeline.clone(), tag.clone());

                this.store.update(cx, |store, cx| store.change(timeline, Some(tag), cx));
            }
            PreviewViewEvent::EditText => {
                this.focus_text = true;
                cx.notify();
            }
        })
        .detach();

        Self {
            cut_view: CutView::Closed,
            transfer: None,
            rough: None,
            erase: None,
            store,
            focus: cx.focus_handle(),
            bounds: Rc::default(),
            media: Rc::default(),
            gesture: None,
            menu: None,
            dialog: None,
            renaming: None,
            name_input,
            color_input: Self::color_input(window, cx),
            text_input,
            text_for: None,
            text_syncing: false,
            tab: MaterialTab::Media,
            sides: HashMap::new(),
            search,
            sort: MaterialSort::Newest,
            listing: false,
            listed: material::PAGE,
            prop: PropTab::Picture,
            look: Look::Basic,
            folds: HashMap::new(),
            number: None,
            number_input: Self::number_input(window, cx),
            drafting: false,
            lead: px(12.),
            place: shotpoet_editor::TransitionPlace::Join,
            all_joins: false,
            scroll: point(0., 0.),
            follow: None,
            edge_task: None,
            edge_pointer: Point::default(),
            timeline_height: None,
            trimming: None,
            inspector_scroll: ScrollHandle::new(),
            material_scroll: ScrollHandle::new(),
            effects: effects::EffectsPage::default(),
            last_size: size(px(0.), px(0.)),
            incoming: None,
            fit_for: None,
            focus_text: false,
            preview,
            version_menu,
            export_dialog: None,
            seen_exports: 0,
            seen_shares: 0,
            pending_export: false,
            synced_head: 0.0,
            synced_playing: false,
            painted: std::time::Instant::now(),
        }
    }

    /// 量取元素在窗口里的位置：渲染时放一个充满父元素的画布，把它的范围记在 `bounds` 里，事件处理时读取
    pub fn measure(&self, key: &str) -> impl IntoElement + use<> {
        let map = self.bounds.clone();
        let key = key.to_owned();

        canvas(
            move |bounds, _, _| {
                map.borrow_mut().insert(key.clone(), bounds);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    pub fn bounds_of(&self, key: &str) -> Option<Bounds<Pixels>> {
        self.bounds.borrow().get(key).copied()
    }

    /// 当前方案的时间线与布局
    pub fn snapshot(&self, cx: &App) -> (Timeline, Layout) {
        let store = self.store.read(cx);
        let timeline = store.current_timeline();
        let layout = store.current_layout(&timeline);

        (timeline, layout)
    }

    /// 预览区域
    fn preview_pane(&self) -> AnyElement {
        div().size_full().child(self.preview.clone().cached(StyleRefinement::default().size_full())).into_any_element()
    }

    /// 剪辑台收起、在画布节点内播放时对齐预览
    pub(crate) fn sync_inline(&mut self, cx: &mut Context<Self>) {
        let (timeline, _) = self.snapshot(cx);
        self.sync_preview(&timeline, cx);
    }

    /// 把编辑状态对齐到预览：时间线、画幅、选中片段、成片版本、播放与播放头；预览汇报的变化已在 `new` 里写回，这里只发出有差别的指令
    fn sync_preview(&mut self, timeline: &Timeline, cx: &mut Context<Self>) {
        let (format, edit, selected, playing, head, version) = {
            let store = self.store.read(cx);
            let edit = store.current_edit();
            let format = store.board.as_ref().zip(edit.as_ref()).map(|(board, edit)| store.cut_format(board, &edit.episode, timeline));
            let upload = store
                .editing
                .version
                .as_ref()
                .and_then(|key| store.board.as_ref()?.exports.iter().find(|export| &export.key == key)?.upload.clone());
            let selected = match store.editing.selected.as_slice() {
                [key] => Some(key.clone()),
                _ => None,
            };

            (format, edit, selected, store.editing.playing, store.editing.playhead, upload)
        };
        let Some(format) = format else { return };

        self.version_menu.update(cx, |menu, cx| {
            menu.set_edit(edit.as_ref().map_or("", |edit| edit.key.as_str()), edit.as_ref().map_or("", |edit| edit.episode.as_str()), cx)
        });
        self.preview.update(cx, |preview, cx| {
            preview.set_timeline(timeline, format.ratio, &format.resolution, cx);
            preview.set_selected(selected, cx);
            preview.set_version(version, head, cx);
        });

        let store = self.store.clone();

        if playing != self.synced_playing {
            self.synced_playing = playing;
            store.update(cx, |store, cx| if playing { store.play_preview(cx) } else { store.pause_preview(cx) });
        }

        if (head - self.synced_head).abs() > 1e-4 {
            self.synced_head = head;
            store.update(cx, |store, cx| store.seek_preview(head, cx));
        }
    }

    /// 顶栏的导出与分享按钮改了请求次数后，在这里打开对话框
    fn handle_requests(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (exports, shares) = {
            let editing = &self.store.read(cx).editing;

            (editing.export_requests, editing.share_requests)
        };

        if exports != self.seen_exports {
            self.seen_exports = exports;
            self.pending_export = true;
            self.store.update(cx, |store, cx| {
                store.editing.playing = false;
                store.pause_preview(cx);
                store.flush_all(cx);
            });
        }

        if self.pending_export
            && let Some(edit) = self.store.read(cx).current_edit()
            && !edit.key.is_empty()
        {
            self.pending_export = false;
            self.open_export(edit, window, cx);
        }

        if shares != self.seen_shares {
            self.seen_shares = shares;
            self.open_share(window, cx);
        }
    }

    fn open_export(&mut self, edit: shotpoet_editor::Edit, window: &mut Window, cx: &mut Context<Self>) {
        let dialog = cx.new(|cx| ExportDialog::new(self.store.clone(), &edit.key, &edit.episode, edit.timeline.clone(), cx));

        cx.subscribe(&dialog, |this, _, _: &ExportDialogEvent, cx| {
            this.export_dialog = None;
            cx.notify();
        })
        .detach();
        dialog.update(cx, |dialog, cx| dialog.focus(window, cx));

        self.export_dialog = Some(dialog);
        cx.notify();
    }

    /// 分享当前播放的成片版本，没有选版本时分享最新的一版
    fn open_share(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = {
            let store = self.store.read(cx);
            let edit = store.current_edit();
            let versions = edit.map(|edit| VersionMenu::versions(store, &edit.key, &edit.episode)).unwrap_or_default();
            let version =
                store.editing.version.as_ref().and_then(|key| versions.iter().find(|item| &item.key == key)).or(versions.first()).cloned();

            version.and_then(|version| {
                let upload = version.upload.clone()?;
                let output = store.export_output(&upload)?;

                Some(crate::workspace::overlays::ShareTarget {
                    asset: Some(upload),
                    title: version.name.clone(),
                    image: output.image.clone(),
                    video: output.file.clone(),
                    has_original: output.file.as_ref().is_some_and(|file| !file.is_empty()),
                    ..Default::default()
                })
            })
        };

        if let Some(target) = target {
            crate::workspace::overlays::open_share(target, window, cx);
        }
    }

    // —— 快捷键 ——

    /// 空格播放暂停，S 分割，Delete 与 Backspace 删除，⌘D 复制一份，⌘C、⌘V 复制与粘贴，⌘Z 撤销，⇧⌘Z 重做，左右键逐帧（Shift 加左右键一秒），Home、End 到两端，J、K、L 倒放、暂停、播放
    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" && self.menu.is_some() {
            cx.stop_propagation();
            self.finish_rename(None, cx);
            self.menu = None;
            cx.notify();
            return;
        }

        if event.keystroke.key == "escape"
            && match self.gesture.as_ref() {
                Some(Gesture::Clip(drag)) => drag.started,
                Some(Gesture::Material(drag)) => drag.started,
                _ => false,
            }
        {
            self.gesture_end(Point::default(), true, window, cx);
            cx.stop_propagation();
            return;
        }

        if event.keystroke.key == "escape" && self.preview.read(cx).fullscreen() {
            self.preview.update(cx, |preview, cx| preview.toggle_fullscreen(window, cx));
            cx.stop_propagation();
            return;
        }

        if event.keystroke.key == "escape"
            && self.cut_view == CutView::Full
            && self.export_dialog.is_none()
            && self.rough.is_none()
            && self.erase.is_none()
            && self.gesture.is_none()
        {
            cx.emit(CutView::Closed);
            cx.stop_propagation();
            return;
        }
        if self.menu.is_some() || !self.focus.is_focused(window) {
            return;
        }

        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        let command = modifiers.platform || modifiers.control;
        let store = self.store.clone();
        let (timeline, layout) = self.snapshot(cx);
        let handled = |cx: &mut Context<Self>| cx.stop_propagation();

        if command && key == "z" {
            handled(cx);
            store.update(cx, |store, cx| if modifiers.shift { store.redo(cx) } else { store.undo(cx) });
        } else if command && key == "y" {
            handled(cx);
            store.update(cx, |store, cx| store.redo(cx));
        } else if command && key == "d" {
            handled(cx);
            store.update(cx, |store, cx| store.duplicate_selected(cx));
        } else if command && key == "c" {
            if store.read(cx).editing.selected.is_empty() {
                return;
            }

            handled(cx);
            store.update(cx, |store, _| store.copy_selected());
        } else if command && key == "v" {
            if store.read(cx).editing.clipboard.is_empty() {
                return;
            }

            handled(cx);
            store.update(cx, |store, cx| store.paste(cx));
        } else if command || modifiers.alt {
        } else if key == "space" {
            handled(cx);
            store.update(cx, |store, cx| store.toggle_play(cx));
        } else if key == "s" {
            handled(cx);
            store.update(cx, |store, cx| store.split_at_playhead(cx));
        } else if key == "m" {
            handled(cx);
            store.update(cx, |store, cx| store.toggle_bookmark(cx));
        } else if key == "delete" || key == "backspace" {
            if store.read(cx).editing.selected.is_empty() {
                return;
            }

            handled(cx);
            store.update(cx, |store, cx| store.remove_selected(cx));
        } else if key == "left" || key == "right" {
            handled(cx);
            let step = if modifiers.shift { 1.0 } else { 1.0 / FPS };
            let now = store.read(cx).editing.playhead;
            store.update(cx, |store, cx| store.seek(now + if key == "left" { -step } else { step }, cx));
        } else if key == "home" || key == "end" {
            handled(cx);
            store.update(cx, |store, cx| store.seek(if key == "home" { 0.0 } else { layout.duration }, cx));
        } else if key == "j" || key == "k" || key == "l" {
            handled(cx);
            let _ = &timeline;
            // J 向前回退一秒并暂停，K 暂停，L 播放
            store.update(cx, |store, cx| match key {
                "j" => {
                    let now = store.editing.playhead;
                    store.seek(now - 1.0, cx);
                }
                "k" => {
                    if store.editing.playing {
                        store.toggle_play(cx);
                    }
                }
                _ => {
                    if !store.editing.playing {
                        store.toggle_play(cx);
                    }
                }
            });
        }
    }

    // —— 拖动手势 ——

    /// 在窗口级别接收鼠标的移动与松开：只在有拖动时挂上
    fn gesture_layer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();

        canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                let moved = entity.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        let position = event.position;
                        let modifiers = event.modifiers;
                        moved.update(cx, |this, cx| this.gesture_move(position, modifiers, window, cx));
                    }
                });

                let released = entity.clone();
                window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                        let position = event.position;
                        released.update(cx, |this, cx| this.gesture_end(position, false, window, cx));
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }

    fn gesture_move(&mut self, position: Point<Pixels>, modifiers: Modifiers, window: &mut Window, cx: &mut Context<Self>) {
        let _ = window;

        self.drag_to(position, modifiers, cx);
    }

    fn drag_to(&mut self, position: Point<Pixels>, modifiers: Modifiers, cx: &mut Context<Self>) {
        match self.gesture.as_ref() {
            Some(Gesture::Slider(_)) => self.slider_move(position, cx),
            Some(Gesture::Number { .. }) => self.number_move(position, cx),
            Some(Gesture::Scrub) => self.scrub_to(position, cx),
            Some(Gesture::Clip(_)) => self.clip_move(position, modifiers, cx),
            Some(Gesture::Trim(_)) => self.trim_move(position, cx),
            Some(Gesture::Marquee(_)) => self.marquee_move(position, cx),
            Some(Gesture::Splitter { .. }) => self.splitter_move(position, cx),
            Some(Gesture::Scrollbar { origin, start, factor }) => {
                self.scroll.x = (start + (f32::from(position.x) - origin) * factor).max(0.);
                cx.notify();
            }
            Some(Gesture::Material(_)) => self.material_move(position, cx),
            Some(Gesture::Color { hue }) => self.color_move(*hue, position, cx),
            None => {}
        }
    }

    pub(crate) fn gesture_end(&mut self, position: Point<Pixels>, cancel: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(gesture) = self.gesture.take() else { return };

        self.edge_task = None;

        match gesture {
            Gesture::Number { target, factor, start, moved: false, .. } if !cancel => self.edit_number(target, factor, start, window, cx),
            Gesture::Clip(drag) => self.clip_end(drag, cancel, cx),
            Gesture::Trim(_) => {
                self.trimming = None;
            }
            Gesture::Marquee(marquee) => self.marquee_end(marquee, cx),
            Gesture::Material(drag) => self.material_end(*drag, position, cancel, cx),
            _ => {}
        }

        cx.notify();
    }

    // —— 滑块 ——

    pub(crate) fn begin_slider(&mut self, target: SliderTarget, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let _ = window;
        self.gesture = Some(Gesture::Slider(target));
        self.slider_move(position, cx);
    }

    fn slider_move(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(Gesture::Slider(target)) = self.gesture.as_ref() else { return };
        let target = target.clone();
        let Some(bounds) = self.bounds_of(&target.key) else { return };

        let width = f32::from(bounds.size.width).max(1.0);
        let x = f32::from(position.x - bounds.origin.x);
        let fraction = ((x - 6.0) / (width - 12.0).max(1.0)).clamp(0.0, 1.0) as f64;

        self.set_value(&target, target.min + (target.max - target.min) * fraction, cx);
    }

    /// 在数值框上拖动：移动超过 3 像素后开始调整
    fn number_move(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(Gesture::Number { target, origin, start, moved, .. }) = self.gesture.as_mut() else { return };
        let delta = f32::from(position.x) - *origin;

        if !*moved && delta.abs() <= 3.0 {
            return;
        }

        *moved = true;
        let (target, value) = (target.clone(), *start + f64::from(delta) * target.step);

        self.set_value(&target, value, cx);
    }

    /// 按步长取整并限制在范围内后写入
    fn set_value(&mut self, target: &SliderTarget, value: f64, cx: &mut Context<Self>) {
        let value = if target.step > 0.0 { (value / target.step).round() * target.step } else { value };

        (target.apply)(self, value.clamp(target.min, target.max), cx);
    }

    // —— 分隔条 ——

    fn splitter_move(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(Gesture::Splitter { origin, start }) = self.gesture.as_ref() else { return };
        let total = self.bounds_of("body").map_or(600.0, |bounds| f32::from(bounds.size.height));
        let next = (start - (f32::from(position.y) - origin)).clamp(180.0, (total - UPPER).max(180.0));

        self.timeline_height = Some(next.round());
        cx.notify();
    }

    // —— 文字片段的内容 ——

    fn edit_text_content(&mut self, value: String, cx: &mut Context<Self>) {
        let Some(key) = self.text_for.clone() else { return };
        let (timeline, _) = self.snapshot(cx);

        if shotpoet_editor::find_item(&timeline, &key).is_none_or(|(_, item)| item.text.as_deref() == Some(value.as_str())) {
            return;
        }

        self.edit_item(&key, &format!("text:{key}"), cx, move |item| shotpoet_editor::Item { text: Some(value.clone()), ..item.clone() });
    }

    /// 修改一个片段：同一标记的连续修改并为一步撤销
    pub fn edit_item(
        &mut self,
        key: &str,
        tag: &str,
        cx: &mut Context<Self>,
        change: impl Fn(&shotpoet_editor::Item) -> shotpoet_editor::Item,
    ) {
        let tag = tag.to_owned();
        let key = key.to_owned();

        self.store.update(cx, |store, cx| {
            let next = shotpoet_editor::update_item(&store.current_timeline(), &key, change);

            store.change(next, Some(tag), cx);
        });
    }

    /// 剪辑台的色板：浮层与深色主题为剪辑台的深色板，其余为当前主题
    fn palette(&self, cx: &App) -> Palette {
        let p = cx.theme();

        if self.cut_view == CutView::Full || p.dark { Palette::STUDIO } else { p }
    }

    /// 时间线用到的素材：资源库文件与段落视频的标识
    fn used_files(timeline: &Timeline) -> HashSet<String> {
        timeline.tracks.iter().flat_map(|track| &track.items).flat_map(|item| [item.upload.clone(), item.media.clone()]).flatten().collect()
    }
}

impl Render for EditingStage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette(cx);
        if self.cut_view == CutView::Closed && self.store.read(cx).canvas_board.is_some() {
            return scoped(p, div().id("canvas-editor-status").v_flex().flex_none().children(self.transfer_status(p, cx)));
        }
        self.lead = crate::workspace::chrome::lead(window);
        let loaded = self.store.read(cx).board.is_some();

        self.last_size = window.viewport_size();

        let body = if !loaded {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .t_body()
                .text_color(p.tertiary)
                .child(t("common.loading"))
                .into_any_element()
        } else {
            self.render_body(p, window, cx)
        };

        self.handle_requests(window, cx);
        self.show_confirm(cx);

        self.sync_color_input(window, cx);
        let menu = self.render_menu(p, cx);
        let ghost = self.material_ghost(p, cx);
        let focus = self.focus.clone();

        let stage = div().id("editing-stage").key_context("EditingStage").track_focus(&focus);

        #[cfg(target_os = "macos")]
        let stage = stage.when(self.menu.is_none() && focus.is_focused(window), |stage| {
            use gpui_kit::base::input;

            let store = self.store.read(cx);
            stage
                .when(store.can_undo(), |el| {
                    el.on_action(cx.listener(|this, _: &input::Undo, _, cx| this.store.update(cx, AppStore::undo)))
                })
                .when(store.can_redo(), |el| {
                    el.on_action(cx.listener(|this, _: &input::Redo, _, cx| this.store.update(cx, AppStore::redo)))
                })
                .when(!store.editing.selected.is_empty(), |el| {
                    el.on_action(cx.listener(|this, _: &input::Copy, _, cx| {
                        this.store.update(cx, |store, _| store.copy_selected());
                        cx.notify();
                    }))
                    .on_action(cx.listener(|this, _: &input::Cut, _, cx| {
                        this.store.update(cx, |store, cx| {
                            store.copy_selected();
                            store.remove_selected(cx);
                        })
                    }))
                })
                .when(!store.editing.clipboard.is_empty(), |el| {
                    el.on_action(cx.listener(|this, _: &input::Paste, _, cx| this.store.update(cx, AppStore::paste)))
                })
                .on_action(cx.listener(|this, _: &input::SelectAll, _, cx| {
                    this.store.update(cx, |store, cx| {
                        let keys = store
                            .current_timeline()
                            .tracks
                            .into_iter()
                            .filter(|track| !track.locked.unwrap_or(false))
                            .flat_map(|track| track.items.into_iter().map(|item| item.key))
                            .collect();
                        store.select_items(keys, cx);
                    });
                }))
        });

        let stage = stage
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| this.on_key(event, window, cx)))
            .capture_any_mouse_down(cx.listener(|this, _, window, cx| {
                window.focus(&this.focus, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, window, cx| {
                    if this.gesture.is_some() {
                        this.gesture_end(event.position, false, window, cx);
                    }
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                if this.gesture.is_some() && event.pressed_button == Some(MouseButton::Left) {
                    this.gesture_move(event.position, event.modifiers, window, cx);
                }
            }))
            .relative()
            .size_full()
            .child(if self.cut_view != CutView::Closed {
                body
            } else {
                crate::workspace::card::CardShell::new(crate::stages::Stage::Editing, t("agent.workspace.editing"))
                    .scroll(false)
                    .body(div().v_flex().size_full().child(body))
                    .into_any_element()
            })
            .when(self.gesture.is_some(), |root| root.child(self.gesture_layer(cx)))
            .children(menu)
            .children(self.rough_view(cx))
            .children(self.erase_view(cx))
            .children(self.export_dialog.clone())
            .children(ghost)
            .child(self.measure("editing-root"));

        scoped(p, stage)
    }
}

impl EditingStage {
    /// 剪辑台：顶栏，中部为素材栏、预览与属性面板，底部为时间轴
    fn render_body(&mut self, p: Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (has_edit, collection_empty) = {
            let store = self.store.read(cx);
            let edit = store.current_edit();
            let episodes = store.board.as_ref().map_or(0, |board| board.episodes.len());

            (edit.is_some(), episodes == 0 && store.canvas_board.is_none())
        };

        if collection_empty {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .p(px(24.))
                .t_body()
                .text_color(p.tertiary)
                .text_center()
                .child(t("agent.editing.noEpisodes"))
                .into_any_element();
        }

        let bar = div().v_flex().flex_none().child(self.render_bar(p, cx)).children(self.transfer_status(p, cx));

        if !has_edit && self.cut_view != CutView::Closed {
            let failed = self.store.read(cx).editing.cuts_failed;
            return div()
                .v_flex()
                .size_full()
                .child(bar)
                .child(
                    div()
                        .flex_1()
                        .h_flex()
                        .gap_2()
                        .items_center()
                        .justify_center()
                        .t_body()
                        .child(t(if failed { "canvas.cut.loadFailed" } else { "canvas.addTo.loading" }))
                        .when(failed, |d| {
                            d.child(
                                crate::ui::button::outline("retry-cut", t("common.retry"))
                                    .on_click(cx.listener(|this, _, _, cx| this.store.update(cx, AppStore::edit_reload_board))),
                            )
                        }),
                )
                .into_any_element();
        }
        if !has_edit {
            let empty = div().flex_1().flex().items_center().justify_center().p(px(24.)).child(
                div()
                    .v_flex()
                    .items_center()
                    .gap_4()
                    .child(div().t_body().text_color(p.tertiary).child(t("agent.editing.collectionEmpty")))
                    .child(
                        div()
                            .id("new-collection")
                            .h_flex()
                            .h(px(32.))
                            .px(px(12.))
                            .gap_2()
                            .items_center()
                            .rounded(px(8.))
                            .bg(p.primary)
                            .text_color(p.inverse)
                            .t_body_strong()
                            .cursor_pointer()
                            .child(crate::ui::icon("plus", 20, p.inverse))
                            .child(t("agent.editing.newCollection"))
                            .on_click(cx.listener(|this, _, _, cx| this.store.update(cx, |store, cx| store.create_cut(None, None, cx)))),
                    ),
            );

            return div().v_flex().size_full().child(bar).child(empty).into_any_element();
        }

        let (timeline, layout) = self.snapshot(cx);
        self.measure_clips(&timeline, cx);
        self.sync_preview(&timeline, cx);
        if self.cut_view == CutView::Dock {
            let root = self.bounds_of("editing-root");
            let height = root.map_or(260., |b| f32::from(b.size.height) - 52. - GAP);
            let width = root.map_or(f32::from(self.last_size.width), |b| f32::from(b.size.width));
            let timeline_view = self.render_timeline(p, &timeline, &layout, height.max(150.), window, cx);
            let player = self.small_player(p, &layout, cx);
            return div()
                .id("canvas-docked")
                .v_flex()
                .size_full()
                .child(bar)
                .child(
                    div()
                        .h_flex()
                        .flex_1()
                        .min_h_0()
                        .gap(px(GAP))
                        .px(px(GAP))
                        .pb(px(GAP))
                        .child(div().w(px((width * 0.29).clamp(168., 440.))).flex_none().h_full().child(player))
                        .child(panel(p).flex_1().min_w_0().h_full().rounded(px(12.)).child(timeline_view)),
                )
                .child(self.measure("body"))
                .into_any_element();
        }
        let (width, total) = self.bounds_of("body").map_or_else(
            || (f32::from(self.last_size.width) - 24., f32::from(self.last_size.height) - 88.),
            |body| (f32::from(body.size.width), f32::from(body.size.height)),
        );
        // 默认高度为主体的四成
        let height = self.timeline_height.unwrap_or((total * 0.4).round()).clamp(180., (total - UPPER).max(180.));
        let side = (width * 0.316).round().clamp(300., 447.);
        let material = self.render_material_panel(side, p, window, cx);
        let player = self.player(p, &timeline, &layout, cx);
        let inspector = self.render_inspector(p, &timeline, &layout, window, cx);
        let timeline_view = self.render_timeline(p, &timeline, &layout, height, window, cx);

        div()
            .id("editing-page")
            .v_flex()
            .size_full()
            .rounded(px(20.))
            .bg(p.background)
            .child(bar)
            .child(
                div()
                    .id("editing-body")
                    .relative()
                    .v_flex()
                    .flex_1()
                    .min_h_0()
                    .child(div().h_flex().flex_1().min_h_0().gap(px(GAP)).px(px(GAP)).child(material).child(player).child(inspector))
                    .child(
                        div()
                            .id("timeline-splitter")
                            .h(px(GAP))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_row_resize()
                            .group("splitter")
                            .child(
                                div().h(px(3.)).w(px(40.)).rounded_full().group_hover("splitter", move |style| style.bg(p.border_strong)),
                            )
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                    this.gesture = Some(Gesture::Splitter { origin: f32::from(event.position.y), start: height });
                                    cx.notify();
                                }),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .pl(px(GAP))
                            .h(px(height))
                            .child(panel(p).size_full().rounded_tl(px(16.)).rounded_bl(px(12.)).rounded_br(px(20.)).child(timeline_view)),
                    )
                    .child(self.measure("body")),
            )
            .into_any_element()
    }
}

/// 时间轴以外的区域至少保留的高度
const UPPER: f32 = 308.;

/// 剪辑台的面板：`surface` 底加 1px 描边
pub(crate) fn panel(p: Palette) -> Div {
    div().relative().overflow_hidden().bg(p.surface).border_1().border_color(p.border)
}
