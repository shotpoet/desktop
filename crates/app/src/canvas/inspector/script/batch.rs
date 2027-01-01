//! 批量生成：按脚本一次建立设定图、分镜图或视频的草稿，放进同一个画框

use super::progress::{Picture, clip_part, elements};
use super::prompts::shot_number;
use super::view::{press, square, tick};
use super::*;
use crate::canvas::{
    layout::{Rect, free_spot, output_index},
    manage::frames::grid_places,
    photo::bar::{self, choice},
};
use crate::ui::wash::Wash as _;
use crate::ui::{
    dialog::{self, modal},
    model_icon::model_icon,
    popup::BoundsCell,
    switch::switch,
};
use shotpoet_core::api::models::Kind as Media;

const WIDTH: f32 = 1024.;
const HEIGHT: f32 = 704.;
/// 画框里相邻两张卡片的间距
const LIMIT: usize = 100;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::canvas) enum Kind {
    Assets,
    Stills,
    Clips,
}

impl Kind {
    fn id(self) -> &'static str {
        match self {
            Self::Assets => "assets",
            Self::Stills => "stills",
            Self::Clips => "clips",
        }
    }

    fn media(self) -> &'static str {
        if self == Self::Clips { "video" } else { "image" }
    }

    fn label(self, field: &str) -> String {
        t(&format!("desktop.canvas.board.batch.{}.{field}", self.id()))
    }
}

pub(in crate::canvas) struct Batch {
    node: String,
    kind: Kind,
    chosen: HashSet<String>,
    folded: HashSet<&'static str>,
    draft: Value,
    /// 只用于本次生成的时长
    seconds: HashMap<String, i64>,
}

/// 草稿建立后要补写的名称、对应关系，以及随后要发起的生成
#[derive(Clone)]
pub(in crate::canvas) struct Created {
    script: String,
    frame: String,
    made: Vec<(String, String)>,
    names: Vec<(String, String)>,
    run: bool,
}

struct Piece {
    part: String,
    name: String,
    category: &'static str,
    draft: Value,
    inputs: Value,
}

impl Canvas {
    pub(super) fn story_doc(&self, script: &str) -> Option<&Value> {
        let node = self.node(script)?;
        let edit = self.inspector.active.iter().chain(&self.inspector.held).find(|edit| edit.matches(node));
        let doc = edit.map_or(&node["script"], |edit| &edit.value["script"]);
        doc.is_object().then_some(doc)
    }

