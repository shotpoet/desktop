//! 从当前站点的团队链接或访客链接进入原生画布

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::*;
use url::Url;

use crate::i18n::t;
use crate::store::{AppStore, OpenCanvas};
use crate::theme::{ThemeExt, Typography};
use crate::ui::{button, dialog, toast};

#[derive(Clone)]
pub(crate) enum CanvasLink {
    Guest(OpenCanvas),
    Project { target: OpenCanvas, team: Option<String> },
}

impl CanvasLink {
    fn parse(site: &Url, link: &str) -> Option<Self> {
        let url = Url::parse(link.trim()).ok()?;
        if url.origin() != site.origin() || !url.username().is_empty() || url.password().is_some() {
            return None;
        }
        let query = |key: &str| url.query_pairs().find(|(k, _)| k == key).map(|(_, v)| v.into_owned());
        let path = url.path().trim_matches('/').split('/').collect::<Vec<_>>();
        let (slug, asset, guest) = match path.as_slice() {
            ["c", token] => (*token, None, true),
            ["canvas", slug] => (*slug, None, false),
            ["canvas", slug, asset] | ["canvas", slug, "uploads", asset] if OpenCanvas::valid_slug(asset) => (*slug, Some(*asset), false),
            _ => return None,
        };
        let selected = query(if asset.is_some() { "node" } else { "select" })
            .map(|s| s.split(',').filter(|k| !k.is_empty()).map(str::to_owned).collect())
            .unwrap_or_default();
        let mut target = OpenCanvas::new(slug.to_owned(), selected)?;
        target.asset = asset.map(str::to_owned).or_else(|| query("asset").filter(|s| !s.is_empty()));
        if guest {
            return Some(Self::Guest(target));
        }
        target.marks = query("edit").as_deref() == Some("1") && (target.asset.is_some() || !target.selected.is_empty());
        Some(Self::Project { target, team: query("team") })
    }
}

impl EventEmitter<CanvasLink> for AppStore {}
impl EventEmitter<CanvasLink> for LinkEntry {}

pub(crate) struct LinkEntry {
    site: Url,
    input: Option<Entity<InputState>>,
}

impl LinkEntry {
    pub(crate) fn new(site: &Url) -> Self {
        Self { site: site.clone(), input: None }
    }

    pub(crate) fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(t("canvasLink.placeholder")));
        cx.subscribe(&input, |this, _, event, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.accept(cx);
            }
        })
        .detach();
        input.update(cx, |input, cx| input.focus(window, cx));
        self.input = Some(input);
        cx.notify();
    }

    fn accept(&mut self, cx: &mut Context<Self>) {
        let Some(input) = &self.input else { return };
        let Some(link) = CanvasLink::parse(&self.site, &input.read(cx).value()) else {
            return toast::error(cx, t("canvasLink.invalid"));
        };
        self.close(cx);
        cx.emit(link);
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.input = None;
        cx.notify();
    }
}

impl Render for LinkEntry {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let mut root = div();
        if let Some(input) = &self.input {
            let panel = div()
                .w(px(460f32.min(f32::from(window.viewport_size().width) - 32.)))
                .v_flex()
                .gap(px(16.))
                .p(px(24.))
                .rounded(px(20.))
                .shadow(p.dialog())
                .bg(p.surface)
                .text_color(p.primary)
                .child(div().t_title().child(t("canvasLink.open")))
                .child(Input::new(input).aria_label(t("share.link")))
                .child(
                    div()
                        .h_flex()
                        .justify_end()
                        .gap(px(8.))
                        .child(
                            button::outline("canvas-link-cancel", t("common.cancel"))
                                .on_click(cx.listener(|_, _, window, cx| dialog::leave_in(window, cx, |this, _, cx| this.close(cx)))),
                        )
                        .child(
                            button::dark("canvas-link-open", t("canvasLink.go")).on_click(cx.listener(|this, _, _, cx| this.accept(cx))),
                        ),
                )
                .on_key_down(cx.listener(|_, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        dialog::leave_in(window, cx, |this, _, cx| this.close(cx));
                    }
                }));
            let this = cx.weak_entity();
            root = root.child(dialog::modal(window, p, panel, move |window, cx| {
                let _ = this.update(cx, |_, cx| dialog::leave_in(window, cx, |this, _, cx| this.close(cx)));
            }));
        }
        root
    }
}
