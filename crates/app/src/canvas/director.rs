//! 导演台的本机预览、运镜与场景协作

use super::*;
use motion::Frame;
use scene::{aspect, camera_index, vector};
use std::{
    sync::{Arc, atomic::AtomicUsize},
    time::Instant,
};

mod capture;
mod characters;
mod controls;
mod fields;
mod merge;
mod motion;
pub(super) mod output;
mod render;
mod scene;
mod stage;
mod viewport;
use render::handles::Hit;
use stage::Stage;
use viewport::Movement;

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

/// 同一项的连续改动按它并为一步撤销
#[derive(Clone, PartialEq)]
enum Token {
    Number(fields::Target),
    Name(String),
}

const MERGE: Duration = Duration::from_millis(800);
const HISTORY: usize = 100;

#[derive(PartialEq)]
enum Issue {
    SaveFailed,
    Conflict,
}

pub(super) struct Studio {
    id: String,
    original: Value,
    scene: Value,
    before: Vec<Value>,
    after: Vec<Value>,
    item: Option<usize>,
    picking: Option<characters::Picker>,
    number: Option<fields::Editor>,
    slider: Option<fields::Slider>,
    last_edit: Option<(Token, Instant)>,
    action: usize,
    capture: Option<capture::Capture>,
    action_bounds: ui::popup::BoundsCell,
    scrubbing: bool,
    shot: usize,
    target: bool,
    viewport: ui::popup::BoundsCell,
    hovered: Option<Hit>,
    free: bool,
    view: Value,
    mode: Mode,
    joint: &'static str,
    drag: Option<Movement>,
    playing: Option<(Instant, Arc<Value>)>,
    saving: bool,
    submitted: Option<Value>,
    forking: bool,
    finish: Option<bool>,
    // 由这次打开发起的渲染，进行期间不改动场景
    job: Option<Arc<AtomicUsize>>,
    issue: Option<Issue>,
    failures: u8,
    retry: Option<Task<()>>,
    timer: Option<Task<()>>,
    outputs: Vec<String>,
    drafts: bool,
    naming: Option<(String, Entity<InputState>)>,
    preview: Option<Arc<RenderImage>>,
    inset: Option<Arc<RenderImage>>,
    // 末项表示画面已经按平滑质量绘制
    last_frame: Option<(Value, Frame, Stage, bool)>,
    rendering: Option<Task<()>>,
}

fn preview(world: &render::World, scene: &Value, at: &Value, ratio: f32, edge: f32, guides: bool, smooth: bool) -> Arc<RenderImage> {
    let width = (edge * ratio.min(1.)).round().max(1.) as u32;
    let height = (edge / ratio.max(1.)).round().max(1.) as u32;
    let kind = if guides { "free" } else { "color" };
    let mut image = if smooth { world.picture(scene, at, kind, width, height) } else { world.draw(scene, at, kind, width, height) };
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
            picking: None,
            number: None,
            slider: None,
            last_edit: None,
            action: 0,
            capture: None,
            action_bounds: Default::default(),
            scrubbing: false,
            free: true,
            view: json!({"position":[6.4,3.4,7.6],"target":[0,0.9,1.4]}),
            scene,
            before: vec![],
            after: vec![],
            shot: 0,
            target: false,
            viewport: Default::default(),
            hovered: None,
            mode: Mode::Translate,
            joint: "head",
            drag: None,
            playing: None,
            saving: false,
            submitted: None,
            forking: false,
            finish: None,
            job: None,
            issue: None,
            failures: 0,
            retry: None,
            timer: None,
            outputs: vec!["color".to_owned()],
            drafts: true,
            naming: None,
            preview: None,
            inset: None,
            last_frame: None,
            rendering: None,
        }
    }

    /// 保存、另存或渲染期间不接受改动
    fn locked(&self) -> bool {
        self.forking || self.finish.is_some() || self.job.is_some()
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
            self.last_edit = None;
            if self.before.len() >= HISTORY {
                self.before.remove(0);
            }
            self.before.push(old);
            self.after.clear();
            self.normalize();
        }
    }

    /// 与上一次同属一项且间隔不超过 `MERGE` 的改动并入同一步
    fn edit_as(&mut self, token: Token, edit: impl FnOnce(&mut Self)) {
        let join = self.last_edit.as_ref().is_some_and(|(last, at)| *last == token && at.elapsed() < MERGE);
        let old = self.scene.clone();
        edit(self);
        if self.scene == old {
            return;
        }
        if join {
            self.normalize()
        } else {
            self.checkpoint(old)
        }
        self.last_edit = Some((token, Instant::now()));
    }

    fn current(&self) -> &Value {
        &active(&self.scene)["keys"][self.shot]
    }

    fn select_view(&mut self, free: bool) {
        self.target = false;
        self.hovered = None;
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

    fn saved(&mut self, scene: Value) {
        self.original = scene;
        self.saving = false;
        self.submitted = None;
        self.issue = None;
        self.failures = 0;
        self.retry = None;
    }
}