    /// `only` 为空时默认勾选还没有画面的条目
    pub(in crate::canvas) fn open_batch(
        &mut self,
        script: &str,
        kind: Kind,
        only: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.owner() || self.read_only {
            return;
        }
        if let Some(sheet) = &mut self.inspector.sheet {
            if sheet.closing || sheet.composing(cx) {
                return;
            }
            sheet.cell = None;
            sheet.card = None;
            sheet.writer = None;
        }
        self.flush_inspector(cx);
        let Some(doc) = self.story_doc(script).cloned() else { return };
        let blank = |picture: Picture| matches!(picture, Picture::Missing | Picture::Failed(_));
        let chosen: HashSet<String> = match (only, kind) {
            (Some(part), _) => std::iter::once(part.to_owned()).collect(),
            (None, Kind::Assets) => elements(&doc)
                .filter(|element| blank(self.element_picture(script, element)))
                .map(|element| id(element).to_owned())
                .collect(),
            (None, _) => array(&doc[SHOTS])
                .iter()
                .filter(|shot| blank(self.shot_picture(script, id(shot), kind == Kind::Clips)))
                .map(|shot| id(shot).to_owned())
                .collect(),
        };
        let folded = [PEOPLE, SCENES].into_iter().filter(|group| {
            kind == Kind::Assets && !chosen.is_empty() && !array(&doc[*group]).iter().any(|element| chosen.contains(id(element)))
        });
        let folded = folded.collect();
        let draft = self.default_draft(kind.media(), cx);
        self.inspector.batch = Some(Batch { node: script.to_owned(), kind, chosen, folded, draft, seconds: HashMap::new() });
        self.inspector.menu = None;
        self.panel = None;
        self.store.update(cx, |store, cx| store.load_models(cx));
        if let Some(node) = self.node(script).cloned() {
            self.load_pictures(&node, cx);
        }
        self.focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn close_batch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.inspector.batch = None;
        self.inspector.menu = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// 参考图按提示词里出现的先后排列，其次是其余出场的角色与场景，数量不超过模型上限
    fn references(&self, script: &str, doc: &Value, shot: &Value, text: &str, limit: usize) -> Vec<(String, Value)> {
        let mentioned = pieces(doc, text).into_iter().flatten();
        let mut links: Vec<(String, Value)> = vec![];
        for element in mentioned.chain(progress::cast(doc, shot)) {
            let part = id(&element).to_owned();
            if links.len() >= limit || links.iter().any(|(other, _)| *other == part) {
                continue;
            }
            let picture = self.element_picture(script, &element);
            if matches!(picture, Picture::Failed(_)) {
                continue;
            }
            if let Some(node) = picture.node().and_then(|made| self.node(made)) {
                links.push((part, json!({"node":key(node),"role":"ref","index":output_index(node)})));
            }
        }
        links
    }

    fn batch_pieces(&self, batch: &Batch, doc: &Value, cx: &App) -> Vec<Piece> {
        let style = string(&doc["style"]).trim();
        let models = &self.store.read(cx).acct.models;
        let build = |mut prompt: Vec<Value>, tail: &[&str], mut draft: Value, links: Vec<Value>| {
            for line in tail.iter().map(|line| line.trim()).filter(|line| !line.is_empty()) {
                prompt.push(json!(if prompt.is_empty() { line.to_owned() } else { format!("\n{line}") }));
            }
            draft["prompt"] = Value::Array(prompt);
            let mut node = json!({"kind":"draft","draft":draft,"inputs":links});
            self.normalize_draft(&mut node, cx);
            (node["draft"].take(), node["inputs"].take())
        };
        if batch.kind == Kind::Assets {
            return elements(doc)
                .filter(|element| batch.chosen.contains(id(element)))
                .map(|element| {
                    let text = string(&element["prompt"]).trim();
                    let text = if text.is_empty() { string(&element["name"]).trim() } else { text };
                    let mut draft = batch.draft.clone();
                    draft["outputs"] = json!(1);
                    let (draft, inputs) = build(vec![], &[text, style], draft, vec![]);
                    let person = array(&doc[PEOPLE]).iter().any(|other| id(other) == id(element));
                    Piece {
                        part: id(element).to_owned(),
                        name: title_of(element),
                        category: if person { "character" } else { "scene" },
                        draft,
                        inputs,
                    }
                })
                .collect();
        }
        let clips = batch.kind == Kind::Clips;
        let shots = array(&doc[SHOTS]).iter().enumerate().filter(|(_, shot)| batch.chosen.contains(id(shot)));
        shots
            .map(|(index, shot)| {
                let mut draft = batch.draft.clone();
                draft["outputs"] = json!(1);
                let still = clips.then(|| self.shot_picture(&batch.node, id(shot), false));
                let still = still.as_ref().filter(|picture| !matches!(picture, Picture::Failed(_)));
                let first = still.and_then(Picture::node).and_then(|made| self.node(made));
                let motion = compose::motion_or(shot);
                let lines = string(&shot["dialogue"]);
                if clips {
                    draft["duration"] = json!(batch.seconds.get(id(shot)).copied().unwrap_or_else(|| shots::seconds(shot)));
                }
                let (draft, inputs) = if let Some(first) = first {
                    let link = json!({"node":key(first),"role":"start","index":output_index(first)});
                    build(vec![], &[&motion, lines], draft, vec![link])
                } else {
                    let text = compose::still_or(shot);
                    if clips {
                        draft["subjects"] = json!(true);
                    }
                    let probe = json!([{"role":"ref"}]);
                    let limit = params::model(&draft, models)
                        .map_or(0, |model| model.capabilities_of(Some(params::mode(&draft, &probe))).max_references.max(0) as usize);
                    let links = self.references(&batch.node, doc, shot, &text, limit);
                    if clips && links.is_empty() {
                        draft["subjects"] = json!(false);
                    }
                    let prompt = pieces(doc, &text).into_iter().map(|piece| match piece {
                        Ok(element) => match links.iter().position(|(part, _)| part == id(&element)) {
                            Some(at) => json!({"ref":at + 1,"name":title_of(&element)}),
                            None => json!(title_of(&element)),
                        },
                        Err(text) => json!(text),
                    });
                    let prompt = prompt.collect();
                    let links = links.into_iter().map(|(_, link)| link).collect();
                    if clips { build(prompt, &[&motion, lines, style], draft, links) } else { build(prompt, &[style], draft, links) }
                };
                let name = shot_number(index);
                Piece {
                    part: if clips { clip_part(id(shot)) } else { id(shot).to_owned() },
                    name: if clips { t_with("desktop.canvas.board.batch.clipName", &[("shot", name)]) } else { name },
                    category: if clips { "clip" } else { "" },
                    draft,
                    inputs,
                }
            })
            .collect()
    }

    fn batch_issue(&self, batch: &Batch, pieces: &[Piece], cx: &App) -> Option<String> {
        if pieces.is_empty() {
            return Some(t("desktop.canvas.board.batch.nothing"));
        }
        if pieces.len() > LIMIT {
            return Some(t_with("canvas.script.tooMany", &[("max", LIMIT.to_string())]));
        }
        if string(&batch.draft["model"]).is_empty() {
            return Some(t_with("canvasExpand.missing", &[("kind", t(&format!("common.{}", batch.kind.media())))]));
        }
        if self.busy || self.loading || self.failed || self.in_run(&batch.node) {
            return Some(t("canvasGeneration.saving"));
        }
        let values: Vec<_> = pieces.iter().map(|piece| json!({"draft":piece.draft,"inputs":piece.inputs})).collect();
        if batch.kind == Kind::Clips { None } else { self.credit_issue(&values, cx) }
    }

    fn submit_batch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(batch) = &self.inspector.batch else { return };
        let Some(doc) = self.story_doc(&batch.node) else { return };
        let pieces = self.batch_pieces(batch, doc, cx);
        if let Some(issue) = self.batch_issue(batch, &pieces, cx) {
            return toast::error(cx, issue);
        }
        let (kind, script) = (batch.kind, batch.node.clone());
        let title = string(&doc["title"]).trim();
        let heading = kind.label("frame");
        let heading = if title.is_empty() { heading } else { format!("{title} · {heading}") };
        let draft = batch.draft.clone();
        let Some(source) = self.boxes.get(&script).copied() else { return };
        let mut names: HashSet<String> = self.nodes.iter().filter_map(|node| node["name"].as_str()).map(str::to_lowercase).collect();
        let mut order = self.nodes.iter().chain(self.pending_nodes()).filter_map(|n| n["order"].as_i64()).max().unwrap_or_default();
        let frame = new_key();
        let mut created = Created { script, frame: frame.clone(), made: vec![], names: vec![], run: kind != Kind::Clips };
        let mut nodes: Vec<Value> = vec![];
        for piece in pieces {
            order = order.saturating_add(1);
            let node = new_key();
            let mut name: String = piece.name.chars().take(40).collect();
            let mut count = 2;
            while !names.insert(name.to_lowercase()) {
                let tail = format!(" {count}");
                name = piece.name.chars().take(40 - tail.len()).collect::<String>() + &tail;
                count += 1;
            }
            created.made.push((piece.part, node.clone()));
            created.names.push((node.clone(), name));
            nodes.push(json!({"key":node,"kind":"draft","draft":piece.draft,"inputs":piece.inputs,"order":order,
                "category":piece.category,"frame":frame}));
        }
        let sizes: Vec<_> = nodes.iter().map(|node| Rect::from_node(node)).collect();
        let columns = nodes.len().min(if kind == Kind::Assets { 4 } else { 3 });
        // 分镜放进分镜组，其余为普通画框
        let stills = kind == Kind::Stills && !self.auto;
        let (places, (w, h)) = if stills {
            self.start_grid(&frame, string(&draft["ratio"]), columns, nodes.len());
            let Some(grid) = self.grid(&frame) else { return };
            let area = grid.area((0., 0.), nodes.len());
            let places = (0..nodes.len()).map(|index| grid.slot((0., 0.), index)).map(|slot| (slot.x, slot.y)).collect();
            (places, (area.w, area.h))
        } else {
            grid_places(&sizes, columns)
        };
        // 画框上方留出标题的位置
        const TITLE: f32 = 80.;
        let start = Rect { x: source.x + source.w + 160., y: source.y - TITLE, w, h: h + TITLE };
        let taken = self
            .occupied_nodes()
            .into_iter()
            .chain(self.frame_boxes.values().copied())
            .chain(self.pending_frames().map(crate::canvas::manage::frames::bounds));
        let spot = free_spot(start, taken);
        let spot = Rect { y: spot.y + TITLE, ..spot };
        if !self.auto {
            for (node, (x, y)) in nodes.iter_mut().zip(&places) {
                node["x"] = json!((spot.x + x).round());
                node["y"] = json!((spot.y + y).round());
            }
        }
        let color = match kind {
            Kind::Assets | Kind::Stills => 0,
            Kind::Clips => 4,
        };
        let frame = json!({"key":frame,"title":heading.chars().take(60).collect::<String>(),"color":color,"collapsed":false,
            "locked":false,"x":spot.x,"y":spot.y,"w":w.round(),"h":h.round()});
        self.store.update(cx, |store, _| store.remember_choice(&draft));
        self.flush_inspector(cx);
        self.inspector.sheet = None;
        self.close_batch(window, cx);
        self.send_story(nodes, vec![frame], created, cx);
    }

