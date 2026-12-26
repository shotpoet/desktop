//! 导演台的本机预览、运镜与场景协作

use super::*;
use scene::{aspect, camera_index, vector};
use std::{sync::Arc, time::Instant};

mod controls;
pub(super) mod output;
mod render;
mod scene;

pub(super) fn active(scene: &Value) -> &Value {
    &scene["cameras"][camera_index(scene)]
}

fn title(field: &str) -> String {
    t(&format!("canvas.director.{field}"))
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Translate,
    Rotate,
    Scale,
    Camera,
    Joint,
}

struct Movement {
    start: Point<Pixels>,
    base: Value,
    view: Value,
    mode: Mode,
}

pub(super) struct Studio {
    id: String,
    original: Value,
    scene: Value,
    before: Vec<Value>,
    after: Vec<Value>,
    item: Option<usize>,
    shot: usize,
    free: bool,
    view: Value,
    mode: Mode,
    joint: &'static str,
    drag: Option<Movement>,
    playing: Option<Instant>,
    saving: bool,
    finish: Option<bool>,
    failed: bool,
    timer: Option<Task<()>>,
    outputs: Vec<String>,
    drafts: bool,
    naming: Option<(String, Entity<InputState>)>,
    preview: Option<Arc<RenderImage>>,
    inset: Option<Arc<RenderImage>>,
    last_frame: Value,
    rendering: bool,
}

fn preview(scene: &Value, at: &Value, edge: f32) -> Arc<RenderImage> {
    let ratio = aspect(scene);
    let width = (edge * ratio.min(1.)).round() as u32;
    let height = (edge / ratio.max(1.)).round() as u32;
    let mut pixels = render::picture(scene, at, "color", width, height).take();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2)
    }
    let frame = image::RgbaImage::from_raw(width, height, pixels).expect("RGBA");
    Arc::new(RenderImage::new(vec![image::Frame::new(frame)]))
}

impl Studio {
    fn new(id: String, scene: Value) -> Self {
        Self {
            id,
            original: scene.clone(),
            item: None,
            free: true,
            view: active(&scene)["keys"][0].clone(),
            scene,
            before: vec![],
            after: vec![],
            shot: 0,
            mode: Mode::Translate,
            joint: "head",
            drag: None,
            playing: None,
            saving: false,
            finish: None,
            failed: false,
            timer: None,
            outputs: vec!["color".to_owned()],
            drafts: false,
            naming: None,
            preview: None,
            inset: None,
            last_frame: Value::Null,
            rendering: false,
        }
    }

    fn normalize(&mut self) {
        self.shot = self.shot.min(array(&active(&self.scene)["keys"]).len().saturating_sub(1));
        self.item = self.item.filter(|&i| i < array(&self.scene["items"]).len());
        if array(&active(&self.scene)["keys"]).len() < 2 {
            self.outputs.retain(|k| k != "video");
        }
        self.last_frame = Value::Null;
        self.playing = None;
    }

    fn checkpoint(&mut self, old: Value) {
        if self.scene != old {
            if self.before.len() >= 80 {
                self.before.remove(0);
            }
            self.before.push(old);
            self.after.clear();
            self.normalize();
        }
    }

    fn current(&self) -> &Value {
        &active(&self.scene)["keys"][self.shot]
    }

    fn select_view(&mut self, free: bool) {
        self.free = free;
        self.playing = None;
        self.last_frame = Value::Null;
    }

    fn view_key(&self) -> &Value {
        if self.free { &self.view } else { self.current() }
    }