impl Canvas {
    pub(super) fn unsaved_director(&self) -> bool {
        !self.read_only && self.director.as_ref().is_some_and(|d| d.saving || d.submitted.is_some() || !merge::same(&d.original, &d.scene))
    }

    pub(super) fn collect_guest_scene_names(&self, notes: &mut guest::Notes, cx: &App) {
        let Some(d) = &self.director else { return };
        if let Some((id, input)) = &d.naming
            && input.read(cx).is_composing()
        {
            let object = array(&d.scene["items"]).iter().any(|item| item["id"] == id.as_str());
            notes.add(if object { "canvas.director.objects" } else { "canvas.director.cameras" }, &input.read(cx).value());
        }
        let latest = self.node(&d.id).map(|node| &node["scene"]).unwrap_or(&Value::Null);
        for (group, label) in [("items", "canvas.director.objects"), ("cameras", "canvas.director.cameras")] {
            for entry in array(&d.scene[group]) {
                let Some(name) = entry["name"].as_str() else { continue };
                let matches = |scene: &Value| merge::by_id(&scene[group], &entry["id"])["name"] == name;
                // 保存期间改回原名时，保留这次尚未确认的修改
                if (!matches(&d.original) && !matches(latest)) || d.submitted.as_ref().is_some_and(|sent| !matches(sent)) {
                    notes.add(label, name);
                }
            }
        }
    }