    /// 草稿已经在画布上：记下对应关系，补写名称，再按需要发起生成
    pub(in crate::canvas) fn story_created(&mut self, created: &Created, cx: &mut Context<Self>) {
        self.inspector.progress.record(&created.script, &created.made);
        self.name_nodes(&created.names, cx);
        self.pick_frame(&created.frame, cx);
        self.show_frame(&created.frame, cx);
        if created.run {
            self.plan_nodes(created.names.iter().map(|(node, _)| node.clone()).collect(), cx);
        }
    }

    fn batch_option(&mut self, field: &'static str, value: Value, cx: &mut Context<Self>) {
        let Some(batch) = &mut self.inspector.batch else { return };
        batch.draft[field] = value;
        let inputs = match batch.kind {
            Kind::Assets => json!([]),
            Kind::Stills => json!([{"role":"ref"}]),
            Kind::Clips => json!([{"role":"start"}]),
        };
        params::normalize(&mut batch.draft, &inputs, &self.store.read(cx).acct.models);
        cx.notify();
    }

    fn batch_menu(&mut self, field: &'static str, at: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(batch) = &self.inspector.batch else { return };
        let store = self.store.read(cx);
        let wanted = if batch.kind == Kind::Clips { Media::Video } else { Media::Image };
        let current = batch.draft[field].clone();
        let entries: Vec<_> = if field == "model" {
            let models = store.acct.models.iter().filter(|model| model.kind == wanted);
            models
                .map(|model| {
                    let (value, shown, images) = (model.id.clone(), model.clone(), store.images.clone());
                    let on = current == json!(value);
                    let target = cx.weak_entity();
                    let item = menu::Item::new(model.name.clone(), move |_, cx| {
                        let _ = target.update(cx, |this, cx| this.batch_option("model", json!(value), cx));
                    });
                    menu::Entry::Item(item.leading(move |p| model_icon(&shown, &images, p)).checked(on))
                })
                .collect()
        } else {
            self.batch_choices(batch, field, cx)
                .into_iter()
                .map(|(label, value)| {
                    let on = value == current;
                    choice(label, on, cx, move |this: &mut Self, _, cx| this.batch_option(field, value.clone(), cx))
                })
                .collect()
        };
        let width = if field == "model" { 260. } else { 160. };
        self.open_entries(entries, width, at, Some(Place::new(Side::Above, Align::Start, 4.).menu()), window, cx);
    }