    fn preview_scene(&self) -> std::borrow::Cow<'_, Value> {
        let mut scene = std::borrow::Cow::Borrowed(&self.scene);
        if self.free && num(&active(&self.scene)["fov"]) != 45. {
            scene.to_mut()["cameras"][camera_index(&self.scene)]["fov"] = json!(45);
        }
        scene
    }

    fn frame(&mut self, window: &mut Window) -> Value {
        if let Some(start) = self.playing {
            let camera = active(&self.scene);
            let progress = start.elapsed().as_secs_f32() / num(&camera["seconds"]).max(1.);
            if progress < 1. {
                window.request_animation_frame();
                return render::camera_at(camera, progress);
            }
            self.shot = array(&camera["keys"]).len().saturating_sub(1);
            self.playing = None;
        }
        self.view_key().clone()
    }

    fn camera(&mut self) -> &mut Value {
        let i = camera_index(&self.scene);
        &mut self.scene["cameras"][i]
    }

    fn step(&mut self, undo: bool) {
        let (from, to) = if undo { (&mut self.before, &mut self.after) } else { (&mut self.after, &mut self.before) };
        if let Some(scene) = from.pop() {
            to.push(std::mem::replace(&mut self.scene, scene));
            self.naming = None;
            self.normalize();
        }
    }
}

impl Canvas {
    pub(super) fn new_director(&mut self, cx: &mut Context<Self>) {
        if !self.read_only && self.realtime() {
            self.place(json!({"kind":"tool","scene":scene::initial(),"inputs":[]}), cx);
        }
    }

    pub(super) fn open_director(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(node) = self.node(&id).filter(|v| v["kind"] == "tool") else { return };
        let scene = node["scene"].clone();
        if !scene["items"].is_array() || array(&active(&scene)["keys"]).is_empty() {
            toast::error(cx, title("saveFailed"));
            return;
        }
        self.flush_inspector(cx);
        self.pause_cut(cx);
        self.panel = None;
        self.drag = None;
        self.director = Some(Studio::new(id, scene));
        cx.notify();
    }

    pub(super) fn director_thumbnail(&self, node: &Value) -> Option<Arc<RenderImage>> {
        let scene = &node["scene"];
        let at = array(&active(scene)["keys"]).first()?;
        let mut cache = self.director_thumbs.borrow_mut();
        if let Some((old, image)) = cache.get(key(node))
            && old == scene
        {
            return Some(image.clone());
        }
        let image = preview(scene, at, 320.);
        if cache.len() >= 128 {
            cache.clear();
        }
        cache.insert(key(node).to_owned(), (scene.clone(), image.clone()));
        Some(image)
    }

