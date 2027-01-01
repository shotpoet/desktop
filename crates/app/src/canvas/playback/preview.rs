//! 当前节点的全屏预览。翻页与缩放只改变本机视图

use super::*;
use shotpoet_core::api::Client;

mod view;

fn outputs(node: &Value) -> &[Value] {
    if node["kind"] == "asset" { std::slice::from_ref(&node["upload"]["output"]) } else { array(&node["generation"]["outputs"]) }
}

fn file<'a>(node: &Value, out: &'a Value) -> Option<&'a str> {
    let kind = media(node);
    let permitted = layout::output_ready(out)
        || (node["kind"] == "asset" && out["status"].is_null() && out["deletedAt"].is_null() && out["pending"] != true);
    if !permitted || !matches!(kind, "image" | "video" | "audio") {
        return None;
    }
    let fields = if kind == "image" { ["file", kind] } else { [kind, "file"] };
    fields.into_iter().filter_map(|field| out[field].as_str()).find(|s| !s.is_empty())
}

struct Entry {
    index: usize,
    track: Rc<Track>,
    label: String,
    input: Option<Input>,
    size: XY,
    duration: f64,
    thumbnail: Option<Arc<Image>>,
}

impl Entry {
    fn label_for<'a>(&'a self, node: &'a Value) -> &'a str {
        if self.track.asset.is_empty() {
            return &self.label;
        }
        outputs(node).get(self.index).and_then(crate::canvas::edit::display_name).unwrap_or(&self.track.asset)
    }

    fn current(&self, node: &Value) -> bool {
        let record = &node["generation"];
        if self.track.asset.is_empty() {
            let field = if self.input.is_none() {
                "refs"
            } else if self.track.audio {
                "audios"
            } else {
                "videos"
            };
            return (field == "refs" && record["endFrame"] == self.track.path)
                || array(&record[field]).iter().any(|path| *path == self.track.path);
        }
        let kind = media(node);
        (kind == "image") == self.input.is_none()
            && (kind == "audio") == self.track.audio
            && outputs(node)
                .get(self.index)
                .is_some_and(|out| out["id"] == self.track.asset && file(node, out) == Some(self.track.path.as_str()))
    }
}

struct Fetch {
    abort: tokio::task::AbortHandle,
    _task: Task<()>,
}

impl Drop for Fetch {
    fn drop(&mut self) {
        self.abort.abort();
    }
}

struct Gallery {
    parent: WeakEntity<Canvas>,
    client: Arc<Client>,
    board: String,
    epoch: u64,
    generation: String,
    items: Vec<Entry>,
    index: usize,
    player: Option<Entity<Face>>,
    image: Option<Arc<Image>>,
    loading: Option<Fetch>,
    failed: bool,
    info: bool,
    zoom: f32,
    pan: XY,
    drag: Option<(Point<Pixels>, XY)>,
}