    fn batch_choices(&self, batch: &Batch, field: &str, cx: &App) -> Vec<(String, Value)> {
        let models = &self.store.read(cx).acct.models;
        let Some(model) = params::model(&batch.draft, models) else { return vec![] };
        let inputs = match batch.kind {
            Kind::Assets => json!([]),
            Kind::Stills => json!([{"role":"ref"}]),
            Kind::Clips => json!([{"role":"start"}]),
        };
        let caps = model.capabilities_of(Some(params::mode(&batch.draft, &inputs)));
        let resolution = string(&batch.draft["resolution"]);
        let plain = |values: &[String]| values.iter().map(|value| (value.clone(), json!(value))).collect::<Vec<_>>();
        match field {
            "resolution" => caps.resolutions.iter().map(|value| (value.to_uppercase(), json!(value))).collect(),
            "ratio" => plain(caps.ratios_by_resolution.get(resolution).unwrap_or(&caps.ratios))
                .into_iter()
                .map(|(label, value)| (if label == "auto" { t("common.ratioAuto") } else { label }, value))
                .collect(),
            _ => vec![],
        }
    }

    fn choose_parts(&mut self, parts: &[String], on: bool, cx: &mut Context<Self>) {
        let Some(batch) = &mut self.inspector.batch else { return };
        for part in parts {
            if on {
                batch.chosen.insert(part.clone());
            } else {
                batch.chosen.remove(part);
            }
        }
        cx.notify();
    }

