//! 端口的连接菜单与节点的右键菜单：36 高的菜单项，用不上的项置灰

use super::*;
use crate::ui::menu;
use crate::ui::wash::Wash as _;

const LINK_WIDTH: f32 = 248.;
const NODE_WIDTH: f32 = 256.;

type Run = Rc<dyn Fn(&mut Canvas, &ClickEvent, &mut Window, &mut Context<Canvas>)>;

struct Entry {
    id: &'static str,
    glyph: &'static str,
    label: String,
    trail: Option<&'static str>,
    /// 打开下一级面板
    deeper: bool,
    /// 为空时不可用
    run: Option<Run>,
}

impl Entry {
    fn new(
        id: &'static str,
        glyph: &'static str,
        label: String,
        enabled: bool,
        run: impl Fn(&mut Canvas, &ClickEvent, &mut Window, &mut Context<Canvas>) + 'static,
    ) -> Self {
        Self { id, glyph, label, trail: None, deeper: false, run: enabled.then(|| Rc::new(run) as Run) }
    }

    fn trail(mut self, keys: &'static str) -> Self {
        self.trail = Some(keys);
        self
    }

    fn view(self, p: Palette, cx: &Context<Canvas>) -> AnyElement {
        let enabled = self.run.is_some();
        let color = if enabled { p.primary } else { p.disabled };
        div()
            .id(self.id)
            .h_flex()
            .flex_none()
            .items_center()
            .h(px(36.))
            .px(px(8.))
            .gap(px(8.))
            .rounded(px(12.))
            .t_body()
            .text_color(color)
            .when(self.run.is_some(), |el| el.wash_press(p.surface_hover, p.surface_pressed))
            .child(icon(self.glyph, 20, color))
            .child(div().flex_1().min_w_0().truncate().child(self.label))
            .children(
                self.trail.map(|keys| div().flex_none().t_caption().text_color(if enabled { p.tertiary } else { p.disabled }).child(keys)),
            )
            .when(self.deeper, |d| d.child(icon("chevron-right", 16, p.tertiary)))
            .when_some(self.run, |d, run| {
                d.cursor_pointer().on_click(cx.listener(move |this, event: &ClickEvent, window, cx| run(this, event, window, cx)))
            })
            .into_any_element()
    }
}

fn make(kind: &'static str, role: Option<&'static str>) -> impl Fn(&mut Canvas, &ClickEvent, &mut Window, &mut Context<Canvas>) + 'static {
    move |this, _, _, cx| this.create(kind, role, cx)
}

fn head(label: String, color: Rgba) -> AnyElement {
    div().flex_none().h(px(32.)).px(px(8.)).flex().items_center().t_caption().text_color(color).child(label).into_any_element()
}