    pub(super) fn flush_director(&mut self, cx: &mut Context<Self>) {
        if let Some(d) = &mut self.director
            && d.finish.is_none()
            && d.issue.is_none()
        {
            d.timer = None;
            self.save_director(None, cx);
        }
    }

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
        let mut studio = Studio::new(id, scene);
        studio.job = self.director_job.as_ref().filter(|job| job.node == studio.id).map(output::Job::ticket);
        self.director = Some(studio);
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
        let image = preview(&render::World::new(scene, Frame::Start), scene, at, aspect(scene), 320., false, false);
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
        let Some(d) = self.director.as_mut().filter(|d| !d.locked()) else { return };
        let old = d.scene.clone();
        edit(d);
        d.checkpoint(old);
        self.scene_edited(cx);
    }

    fn scene_edited(&mut self, cx: &mut Context<Self>) {
        if self.director.as_ref().is_some_and(|d| d.issue.is_some()) {
            self.director_sync(cx);
        }
        self.plan_save(cx);
    }

    fn save_director(&mut self, finish: Option<bool>, cx: &mut Context<Self>) {
        let editable = !self.read_only;
        let Some(d) = self.director.as_mut() else { return };
        if d.forking || d.retry.is_some() || d.issue == Some(Issue::Conflict) {
            return;
        }
        if finish.is_some() {
            d.finish = finish;
        }
        if d.saving || d.drag.is_some() || d.slider.is_some() || (d.issue.is_some() && finish.is_none()) {
            return;
        }
        if editable && !merge::same(&d.original, &d.scene) {
            // 网络恢复或冲突解除时，先等待用户处理离开确认
            if self.close_guard.confirming(cx) {
                return self.plan_save(cx);
            }
            d.saving = true;
            d.issue = None;
            if self.guest {
                d.submitted = Some(d.scene.clone());
            }
            let patch = json!({"nodes":[{"key":d.id,"scene":d.scene,"expectScene":d.original}]});
            self.change(patch, cx);
        } else if let Some(export) = d.finish {
            d.finish = None;
            if self.owner() && export {
                self.render_director(cx);
            } else {
                self.director = None;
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
            d.saved(change["scene"].clone());
            self.save_director(None, cx);
        }
    }

    /// 正在编辑的场景由这次写入保存或另存
    pub(super) fn saves_director(&self, command: &super::sync::Command) -> bool {
        self.director.as_ref().is_some_and(|d| command.saves_scene((!d.forking).then_some(d.id.as_str())))
    }

    pub(super) fn director_error(&mut self, error: &Error, sent: &[Value], cx: &mut Context<Self>) {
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
        d.issue = Some(Issue::SaveFailed);
        d.timer = None;
        // 只有实际发出的请求可能丢失回执，排队中被取消的保存不参与合并
        d.submitted = if matches!(error, Error::Network(_) | Error::Decode(_) | Error::Status { status: 408 | 500..=599, .. }) {
            sent.iter()
                .find(|item| key(item) == d.id && item["scene"].is_object() && item["expectScene"].is_object())
                .map(|item| item["scene"].clone())
        } else {
            None
        };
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
        if self.read_only || d.forking || d.saving || self.busy || d.issue.is_none() {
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
        if d.saving || d.forking || d.drag.is_some() || d.slider.is_some() {
            return;
        }
        let Some(node) = self.node(&d.id).filter(|n| n["kind"] == "tool") else {
            if !self.read_only && !merge::same(&d.scene, &d.original) {
                let d = self.director.as_mut().unwrap();
                d.issue = Some(Issue::Conflict);
                d.saving = false;
                d.submitted = None;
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
        let resume = (d.failures > 0 || d.issue == Some(Issue::Conflict)) && d.retry.is_none() && !self.failed && !self.loading;
        if !update && !resume {
            return;
        }
        let next = update.then(|| scene.clone());
        let d = self.director.as_mut().unwrap();
        if let Some(scene) = next {
            d.sync(scene, self.read_only);
            if d.issue.is_some() {
                d.failures = 0;
                d.retry = None;
                return;
            }
        } else {
            d.submitted = None;
        }
        if self.read_only || merge::same(&d.scene, &d.original) {
            d.issue = None;
            d.failures = 0;
            d.retry = None;
        } else if resume {
            d.issue = None;
            self.save_director(None, cx);
        } else {
            self.plan_save(cx);
        }
    }

    fn director_preview(&mut self, at: &Value, frame: Frame, stage: Stage, cx: &mut Context<Self>) {
        let d = self.director.as_mut().unwrap();
        if d.rendering.is_some() {
            return;
        }
        // 视角变化时先画一版，停下后再补平滑的一版
        let still = d.playing.is_none() && d.drag.is_none() && d.slider.is_none();
        let drawn = d.last_frame.as_ref().filter(|(key, old, size, _)| key == at && *old == frame && *size == stage).map(|last| last.3);
        if drawn == Some(true) || (drawn.is_some() && !still) {
            return;
        }
        let smooth = drawn.is_some();
        d.last_frame = Some((at.clone(), frame, stage, smooth));
        let scene = d.playing.as_ref().map_or_else(|| Arc::new(d.scene.clone()), |(_, scene)| Arc::clone(scene));
        let inset = d.free.then(|| match frame {
            Frame::At(progress) => motion::camera_at(active(&scene), progress),
            _ => d.current().clone(),
        });
        let at = stage.lens(d, at);
        let edge = if still { 1024. } else { 560. };
        d.rendering = Some(cx.spawn(async move |this, cx| {
            let (image, inset) = cx
                .background_executor()
                .spawn(async move {
                    let world = render::World::new(&scene, frame);
                    let image = preview(&world, &scene, &at, stage.width / stage.height, edge, inset.is_some(), smooth);
                    (image, inset.map(|key| preview(&world, &scene, &key, aspect(&scene), 280., false, smooth)))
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