    fn plan_save(&mut self, cx: &mut Context<Self>) {
        let Some(d) = &mut self.director else { return };
        d.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(650)).await;
            let _ = this.update(cx, |this, cx| this.save_director(None, cx));
        }));
        cx.notify();
    }

    fn edit_scene(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut Studio)) {
        if self.read_only {
            return;
        }
        let Some(d) = self.director.as_mut().filter(|d| d.finish.is_none()) else { return };
        let old = d.scene.clone();
        edit(d);
        d.checkpoint(old);
        self.plan_save(cx);
    }

    fn save_director(&mut self, finish: Option<bool>, cx: &mut Context<Self>) {
        let editable = !self.read_only;
        let Some(d) = self.director.as_mut() else { return };
        if finish.is_some() {
            d.finish = finish;
        }
        if d.saving || d.drag.is_some() || (d.failed && finish.is_none()) {
            return;
        }
        if editable && d.original != d.scene {
            d.saving = true;
            d.failed = false;
            let patch = json!({"nodes":[{"key":d.id,"scene":d.scene,"expectScene":d.original}]});
            self.change(patch, cx);
        } else if let Some(export) = d.finish {
            let d = self.director.take().unwrap();
            if self.owner() && export {
                self.render_director(d.id, d.scene, d.shot, d.outputs, d.drafts, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn director_saved(&mut self, change: &Value, cx: &mut Context<Self>) {
        if let Some(d) = self.director.as_mut()
            && d.saving
            && change["key"] == d.id
            && change["scene"].is_object()
        {
            d.original = change["scene"].clone();
            d.saving = false;
            self.save_director(None, cx);
        }
    }

    pub(super) fn director_error(&mut self) {
        if let Some(d) = self.director.as_mut()
            && d.saving
        {
            d.saving = false;
            d.finish = None;
            d.failed = true;
        }
    }

    pub(super) fn director_sync(&mut self) {
        let Some(d) = self.director.as_ref() else { return };
        let Some(node) = self.node(&d.id).filter(|n| n["kind"] == "tool") else {
            if !self.read_only && d.scene != d.original {
                let d = self.director.as_mut().unwrap();
                d.failed = true;
                d.saving = false;
                d.finish = None;
            } else {
                self.director = None;
            }
            return;
        };
        let scene = node["scene"].clone();
        if !d.saving && d.original != scene && !array(&active(&scene)["keys"]).is_empty() {
            if self.read_only || d.scene == d.original || d.scene == scene {
                self.director = Some(Studio::new(d.id.clone(), scene));
            } else {
                self.director.as_mut().unwrap().failed = true;
            }
        }
    }

    fn move_object(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(d) = &mut self.director else { return };
        let Some(drag) = &d.drag else { return };
        let dx = f32::from(pos.x - drag.start.x);
        let dy = f32::from(pos.y - drag.start.y);
        let key = &drag.view;
        let mode = drag.mode;
        if mode == Mode::Camera && d.free {
            d.view = scene::orbit(key, -dx * 0.008, dy * 0.008, 1.);
        } else if self.read_only {
            return;
        } else if mode == Mode::Camera {
            let i = camera_index(&drag.base);
            d.scene["cameras"][i]["keys"][d.shot] = scene::orbit(key, -dx * 0.008, dy * 0.008, 1.);
        } else if let Some(n) = d.item {
            let src = &drag.base["items"][n];
            let obj = &mut d.scene["items"][n];
            match mode {
                Mode::Translate => {
                    let [x, y, z] = vector(&src["position"]);
                    let [a, b, c] = vector(&key["position"]);
                    let [tx, _, tz] = vector(&key["target"]);
                    let (s, co) = (a - tx).atan2(c - tz).sin_cos();
                    let k = (a - x).hypot(b - y).hypot(c - z).max(0.1) * 0.0015;
                    obj["position"] =
                        json!([(x + (dx * co + dy * s) * k).clamp(-1000., 1000.), y, (z + (-dx * s + dy * co) * k).clamp(-1000., 1000.)]);
                }
                Mode::Scale => {
                    obj["scale"] = json!(vector(&src["scale"]).map(|v| (v * ((dx - dy) * 0.006).exp()).clamp(0.05, 1000.)));
                }
                Mode::Joint | Mode::Rotate => {
                    let adjust = |v: &Value| {
                        let [x, y, z] = vector(v);
                        json!([(x + dy * 0.6) % 360., (y + dx * 0.6) % 360., z])
                    };
                    if mode == Mode::Joint {
                        obj["pose"][d.joint] = adjust(&src["pose"][d.joint]);
                    } else {
                        obj["rotation"] = adjust(&src["rotation"]);
                    }
                }
                _ => {}
            }
        }
        d.last_frame = Value::Null;
        cx.notify();
    }

    fn director_preview(&mut self, at: &Value, cx: &mut Context<Self>) {
        let d = self.director.as_mut().unwrap();
        if d.rendering || d.last_frame == *at {
            return;
        }
        d.rendering = true;
        d.last_frame = at.clone();
        let scene = d.preview_scene().into_owned();
        let inset = d.free.then(|| (d.scene.clone(), d.current().clone()));
        let at = at.clone();
        let id = d.id.clone();
        let edge = if d.playing.is_some() || d.drag.is_some() { 560. } else { 1024. };
        cx.spawn(async move |this, cx| {
            let (image, inset) = cx
                .background_executor()
                .spawn(async move { (preview(&scene, &at, edge), inset.map(|(scene, key)| preview(&scene, &key, 240.))) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(d) = &mut this.director
                    && d.id == id
                {
                    d.rendering = false;
                    d.preview = Some(image);
                    d.inset = inset;
                    cx.notify();
                }
            });
        })
        .detach();
    }
}