    pub(in crate::canvas) fn batch_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let script = self.inspector.batch.as_ref()?.node.clone();
        if !self.owner() || self.read_only || self.story_doc(&script).is_none() {
            self.inspector.batch = None;
            return None;
        }
        let batch = self.inspector.batch.as_ref()?;
        let doc = self.story_doc(&script)?;
        let p = cx.theme();
        let view = window.viewport_size();
        let (width, height) = (WIDTH.min(f32::from(view.width) - 32.), HEIGHT.min(f32::from(view.height) - 32.));
        let pieces = self.batch_pieces(batch, doc, cx);
        let total = if batch.kind == Kind::Assets { elements(doc).count() } else { array(&doc[SHOTS]).len() };
        let credits = pieces
            .iter()
            .map(|piece| self.estimated_credits(&json!({"draft":piece.draft,"inputs":piece.inputs}), cx))
            .sum::<Option<i64>>()
            .filter(|_| !pieces.is_empty());
        let issue = self.batch_issue(batch, &pieces, cx);
        let blocked = issue.is_some();
        let length: i64 = pieces.iter().filter_map(|piece| piece.draft["duration"].as_i64()).sum();
        let body = if batch.kind == Kind::Assets {
            self.batch_assets(batch, doc, p, cx)
        } else {
            self.batch_shots(batch, doc, &pieces, p, window, cx)
        };
        let store = self.store.read(cx);
        let model = store.model(string(&batch.draft["model"]));
        let mark = model.map(|model| model_icon(model, &store.images, p));
        let name = model.map_or_else(|| t("desktop.canvas.maker.pickModel"), |model| model.name.clone());
        let pick = |id: &'static str, field: &'static str, glyph: &'static str, label: String| {
            let at = BoundsCell::default();
            bar::select(id, Some(glyph), label, true, &at, p)
                .h(px(36.))
                .on_click(cx.listener(move |this, _, window, cx| this.batch_menu(field, at.get(), window, cx)))
        };
        let at = BoundsCell::default();
        let bounds = at.clone();
        let models = div()
            .id("batch-model")
            .relative()
            .h_flex()
            .flex_none()
            .items_center()
            .h(px(36.))
            .max_w(px(260.))
            .px(px(8.))
            .gap(px(6.))
            .rounded(px(8.))
            .cursor_pointer()
            .wash(p.surface_hover)
            .child(at.track())
            .children(mark)
            .child(div().min_w_0().truncate().t_body().child(name))
            .child(icon("chevron-down", 16, p.primary))
            .on_click(cx.listener(move |this, _, window, cx| this.batch_menu("model", bounds.get(), window, cx)));
        let resolution = string(&batch.draft["resolution"]).to_uppercase();
        let ratio = string(&batch.draft["ratio"]);
        let ratio = if ratio == "auto" { t("common.ratioAuto") } else { ratio.to_owned() };
        let clips = batch.kind == Kind::Clips;
        let sharpness =
            (!resolution.is_empty()).then(|| pick("batch-resolution", "resolution", if clips { "focus" } else { "hd" }, resolution));
        let shape = (!ratio.is_empty()).then(|| pick("batch-ratio", "ratio", "ratio-wide", ratio));
        let specs = if clips { [shape, sharpness] } else { [sharpness, shape] };
        let specs = specs.into_iter().flatten();
        let submit = cx.listener(|this: &mut Self, _: &ClickEvent, window, cx| this.submit_batch(window, cx));
        let action = if batch.kind == Kind::Clips {
            let label = t_with("desktop.canvas.board.batch.clips.action", &[("count", pieces.len().to_string())]);
            press("batch-run", label, true, true, p).when(blocked, |d| d.bg(p.disabled)).on_click(submit).into_any_element()
        } else {
            bar::spend("batch-run", 36., credits, batch.kind.label("action"), blocked, p).on_click(submit).into_any_element()
        };
        let footer =
            div()
                .h_flex()
                .flex_none()
                .items_center()
                .h(px(72.))
                .px(px(16.))
                .gap(px(4.))
                .child(div().flex_none().px(px(8.)).t_body().text_color(p.secondary).child(t_with(
                    "desktop.canvas.board.batch.chosen",
                    &[("count", pieces.len().to_string()), ("total", total.to_string())],
                )))
                .child(models)
                .children(specs)
                .child(div().flex_1())
                .when(batch.kind == Kind::Clips && length > 0, |d| {
                    d.child(
                        div()
                            .mr(px(12.))
                            .t_body()
                            .text_color(p.secondary)
                            .child(t_with("desktop.canvas.board.batch.length", &[("seconds", length.to_string())])),
                    )
                })
                .child(action);
        let close = cx.listener(|_: &mut Self, _: &ClickEvent, window, cx| dialog::leave_in(window, cx, Self::close_batch));
        let panel = div()
            .id("batch-dialog")
            .w(px(width))
            .h(px(height))
            .v_flex()
            .rounded(px(24.))
            .bg(p.surface)
            .shadow(p.dialog())
            .text_color(p.primary)
            .child(
                div()
                    .h_flex()
                    .flex_none()
                    .items_center()
                    .h(px(56.))
                    .pl(px(16.))
                    .pr(px(12.))
                    .child(div().flex_1().t_heading().child(batch.kind.label("title")))
                    .child(square("batch-close", "close", 32., t("common.close"), true, p).on_click(close)),
            )
            .child(body)
            .child(footer);
        let target = cx.weak_entity();
        Some(
            div()
                .id("batch-modal")
                .child(modal(window, p, panel, move |window, cx| {
                    let _ = target.update(cx, |_, cx| dialog::leave_in(window, cx, Self::close_batch));
                }))
                .into_any_element(),
        )
    }

    fn batch_assets(&self, batch: &Batch, doc: &Value, p: Palette, cx: &Context<Self>) -> AnyElement {
        let mut list = div().id("batch-list").flex_1().min_h_0().w_full().px(px(16.)).overflow_y_scroll().v_flex().gap(px(8.));
        for (group, glyph, label) in [(PEOPLE, "user-circle", "desktop.assets.character"), (SCENES, "tent", "desktop.assets.scene")] {
            let items = array(&doc[group]);
            if items.is_empty() {
                continue;
            }
            let parts: Vec<_> = items.iter().map(|item| id(item).to_owned()).collect();
            let count = parts.iter().filter(|part| batch.chosen.contains(*part)).count();
            let open = !batch.folded.contains(group);
            let all = count == parts.len();
            list = list.child(
                div()
                    .id(group)
                    .h_flex()
                    .flex_none()
                    .items_center()
                    .h(px(40.))
                    .px(px(12.))
                    .gap(px(6.))
                    .rounded(px(8.))
                    .bg(p.background)
                    .cursor_pointer()
                    .wash(p.surface_hover)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let Some(batch) = &mut this.inspector.batch else { return };
                        if !batch.folded.remove(group) {
                            batch.folded.insert(group);
                        }
                        cx.notify();
                    }))
                    .child(icon(if open { "chevron-down" } else { "chevron-right" }, 16, p.secondary))
                    .child(div().ml(px(2.)).child(icon(glyph, 16, p.secondary)))
                    .child(div().flex_1().t_body_strong().child(format!("{}（{}）", t(label), items.len())))
                    .child(
                        div()
                            .id((group, 1usize))
                            .px(px(4.))
                            .rounded(px(6.))
                            .t_caption()
                            .text_color(p.secondary)
                            .wash(p.surface_pressed)
                            .child(t_with("desktop.canvas.board.batch.groupChosen", &[("count", count.to_string())]))
                            .tooltip(crate::ui::tooltip::text(t(if all {
                                "desktop.canvas.board.batch.none"
                            } else {
                                "desktop.canvas.board.batch.all"
                            })))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.choose_parts(&parts, !all, cx);
                            })),
                    ),
            );
            if !open {
                continue;
            }
            for (index, item) in items.iter().enumerate() {
                let part = id(item).to_owned();
                let on = batch.chosen.contains(&part);
                let picture = self.element_picture(&batch.node, item);
                let image = picture.path().and_then(|path| self.store.read(cx).image(path));
                let prompt = string(&item["prompt"]).trim();
                let row = div()
                    .id(SharedString::from(format!("batch-{part}")))
                    .relative()
                    .flex_none()
                    .h_flex()
                    .items_start()
                    .w_full()
                    .h(px(112.))
                    .pl(px(15.))
                    .pr(px(11.))
                    .pt(px(11.))
                    .gap(px(16.))
                    .rounded(px(16.))
                    .border_1()
                    .border_color(p.border)
                    .cursor_pointer()
                    .hover(|d| d.border_color(p.border_strong))
                    .child(tick(Some(on), true, 8., p).mt(px(4.)))
                    .child(div().flex_none().size(px(88.)).rounded(px(8.)).bg(p.background).flex().items_center().justify_center().map(
                        |d| match image {
                            Some(image) => d.child(img(image).size_full().rounded(px(8.)).object_fit(ObjectFit::Cover)),
                            None => d.child(icon(if group == PEOPLE { "ticket-role" } else { "ticket-scene" }, 24, p.disabled)),
                        },
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .ml(px(-4.))
                            .v_flex()
                            .gap(px(8.))
                            .child(div().t_body().font_weight(FontWeight::SEMIBOLD).truncate().child(title_of(item)))
                            .child(
                                div()
                                    .h(px(60.))
                                    .w_full()
                                    .px(px(12.))
                                    .py(px(10.))
                                    .rounded(px(8.))
                                    .bg(p.background)
                                    .t_body()
                                    .text_color(if prompt.is_empty() { p.tertiary } else { p.secondary })
                                    .child(div().w_full().line_clamp(2).text_ellipsis().child(if prompt.is_empty() {
                                        t("desktop.canvas.board.batch.noPrompt")
                                    } else {
                                        prompt.to_owned()
                                    })),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.choose_parts(std::slice::from_ref(&part), !on, cx)));
                list = list.child(crate::ui::motion::enter(SharedString::from(format!("batch-in-{group}-{index}")), index, row));
            }
        }
        list.into_any_element()
    }

    fn batch_shots(
        &self,
        batch: &Batch,
        doc: &Value,
        pieces: &[Piece],
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let clips = batch.kind == Kind::Clips;
        let models = &self.store.read(cx).acct.models;
        let choice = clips
            && params::model(&batch.draft, models).is_some_and(|model| {
                model.capabilities_of(Some(params::mode(&batch.draft, &json!([{"role":"start"}])))).sound == "optional"
            });
        let sound = batch.draft["sound"] == true;
        let toggle = choice.then(|| {
            let target = cx.weak_entity();
            switch("batch-sound", sound, window, cx, move |on, _, cx| {
                let _ = target.update(cx, |this, cx| this.batch_option("sound", json!(on), cx));
            })
            .into_any_element()
        });
        let shots = array(&doc[SHOTS]);
        let rows: Vec<_> = shots
            .iter()
            .enumerate()
            .map(|(index, shot)| {
                let part = id(shot).to_owned();
                let on = batch.chosen.contains(&part);
                let still = self.shot_picture(&batch.node, &part, false);
                let element = progress::cast(doc, shot).into_iter().next_back();
                let path = still
                    .path()
                    .map(str::to_owned)
                    .or_else(|| element.and_then(|element| self.element_picture(&batch.node, &element).path().map(str::to_owned)));
                let image = path.and_then(|path| self.store.read(cx).image(&path));
                let place = progress::elements(doc).find(|element| element["id"] == shot["scene"]).map(title_of);
                let title = match place {
                    Some(place) => format!("{} · {place}", shot_number(index)),
                    None => shot_number(index),
                };
                let action = string(&shot["action"]).trim();
                let text = if action.is_empty() { named(doc, string(&shot["image"])) } else { action.to_owned() };
                // 模型不支持设定的秒数时，显示实际采用的时长
                let real = pieces.iter().find(|piece| piece.part == clip_part(&part)).and_then(|piece| piece.draft["duration"].as_i64());
                let length = real.or_else(|| batch.seconds.get(&part).copied()).unwrap_or_else(|| shots::seconds(shot));
                let stepper = clips.then(|| self.batch_stepper(batch, &part, length, p, cx));
                div()
                    .id(SharedString::from(format!("batch-{part}")))
                    .h_flex()
                    .flex_none()
                    .items_center()
                    .w_full()
                    .h(px(60.))
                    .px(px(15.))
                    .pr(px(11.))
                    .gap(px(12.))
                    .cursor_pointer()
                    .when(index > 0, |d| d.border_t_1().border_color(p.border).h(px(61.)))
                    .child(tick(Some(on), true, 8., p))
                    .child(
                        div()
                            .flex_none()
                            .w(px(80.))
                            .h(px(44.))
                            .rounded(px(8.))
                            .bg(p.background)
                            .flex()
                            .items_center()
                            .justify_center()
                            .map(|d| match image {
                                Some(image) => d.child(img(image).w(px(80.)).h(px(44.)).rounded(px(8.)).object_fit(ObjectFit::Cover)),
                                None => d.child(icon("picture", 20, p.disabled)),
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .v_flex()
                            .gap(px(4.))
                            .child(div().t_body_strong().truncate().child(title))
                            .child(div().t_caption().text_color(p.secondary).truncate().child(text)),
                    )
                    .children(stepper)
                    .on_click(cx.listener(move |this, _, _, cx| this.choose_parts(std::slice::from_ref(&part), !on, cx)))
            })
            .collect();
        let parts: Vec<_> = shots.iter().map(|shot| id(shot).to_owned()).collect();
        let all = parts.iter().all(|part| batch.chosen.contains(part));
        let remark = if clips {
            t(if sound { "desktop.canvas.board.batch.remark.sound" } else { "desktop.canvas.board.batch.remark.silent" })
        } else {
            t("desktop.canvas.board.batch.remark.stills")
        };
        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .px(px(16.))
            .v_flex()
            .child(
                div()
                    .h_flex()
                    .flex_none()
                    .items_center()
                    .h(px(40.))
                    .px(px(12.))
                    .gap(px(8.))
                    .rounded(px(8.))
                    .bg(p.background)
                    .t_body()
                    .text_color(p.secondary)
                    .child(icon("picture", 16, p.secondary))
                    .child(div().min_w_0().truncate().child(batch.kind.label("note"))),
            )
            .child(
                div()
                    .h_flex()
                    .flex_none()
                    .items_center()
                    .h(px(40.))
                    .gap(px(8.))
                    .t_caption()
                    .text_color(p.secondary)
                    .child(div().flex_1().min_w_0().truncate().child(remark))
                    .children(
                        toggle.map(|toggle| {
                            div().h_flex().items_center().gap(px(8.)).child(t("desktop.canvas.board.batch.sound")).child(toggle)
                        }),
                    )
                    .child(
                        div()
                            .id("batch-all")
                            .px(px(6.))
                            .py(px(4.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .text_color(p.primary)
                            .wash(p.surface_hover)
                            .child(t(if all { "desktop.canvas.board.batch.none" } else { "desktop.canvas.board.batch.all" }))
                            .on_click(cx.listener(move |this, _, _, cx| this.choose_parts(&parts, !all, cx))),
                    ),
            )
            .child(
                div()
                    .id("batch-list")
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .rounded(px(16.))
                    .border_1()
                    .border_color(p.border)
                    .children(rows),
            )
            .into_any_element()
    }

    /// 时长步进：模型可选的秒数里取上一个或下一个
    fn batch_stepper(&self, batch: &Batch, part: &str, now: i64, p: Palette, cx: &Context<Self>) -> Div {
        let models = &self.store.read(cx).acct.models;
        let steps: Vec<i64> = params::model(&batch.draft, models).map_or_else(Vec::new, |model| {
            let caps = model.capabilities_of(Some(params::mode(&batch.draft, &json!([{"role":"start"}]))));
            caps.duration_by_resolution.get(string(&batch.draft["resolution"])).unwrap_or(&caps.durations).clone()
        });
        let more = steps.iter().copied().filter(|step| *step > now).min();
        let less = steps.iter().copied().filter(|step| *step < now).max();
        let arrow = |glyph: &'static str, to: Option<i64>| {
            let part = part.to_owned();
            div()
                .id((glyph, now as usize))
                .flex_1()
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .when(to.is_none(), |d| d.opacity(0.36))
                .when_some(to, |d, to| {
                    d.cursor_pointer().wash(p.surface_hover).on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if let Some(batch) = &mut this.inspector.batch {
                            batch.seconds.insert(part.clone(), to);
                        }
                        cx.notify();
                    }))
                })
                .child(icon(glyph, 12, p.secondary))
        };
        div()
            .h_flex()
            .flex_none()
            .items_center()
            .h(px(36.))
            .rounded(px(8.))
            .bg(p.background)
            .child(
                div()
                    .px(px(12.))
                    .t_body_strong()
                    .tabular()
                    .whitespace_nowrap()
                    .child(t_with("composer.seconds", &[("seconds", now.to_string())])),
            )
            .child(div().w(px(1.)).h(px(20.)).bg(p.border))
            .child(
                div()
                    .id(SharedString::from(format!("batch-step-{part}")))
                    .w(px(32.))
                    .h_full()
                    .py(px(4.))
                    .v_flex()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(arrow("chevron-up", more))
                    .child(arrow("chevron-down", less)),
            )
    }
}
