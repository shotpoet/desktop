//! 导演台的本机预览、运镜与场景协作

use super::*;
use motion::Frame;
use scene::{aspect, camera_index, vector};
use std::{sync::Arc, time::Instant};

mod controls;
mod merge;
mod motion;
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
    action: usize,
    action_bounds: ui::popup::BoundsCell,
    scrubbing: bool,
    shot: usize,
    free: bool,
    view: Value,
    mode: Mode,
    joint: &'static str,
    drag: Option<Movement>,
    playing: Option<(Instant, Arc<Value>)>,
    saving: bool,
    forking: bool,
    finish: Option<bool>,
    failed: bool,
    failures: u8,
    retry: Option<Task<()>>,
    timer: Option<Task<()>>,
    outputs: Vec<String>,
    drafts: bool,
    naming: Option<(String, Entity<InputState>)>,
    preview: Option<Arc<RenderImage>>,
    inset: Option<Arc<RenderImage>>,
    last_frame: Option<(Value, Frame)>,
    rendering: Option<Task<()>>,
}

fn preview(world: &mut render::World, scene: &Value, at: &Value, edge: f32, guides: bool) -> Arc<RenderImage> {
    let ratio = aspect(scene);
    let width = (edge * ratio.min(1.)).round() as u32;
    let height = (edge / ratio.max(1.)).round() as u32;
    let mut image = world.draw(scene, at, "color", width, height);
    if guides {
        render::trails(&mut image, scene, at);
    }
    let mut pixels = image.take();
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
            action: 0,
            action_bounds: Default::default(),
            scrubbing: false,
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
            forking: false,
            finish: None,
            failed: false,
            failures: 0,
            retry: None,
            timer: None,
            outputs: vec!["color".to_owned()],
            drafts: false,
            naming: None,
            preview: None,
            inset: None,
            last_frame: None,
            rendering: None,
        }
    }

    fn normalize(&mut self) {
        self.shot = self.shot.min(array(&active(&self.scene)["keys"]).len().saturating_sub(1));
        self.item = self.item.filter(|&i| i < array(&self.scene["items"]).len());
        self.select_step(self.action);
        if !motion::playable(&self.scene) {
            self.outputs.retain(|k| !output::is_video(k));
        }
        self.last_frame = None;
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
        self.last_frame = None;
    }

    fn view_key(&self) -> &Value {
        if self.free { &self.view } else { self.current() }
    }

    fn frame(&mut self, window: &mut Window) -> (Value, Frame) {
        if let Some((start, _)) = &self.playing {
            let camera = active(&self.scene);
            let progress = start.elapsed().as_secs_f32() / num(&camera["seconds"]).max(1.);
            if progress < 1. {
                window.request_animation_frame();
                let key = if self.free { self.view.clone() } else { motion::camera_at(camera, progress) };
                return (key, Frame::At(progress));
            }
            self.playing = None;
        }
        (self.view_key().clone(), self.still())
    }

    fn camera(&mut self) -> &mut Value {
        let i = camera_index(&self.scene);
        &mut self.scene["cameras"][i]
    }

    fn step(&mut self, undo: bool) {
        let from = if undo { &mut self.before } else { &mut self.after };
        if let Some(scene) = from.pop() {
            let old = self.replace_scene(scene);
            let to = if undo { &mut self.after } else { &mut self.before };
            to.push(old);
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
        let image = preview(&mut render::World::new(scene, Frame::Start), scene, at, 320., false);
        if cache.len() >= 128 {
            cache.clear();
        }
        cache.insert(key(node).to_owned(), (scene.clone(), image.clone()));
        Some(image)
    }

    fn plan_save(&mut self, cx: &mut Context<Self>) {
        let Some(d) = &mut self.director else { return };
        if d.retry.is_some() || d.forking {
            cx.notify();
            return;
        }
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
        let Some(d) = self.director.as_mut().filter(|d| d.finish.is_none() && !d.forking) else { return };
        let old = d.scene.clone();
        edit(d);
        d.checkpoint(old);
        if d.failed {
            self.director_sync(cx);
        }
        self.plan_save(cx);
    }

    fn save_director(&mut self, finish: Option<bool>, cx: &mut Context<Self>) {
        let editable = !self.read_only;
        if self.director.as_ref().is_some_and(|d| d.failed && self.node(&d.id).is_none_or(|n| !merge::same(&d.original, &n["scene"]))) {
            return;
        }
        let Some(d) = self.director.as_mut() else { return };
        if d.forking || d.retry.is_some() {
            return;
        }
        if finish.is_some() {
            d.finish = finish;
        }
        if d.saving || d.drag.is_some() || (d.failed && finish.is_none()) {
            return;
        }
        if editable && !merge::same(&d.original, &d.scene) {
            d.saving = true;
            d.failed = false;
            let patch = json!({"nodes":[{"key":d.id,"scene":d.scene,"expectScene":d.original}]});
            self.change(patch, cx);
        } else if let Some(export) = d.finish {
            let d = self.director.take().unwrap();
            if self.owner() && export {
                self.render_director(d, cx);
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
            d.failures = 0;
            self.save_director(None, cx);
        }
    }

    pub(super) fn director_error(&mut self, error: &Error, cx: &mut Context<Self>) {
        let Some(d) = &mut self.director else { return };
        if d.forking {
            d.forking = false;
            return;
        }
        if !d.saving {
            return;
        }
        d.saving = false;
        d.finish = None;
        d.failed = true;
        d.timer = None;
        let Some(delay) = super::sync::save_retry_delay(error, d.failures) else {
            d.failures = 0;
            return;
        };
        d.failures = d.failures.saturating_add(1);
        d.retry = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |this, cx| {
                if let Some(d) = &mut this.director {
                    d.retry = None;
                    this.load(true, cx);
                }
            });
        }));
    }

    fn fork_director(&mut self, cx: &mut Context<Self>) {
        let Some(d) = &mut self.director else { return };
        if self.read_only || d.forking || d.saving || self.busy || !d.failed {
            return;
        }
        d.forking = true;
        d.retry = None;
        d.failures = 0;
        let body = json!({"kind":"tool","scene":d.scene,"inputs":[]});
        self.place(body, cx);
    }

    pub(super) fn director_sync(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.director.as_ref() else { return };
        if d.saving || d.forking || d.drag.is_some() {
            return;
        }
        let Some(node) = self.node(&d.id).filter(|n| n["kind"] == "tool") else {
            if !self.read_only && !merge::same(&d.scene, &d.original) {
                let d = self.director.as_mut().unwrap();
                d.failed = true;
                d.saving = false;
                d.failures = 0;
                d.retry = None;
                d.finish = None;
            } else {
                self.director = None;
            }
            return;
        };
        let scene = &node["scene"];
        if array(&active(scene)["keys"]).is_empty() {
            return;
        }
        let update = !merge::same(&d.original, scene);
        let resume = d.failures > 0 && d.retry.is_none() && !self.failed && !self.loading;
        if !update && !resume {
            return;
        }
        let next = update.then(|| scene.clone());
        let d = self.director.as_mut().unwrap();
        if let Some(scene) = next {
            d.sync(scene, self.read_only);
            if d.failed {
                d.failures = 0;
                d.retry = None;
                return;
            }
        }
        if self.read_only || merge::same(&d.scene, &d.original) {
            d.failed = false;
            d.failures = 0;
            d.retry = None;
        } else if resume {
            d.failed = false;
            self.save_director(None, cx);
        } else {
            self.plan_save(cx);
        }
    }

    fn move_object(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(d) = &mut self.director else { return };
        if d.forking {
            return;
        }
        if d.scrubbing {
            d.scrub(pos);
            cx.notify();
            return;
        }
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
            let step = if mode == Mode::Scale { 0 } else { d.action };
            let src = motion::step(&drag.base["items"][n], step);
            let obj = motion::step_mut(&mut d.scene["items"][n], step);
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
        d.last_frame = None;
        cx.notify();
    }

    fn director_preview(&mut self, at: &Value, frame: Frame, cx: &mut Context<Self>) {
        let d = self.director.as_mut().unwrap();
        if d.rendering.is_some() || d.last_frame.as_ref().is_some_and(|(key, old)| key == at && *old == frame) {
            return;
        }
        d.last_frame = Some((at.clone(), frame));
        let scene = d.playing.as_ref().map_or_else(|| Arc::new(d.scene.clone()), |(_, scene)| Arc::clone(scene));
        let inset = d.free.then(|| match frame {
            Frame::At(progress) => motion::camera_at(active(&scene), progress),
            _ => d.current().clone(),
        });
        let mut at = at.clone();
        if d.free {
            at["fov"] = json!(45);
        }
        let edge = if d.playing.is_some() || d.drag.is_some() { 560. } else { 1024. };
        d.rendering = Some(cx.spawn(async move |this, cx| {
            let (image, inset) = cx
                .background_executor()
                .spawn(async move {
                    let mut world = render::World::new(&scene, frame);
                    let image = preview(&mut world, &scene, &at, edge, inset.is_some());
                    (image, inset.map(|key| preview(&mut world, &scene, &key, 240., false)))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(d) = &mut this.director {
                    d.rendering = None;
                    d.preview = Some(image);
                    d.inset = inset;
                    cx.notify();
                }
            });
        }));
    }
}
