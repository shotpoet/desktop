//! 从资产库选择：历史记录、个人资产库与我上传的，可多选

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::api::library::MediaKind;

use super::{Asset, TABS, Tab, collect};
use crate::i18n::{t, t_with};
use crate::images::Thumb;
use crate::store::AppStore;
use crate::theme::{ThemeExt, Typography};
use crate::ui::icon;
use crate::ui::motion::enter;
use crate::ui::paper::pulse;
use crate::ui::picker::{GAP, INSET, Sheet, Tile, sunken_search};

/// 一次显示的资产数，滚动到底部时增加
const STEP: usize = 60;

/// 选中的一个资产：名称、类型与原文件地址
pub struct Chosen {
    pub name: String,
    pub kind: MediaKind,
    pub file: String,
}

pub struct AssetsPicked(pub Vec<Chosen>);

impl EventEmitter<AssetsPicked> for AssetPicker {}
impl EventEmitter<DismissEvent> for AssetPicker {}

pub struct AssetPicker {
    store: Entity<AppStore>,
    tab: usize,
    picked: Vec<String>,
    shown: usize,
    query: Entity<InputState>,
    focus: FocusHandle,
}

impl AssetPicker {
    pub fn new(store: Entity<AppStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder(t("desktop.assets.search")));
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&query, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.shown = STEP;
                cx.notify();
            }
        })
        .detach();
        store.update(cx, |store, cx| store.pull_library(cx));
        let focus = cx.focus_handle();
        focus.focus(window, cx);

        Self { store, tab: 0, picked: Vec::new(), shown: STEP, query, focus }
    }

    fn accept(&mut self, cx: &mut Context<Self>) {
        let mut all: Vec<Asset> =
            [Tab::History, Tab::Uploads].into_iter().flat_map(|tab| collect(&self.store.read(cx).library, tab)).collect();
        let chosen = self
            .picked
            .iter()
            .filter_map(|id| {
                let at = all.iter().position(|asset| asset.id == *id)?;
                let asset = all.swap_remove(at);
                Some(Chosen { name: asset.name, kind: asset.kind, file: asset.file.or(asset.image)? })
            })
            .collect();
        cx.emit(AssetsPicked(chosen));
        cx.emit(DismissEvent);
    }
}

impl Render for AssetPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let keyword = self.query.read(cx).value().trim().to_lowercase();
        let (loaded, images, assets) = {
            let store = self.store.read(cx);
            (store.library.loaded, store.images.clone(), collect(&store.library, TABS[self.tab]))
        };
        let mut assets: Vec<Asset> =
            assets.into_iter().filter(|asset| keyword.is_empty() || asset.name.to_lowercase().contains(&keyword)).collect();
        let more = assets.len() > self.shown;
        assets.truncate(self.shown);
        let paths = assets.iter().filter_map(|asset| asset.image.clone()).filter(|path| images.get(path).is_none()).collect::<Vec<_>>();
        if !paths.is_empty() {
            let store = self.store.clone();
            cx.defer(move |cx| store.update(cx, |store, cx| store.prefetch_paths(paths, cx)));
        }
        let width = Sheet::width(window, 1024.);
        let columns = ((width - INSET * 2. + GAP) / (148. + GAP)).floor().clamp(3., 6.);
        let cell = ((width - INSET * 2. - GAP * (columns - 1.)) / columns * 50.).floor() / 50.;
        let grid = || div().h_flex().flex_wrap().gap(px(GAP));

        let body = if !loaded {
            grid()
                .children((0..18usize).map(|index| {
                    pulse(("asset-pick-skeleton", index), div().size(px(cell)).mb(px(28.)).rounded(px(12.)).bg(p.surface_hover))
                }))
                .into_any_element()
        } else if assets.is_empty() {
            let text = if keyword.is_empty() { "desktop.assets.empty" } else { "desktop.assets.noMatch" };
            div().pt(px(180.)).flex().justify_center().t_body().text_color(p.tertiary).child(t(text)).into_any_element()
        } else {
            let tiles = assets
                .into_iter()
                .enumerate()
                .map(|(index, asset)| {
                    let picture = match asset.image.as_deref().and_then(|path| images.get(path)) {
                        Some(Thumb::Ready(image)) => {
                            img(ImageSource::Image(image)).size_full().rounded(px(12.)).object_fit(ObjectFit::Cover).into_any_element()
                        }
                        _ => {
                            let glyph = if asset.kind == MediaKind::Audio { "music" } else { "media-image" };
                            div().size_full().flex().items_center().justify_center().child(icon(glyph, 28, p.disabled)).into_any_element()
                        }
                    };
                    let page = cx.weak_entity();
                    let id = asset.id.clone();
                    let tile = Tile::new(format!("asset-pick-{}", asset.id), (cell, cell), picture)
                        .label(asset.name.clone())
                        .selected(self.picked.contains(&asset.id))
                        .badge((asset.kind == MediaKind::Video).then(|| {
                            div()
                                .size(px(24.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_full()
                                .bg(rgba(0x0000007A))
                                .child(icon("play", 12, p.on_image))
                        }))
                        .show(window, cx, move |_, _, cx| {
                            let _ = page.update(cx, |this, cx| {
                                match this.picked.iter().position(|item| *item == id) {
                                    Some(at) => drop(this.picked.remove(at)),
                                    None => this.picked.push(id.clone()),
                                }
                                cx.notify();
                            });
                        });
                    enter(("asset-pick", self.tab * 10_000 + index), index / columns as usize, tile)
                })
                .collect::<Vec<_>>();
            div()
                .v_flex()
                .items_center()
                .gap(px(16.))
                .child(grid().w_full().children(tiles))
                .when(more, |list| {
                    list.child(crate::ui::button::outline("asset-pick-more", t("desktop.assets.more")).wide().on_click(cx.listener(
                        |this, _, _, cx| {
                            this.shown += STEP;
                            cx.notify();
                        },
                    )))
                })
                .into_any_element()
        };

        let count = self.picked.len();
        let (tab, close, accept) = (cx.weak_entity(), cx.weak_entity(), cx.weak_entity());
        Sheet::new((width, 762.), self.focus.clone(), body, move |_, cx| {
            let _ = close.update(cx, |_, cx| cx.emit(DismissEvent));
        })
        .tabs(TABS.iter().map(|tab| t(tab.label())).collect(), self.tab, move |index, _, cx| {
            let _ = tab.update(cx, |this, cx| {
                this.tab = index;
                this.shown = STEP;
                cx.notify();
            });
        })
        .bar(vec![sunken_search("asset-pick-search", &self.query, None, p).into_any_element()])
        .status(if count > 0 { t_with("desktop.assets.picked", &[("count", count.to_string())]) } else { String::new() })
        .ok(t("desktop.assets.use"), count > 0, move |_, cx| {
            let _ = accept.update(cx, |this, cx| this.accept(cx));
        })
        .show(window, cx)
    }
}