impl Canvas {
    pub(in crate::canvas) fn preview_control(&self, node: &Value, cx: &Context<Self>) -> Option<AnyElement> {
        self.playback_input(file(node, output(node))?, cx)?;
        let id = key(node).to_owned();
        Some(
            surface::tool("canvas-fullscreen", "fullscreen", "canvas.tools.fullscreen", false, cx.theme())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.focus.focus(window, cx);
                    this.preview_results(&id, cx);
                }))
                .into_any_element(),
        )
    }

    pub(in crate::canvas) fn preview_results(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(node) = self.node(id) else { return };
        let kind = media(node);
        let index = layout::output_index(node);
        let items = outputs(node)
            .iter()
            .enumerate()
            .filter_map(|(index, out)| {
                let asset = out["id"].as_str().filter(|id| !id.is_empty())?;
                let path = file(node, out)?;
                let input = self.playback_input(path, cx)?;
                let title = crate::canvas::edit::display_name(out).unwrap_or(asset);
                let size = (num(&out["width"]), num(&out["height"]));
                let thumbnail = if kind == "image" {
                    self.store.read(cx).image(path)
                } else {
                    out["image"]
                        .as_str()
                        .filter(|image| self.playback_input(image, cx).is_some())
                        .and_then(|image| self.store.read(cx).image(image))
                };
                Some(Entry {
                    index,
                    track: Rc::new(Track { node: id.into(), asset: asset.into(), path: path.into(), audio: kind == "audio" }),
                    label: title.into(),
                    input: (kind != "image").then_some(input),
                    size,
                    duration: layout::output_seconds(out).or_else(|| node["generation"]["duration"].as_f64()).unwrap_or_default(),
                    thumbnail,
                })
            })
            .collect();
        self.open_gallery(items, index, cx);
    }

    pub(in crate::canvas) fn preview_references(
        &mut self,
        id: String,
        refs: Vec<(String, String, &'static str)>,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        let items = refs
            .into_iter()
            .enumerate()
            .filter_map(|(index, (path, label, kind))| {
                let mut input = self.playback_input(&path, cx)?;
                input.local = None;
                Some(Entry {
                    index,
                    track: Rc::new(Track { node: id.clone(), asset: String::new(), path, audio: kind == "audio" }),
                    label,
                    input: (kind != "image").then_some(input),
                    size: (0., 0.),
                    duration: 0.,
                    thumbnail: None,
                })
            })
            .collect();
        self.open_gallery(items, index, cx);
    }

    fn open_gallery(&mut self, items: Vec<Entry>, index: usize, cx: &mut Context<Self>) {
        if self.denied || self.viewer.is_some() || self.studio.active() || self.closing || self.board.is_empty() {
            return;
        }
        let Some(index) = items.iter().position(|item| item.index == index) else {
            return toast::error(cx, t("canvasLibrary.previewFailed"));
        };
        let Some(node) = self.node(&items[index].track.node) else { return };
        let mut gallery = Gallery {
            parent: cx.weak_entity(),
            client: self.client(cx),
            board: self.board.clone(),
            epoch: self.access_epoch,
            generation: key(&node["generation"]).to_owned(),
            items,
            index,
            player: None,
            image: None,
            loading: None,
            failed: false,
            info: false,
            zoom: 1.,
            pan: (0., 0.),
            drag: None,
        };
        self.dismiss_node_info(cx);
        self.results = None;
        self.space = false;
        if self.cut_playing(cx) {
            self.pause_cut(cx);
        }
        self.playback.stop(cx);
        self.playback.gesture = None;
        self.viewer = Some(
            cx.new(|cx| {
                cx.on_release(|this: &mut Gallery, cx| this.stop(cx)).detach();
                gallery.show(index, cx);
                gallery
            })
            .into(),
        );
        cx.notify();
    }

    fn gallery(&self) -> Option<Entity<Gallery>> {
        self.viewer.clone()?.downcast::<Gallery>().ok()
    }

    pub(in crate::canvas) fn blur_gallery(&self, cx: &mut App) {
        if let Some(view) = self.gallery() {
            view.update(cx, |gallery, cx| {
                gallery.drag = None;
                if let Some(player) = &gallery.player {
                    player.update(cx, |face, cx| face.suspend(cx));
                }
            });
        }
    }

    pub(in crate::canvas) fn stop_gallery(&mut self, cx: &mut App) {
        if let Some(view) = self.gallery() {
            view.update(cx, |gallery, cx| gallery.stop(cx));
            self.viewer = None;
        }
    }

    pub(in crate::canvas) fn sync_gallery(&mut self, cx: &mut Context<Self>) -> Option<AnyView> {
        let view = self.gallery()?;
        let gallery = view.read(cx);
        let client = &gallery.client;
        let node = self.node(&gallery.items[gallery.index].track.node);
        if self.closing
            || self.denied
            || self.board != gallery.board
            || self.access_epoch != gallery.epoch
            || !Arc::ptr_eq(client, &self.client(cx))
            || client.workspace_gone()
            || (!self.guest && !client.has_session())
            || self.guest != client.is_canvas_guest()
            || self.studio.active()
            || self.cut.full()
            || node.is_none_or(|node| key(&node["generation"]) != gallery.generation || !gallery.items[gallery.index].current(node))
        {
            self.stop_gallery(cx);
            return None;
        }
        // 队友改选结果时继续浏览，移除的文件不再允许翻到
        let node = node?;
        if gallery.items.iter().any(|item| !item.current(node) || item.label != item.label_for(node)) {
            view.update(cx, |gallery, cx| {
                let current = gallery.items[gallery.index].index;
                gallery.items.retain(|item| item.current(node));
                for item in &mut gallery.items {
                    if item.label != item.label_for(node) {
                        item.label = item.label_for(node).to_owned();
                    }
                }
                gallery.index = gallery.items.iter().position(|item| item.index == current).unwrap_or_default();
                cx.notify();
            });
        }
        Some(view.into())
    }

    pub(in crate::canvas) fn gallery_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let Some(view) = self.gallery() else { return false };
        if event.keystroke.key == "escape" {
            self.stop_gallery(cx);
            cx.notify();
        } else {
            view.update(cx, |gallery, cx| gallery.key(event, cx));
        }
        cx.stop_propagation();
        true
    }
}