impl Canvas {
    /// 菜单卡片：在 `at` 处展开，放不下时移入画布
    #[allow(clippy::too_many_arguments)]
    fn menu_card(
        &self,
        id: &'static str,
        at: XY,
        width: f32,
        rows: Vec<AnyElement>,
        height: f32,
        p: Palette,
        cx: &Context<Self>,
    ) -> AnyElement {
        let (w, h) = (self.visible_size().0, self.size.1);
        let height = height.min(h - 16.);
        let x = at.0.min(w - width - 8.).max(8.);
        let y = at.1.min(h - height - 8.).max(8.);
        let card = menu::card(p)
            .id(id)
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(width))
            .max_h(px(height))
            .gap(px(1.))
            .overflow_y_scroll()
            .occlude()
            .children(rows);
        if cx.reduce_motion() {
            return card.into_any_element();
        }
        let key = SharedString::from(format!("{id}-{}-{}", at.0 as i32, at.1 as i32));
        card.with_animation(key, Animation::new(Duration::from_millis(220)), move |card, t| {
            let t = ui::motion::cubic_out(t);
            card.opacity(t).top(px(y - 6. * (1. - t)))
        })
        .into_any_element()
    }

    /// 左端口的菜单：为选中的草稿新建上游节点
    pub(in crate::canvas) fn feed_menu(&mut self, landing: edit::Landing, clicked: Option<XY>, cx: &mut Context<Self>) {
        self.panel = Some(Panel::Feed);
        self.anchor = clicked;
        self.branch = None;
        self.sources.clear();
        self.wire_drop = Some(landing);
        self.fetch_fixed_models(cx);
        cx.notify();
    }

    fn feeds(&self, cx: &Context<Self>) -> Vec<Entry> {
        let target = self.selected.first().and_then(|id| self.node(id));
        let kind = target.map(media).unwrap_or_default();
        let operation = target.and_then(|node| self.card_draft(node)["audio"]["operation"].as_str()).unwrap_or_default();
        let models = &self.store.read(cx).acct.models;
        let has = |kind: Kind| models.iter().any(|model| model.kind == kind);
        let live = self.realtime();
        let feed =
            |kind: &'static str| move |this: &mut Canvas, _: &ClickEvent, _: &mut Window, cx: &mut Context<Canvas>| this.feed(kind, cx);
        let idle = |_: &mut Canvas, _: &ClickEvent, _: &mut Window, _: &mut Context<Canvas>| {};
        vec![
            Entry::new("feed-text", "text-node", t("canvas.labels.text"), live && operation != "separate", feed("text")),
            Entry::new("feed-image", "picture", t("canvas.add.image"), kind != "audio" && has(Kind::Image), feed("image")),
            Entry::new(
                "feed-video",
                "clapper",
                t("canvas.add.video"),
                has(Kind::Video) && (kind == "video" || (kind == "audio" && self.operation_available("dub", false))),
                feed("video"),
            ),
            Entry::new("feed-cut", "scissors", t("desktop.canvas.editor"), false, idle),
            Entry::new("feed-box", "box-3d", t("desktop.canvas.wire.box"), false, idle),
            Entry::new("feed-watch", "view-list", t("desktop.canvas.wire.watch"), false, idle),
            Entry::new(
                "feed-audio",
                "music",
                t("common.audio"),
                live && matches!(kind, "video" | "audio") && self.new_audio_operation().is_some(),
                feed("audio"),
            ),
            Entry::new("feed-script", "agent-script", t("canvas.labels.script"), false, idle),
            Entry::new("feed-node", "link", t("desktop.canvas.wire.reference"), self.owner(), |this, _, window, cx| {
                let drop = this.wire_drop;
                this.open_inputs(false, window, cx);
                this.wire_drop = drop.filter(|_| !this.auto);
            }),
        ]
    }

    fn continuations(&self) -> Vec<Entry> {
        let Some(main) = self.main_source() else { return vec![] };
        let category = media(main);
        let words = matches!(category, "text" | "script");
        let still = inspector::sources::matches_role(main, "ref", output(main));
        let sound = self.sources.iter().any(|id| self.node(id).is_some_and(|node| media(node) == "audio"));
        let ready = output(main)["status"] == "succeeded" && matches!(category, "image" | "video");
        let live = self.owner() && self.realtime();
        let written = !self.copy_fields(main)["text"].as_str().unwrap_or_default().trim().is_empty();
        let idle = |_: &mut Canvas, _: &ClickEvent, _: &mut Window, _: &mut Context<Canvas>| {};
        let video = match category {
            "text" | "script" => "prompt",
            "audio" => "audio",
            "video" => "video",
            _ => "start",
        };
        let audio = match category {
            "text" | "script" => Some("speech"),
            "video" => Some("dub"),
            "audio" => Some("separate"),
            _ => None,
        }
        .filter(|op| self.realtime() && self.operation_available(op, false));
        let sources = self.sources.clone();
        let source = key(main).to_owned();
        let mut entries = vec![
            Entry::new("link-text", "text-node", t("canvas.labels.text"), live && ready, make("text", None)),
            Entry::new(
                "link-image",
                "picture",
                t("canvas.add.image"),
                words || (still && !sound),
                make("image", Some(if words { "prompt" } else { "ref" })),
            ),
            Entry::new(
                "link-video",
                "clapper",
                t("canvas.add.video"),
                words || still || matches!(category, "audio" | "video"),
                make("video", Some(video)),
            ),
            Entry::new(
                "link-cut",
                "scissors",
                t("desktop.canvas.editor"),
                self.owner() && matches!(main["kind"].as_str(), Some("generation" | "asset")),
                move |this, _, window, cx| {
                    this.select(sources.clone(), cx);
                    this.toggle_cut(true, window, cx);
                },
            ),
            Entry::new("link-box", "box-3d", t("desktop.canvas.wire.box"), false, idle),
            Entry::new(
                "link-watch",
                "view-list",
                t("desktop.canvas.wire.watch"),
                live && ready && category == "video",
                move |this, _, _, cx| {
                    this.select(vec![source.clone()], cx);
                    this.prepare_watch(cx);
                },
            ),
            Entry::new("link-audio", "music", t("common.audio"), audio.is_some(), make("audio", audio)),
            Entry::new(
                "link-script",
                "agent-script",
                t("canvas.labels.script"),
                live && category == "text" && written,
                make("script", None),
            ),
            Entry::new("link-node", "link", t("desktop.canvas.wire.reference"), false, idle),
        ];
        if self.realtime() && still && category == "image" && output(main)["image"].is_string() {
            entries.push(Entry::new("link-motion", "type-video", t("canvasMotion.title"), true, |this, _, _, cx| this.new_motion(cx)));
        }
        entries
    }

    /// 从端口拖出或点击端口后的连接菜单
    pub(super) fn link_menu(&self, cx: &Context<Self>) -> AnyElement {
        let p = cx.theme();
        let feeding = self.panel == Some(Panel::Feed);
        let entries = if feeding { self.feeds(cx) } else { self.continuations() };
        let height = entries.len() as f32 * 37. + 48.;
        let at = match (self.wire_drop, self.anchor, self.branch) {
            (Some(drop), None, _) | (Some(drop), Some(_), None) if !feeding || self.anchor.is_none() => {
                let (x, y) = self.screen(drop.point.0, drop.point.1);
                let below = y + 44.;
                (x - 24., if below + height > self.size.1 - 8. { y - 44. - height } else { below })
            }
            (_, Some((x, y)), _) => (x + 16., y - 40.),
            (_, _, Some(branch)) => (branch.at.0 + 16., branch.at.1 - 40.),
            _ => self.center(),
        };
        let title = t(if feeding { "desktop.canvas.wire.context" } else { "desktop.canvas.wire.generate" });
        let rows = std::iter::once(head(title, p.tertiary)).chain(entries.into_iter().map(|entry| entry.view(p, cx))).collect();
        self.menu_card("canvas-link-menu", at, LINK_WIDTH, rows, height, p, cx)
    }

    /// 节点的右键菜单。选中多个时只列出共有的操作
    pub(super) fn node_menu(&self, cx: &Context<Self>) -> AnyElement {
        let p = cx.theme();
        let Some(at) = self.anchor else { return div().into_any_element() };
        let many = self.selected.len() > 1;
        let node = self.selected.first().filter(|_| !many).and_then(|id| self.node(id));
        let cut = node.is_some_and(|node| node["cut"].is_object());
        let close = |this: &mut Canvas| {
            this.panel = None;
            this.anchor = None;
        };
        let copy = Entry::new("menu-copy", "copy", t("desktop.canvas.menu.copy"), !cut, |this, _, _, cx| this.copy_selection(cx));
        let allowed = node.is_none_or(|node| match node["kind"].as_str() {
            Some("asset") => false,
            Some("generation") => pieces::can_duplicate_as_draft(node),
            _ => !cut,
        });
        let duplicate = Entry::new("menu-duplicate", "add-node", t("canvas.menu.duplicateSelected"), allowed, |this, _, _, cx| {
            this.duplicate(None, cx)
        });
        let remove = Entry::new("menu-remove", "delete", t("canvas.menu.delete"), true, |this, event, window, cx| {
            this.ask_remove(event.position(), window, cx);
        });
        let mut more = Entry::new("menu-more", "more-dots", t("desktop.canvas.menu.more"), true, |this, _, _, cx| {
            this.panel = Some(Panel::Selection);
            cx.notify();
        });
        more.deeper = true;
        let mac = cfg!(target_os = "macos");
        let mut rows = vec![];
        let entries = if many {
            rows.push(head(t_with("canvas.menu.selected", &[("count", self.selected.len().to_string())]), p.disabled));
            vec![
                copy,
                duplicate,
                Entry::new("menu-group", "layers", t("canvas.menu.group"), !self.busy, move |this, _, _, cx| {
                    close(this);
                    this.group(false, cx);
                }),
                Entry::new("menu-tidy", "tidy", t("desktop.canvas.menu.tidy"), !self.auto, move |this, _, _, cx| {
                    close(this);
                    this.tidy_selection(cx);
                }),
                remove,
                more,
            ]
        } else {
            let asset = media::Asset::selected(self).filter(|_| self.owner());
            let favorite = node.is_some_and(|node| output(node)["favorite"] == true);
            let save = if favorite { "library.removeFavorite" } else { "desktop.canvas.menu.save" };
            let (kept, look) = (asset.clone(), self.look_source(cx));
            vec![
                Entry::new("menu-save", "folder", t(save), asset.is_some(), move |this, _, _, cx| {
                    close(this);
                    if let Some(asset) = kept.clone() {
                        this.favorite_output(asset, !favorite, cx);
                    }
                }),
                Entry::new(
                    "menu-subject",
                    "asset-character",
                    t("desktop.canvas.menu.subject"),
                    look.is_some(),
                    move |this, _, window, cx| {
                        if let Some(look) = &look {
                            this.open_look(look, window, cx);
                        }
                    },
                ),
                Entry::new("menu-download", "download", t("common.download"), self.can_download_selection(), move |this, _, _, cx| {
                    close(this);
                    this.download_media(cx);
                }),
                copy.trail(if mac { "⌘ C" } else { "Ctrl C" }),
                duplicate.trail(if mac { "⌘ D" } else { "Ctrl D" }),
                Entry::new("menu-paste", "paste", t("canvas.menu.paste"), true, |this, _, _, cx| {
                    this.paste(cx);
                    this.panel = None;
                    cx.notify();
                })
                .trail(if mac { "⌘ V" } else { "Ctrl V" }),
                remove.trail(if mac { "⌫" } else { "Del" }),
                Entry::new(
                    "menu-clipboard",
                    "copy",
                    t("desktop.canvas.menu.clipboard"),
                    node.is_some_and(clippable),
                    move |this, _, _, cx| {
                        close(this);
                        this.copy_content(cx);
                    },
                ),
                more,
            ]
        };
        let height = entries.len() as f32 * 37. + 16. + if many { 33. } else { 0. };
        rows.extend(entries.into_iter().map(|entry| entry.view(p, cx)));
        self.menu_card("canvas-node-menu", at, NODE_WIDTH, rows, height, p, cx)
    }

    /// 把节点的画面或文字放进系统剪贴板
    fn copy_content(&mut self, cx: &mut Context<Self>) {
        let Some(node) = self.selected.first().and_then(|id| self.node(id)) else { return };
        if matches!(media(node), "text" | "script") {
            let text = self.copy_fields(node)["text"].as_str().unwrap_or_default().to_owned();
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            return toast::show(cx, t("desktop.canvas.menu.copied"), true);
        }
        let client = self.client(cx);
        let Some(path) = output(node)["image"].as_str().and_then(|file| client.media_path(file)) else { return };
        cx.spawn(async move |this, cx| {
            let bytes = shotpoet_core::spawn(async move { client.bytes(&path).await }).await;
            let picture = match bytes {
                Ok(Ok((bytes, _))) => cx.background_spawn(async move { png(&bytes) }).await,
                _ => None,
            };
            let _ = this.update(cx, |_, cx| match picture {
                Some(data) => {
                    cx.write_to_clipboard(ClipboardItem::new_image(&Image::from_bytes(ImageFormat::Png, data)));
                    toast::show(cx, t("desktop.canvas.menu.copied"), true);
                }
                None => toast::error(cx, t("desktop.canvas.menu.copyFailed")),
            });
        })
        .detach();
    }
}

fn clippable(node: &Value) -> bool {
    match media(node) {
        "text" | "script" => node["text"].as_str().is_some_and(|text| !text.trim().is_empty()),
        "image" => output(node)["status"] == "succeeded" && output(node)["image"].is_string(),
        _ => false,
    }
}

fn png(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut data = std::io::Cursor::new(Vec::new());
    image::load_from_memory(bytes).ok()?.write_to(&mut data, image::ImageFormat::Png).ok()?;
    Some(data.into_inner())
}