impl Gallery {
    fn stop(&mut self, cx: &mut App) {
        self.loading = None;
        self.image = None;
        if let Some(player) = self.player.take() {
            player.update(cx, |face, cx| face.stop(cx));
        }
    }

    fn show(&mut self, index: usize, cx: &mut Context<Self>) {
        self.stop(cx);
        self.index = index;
        self.failed = false;
        self.reset();
        self.load_info(cx);
        let item = &self.items[index];
        if let Some(input) = item.input.clone() {
            self.player = Some(cx.new(|cx| {
                let ui = Card {
                    controller: Controller::Preview(cx.weak_entity()),
                    size: (560., 260.),
                    radius: 16.,
                    selected: true,
                    capture: false,
                    wave: None,
                    duration: item.duration,
                    muted: !item.track.audio,
                    track: item.track.clone(),
                    playing: false,
                    failed: false,
                    progress: 0.,
                };
                let mut face = Face::new(ui, input, cx);
                if !item.track.audio {
                    face.command(Action::Toggle, cx);
                }
                face
            }));
        } else {
            let client = self.client.clone();
            let path = item.track.path.clone();
            let cached = item.thumbnail.clone();
            let request = shotpoet_core::spawn(async move {
                if let Some(image) = cached {
                    return Some(image);
                }
                let (data, content_type) = client.bytes(&path).await.ok()?;
                crate::images::decode(data, content_type.as_deref())
            });
            self.loading = Some(Fetch {
                abort: request.abort_handle(),
                _task: cx.spawn(async move |this, cx| {
                    let image = request.await.ok().flatten();
                    let result = cx
                        .background_executor()
                        .spawn(async move {
                            use image::ImageDecoder as _;
                            use image::metadata::Orientation::*;
                            let image = image?;
                            let mut decoder = image::ImageReader::new(std::io::Cursor::new(&image.bytes))
                                .with_guessed_format()
                                .ok()?
                                .into_decoder()
                                .ok()?;
                            let (w, h) = decoder.dimensions();
                            if w == 0 || h == 0 || decoder.total_bytes() > 512 * 1024 * 1024 {
                                return None;
                            }
                            let size = match decoder.orientation().unwrap_or(NoTransforms) {
                                Rotate90 | Rotate270 | Rotate90FlipH | Rotate270FlipH => (h as f32, w as f32),
                                _ => (w as f32, h as f32),
                            };
                            drop(decoder);
                            Some((image, size))
                        })
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        this.loading = None;
                        if let Some((image, size)) = result {
                            this.image = Some(image);
                            this.items[this.index].size = size;
                        } else {
                            this.failed = true;
                            this.items[this.index].thumbnail = None;
                        }
                        cx.notify();
                    });
                }),
            });
        }
        cx.notify();
    }
}
