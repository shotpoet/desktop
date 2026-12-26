//! 画布快速查找与节点列表。列表的筛选和排序在画布内保留

use super::*;

const KINDS: [&str; 5] = ["canvas.list.allKinds", "common.image", "common.video", "common.audio", "canvas.labels.text"];
const STATES: [&str; 5] = [
    "canvas.list.allStatuses",
    "canvas.list.status.running",
    "canvas.list.status.failed",
    "canvas.labels.draft",
    "canvas.list.status.done",
];
const SORT: [&str; 4] = ["library.sort.newest", "library.sort.oldest", "canvas.list.sort.kind", "canvas.list.sort.status"];

#[derive(Default)]
pub(in crate::canvas) struct List {
    pub(in crate::canvas) quick: bool,
    kind: usize,
    status: usize,
    sort: usize,
}

fn category(n: &Value) -> usize {
    match media(n) {
        "video" => 2,
        "audio" => 3,
        "text" | "script" => 4,
        _ => 1,
    }
}

fn timestamp(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| chrono::DateTime::parse_from_rfc3339(value.as_str()?).ok().map(|t| t.timestamp_millis()))
}

fn status(n: &Value) -> usize {
    match n["kind"].as_str() {
        Some("draft") => 3,
        Some("text") if !n["text"].is_string() => 3,
        Some("script") if !n["script"].is_object() => 3,
        Some("asset") if output(n)["pending"] == true => 1,
        Some("generation") if inspector::running(n) || array(&n["generation"]["outputs"]).is_empty() => 1,
        Some("generation") if output(n)["status"] != "succeeded" => 2,
        _ => 4,
    }
}

fn tag(n: &Value) -> &'static str {
    match n["kind"].as_str() {
        Some("text") => "canvas.labels.text",
        Some("script") => "canvas.labels.script",
        Some("draft") => "canvas.labels.draft",
        Some("tool") => "canvas.director.label",
        Some("asset") => "canvas.labels.upload",
        _ if n["generation"]["editKind"].as_str().is_some_and(|s| !s.is_empty()) => "detail.nodes.editing",
        _ if media(n) == "video" && !array(&n["inputs"]).is_empty() => "detail.nodes.animate",
        _ if array(&n["inputs"]).len() > 1 => "canvas.labels.composition",
        _ if !array(&n["inputs"]).is_empty() => "detail.nodes.reference",
        _ => "detail.nodes.original",
    }
}

fn words(n: &Value) -> String {
    let mut result = prompt(n);
    if let Some(text) = inspector::sources::source_text(n).filter(|_| n["kind"] == "script") {
        result.push_str(&text);
    }
    if n["kind"] == "tool" {
        for value in array(&n["scene"]["items"]).iter().chain(array(&n["scene"]["cameras"])) {
            result.push(' ');
            result.push_str(value["name"].as_str().unwrap_or_default());
        }
    }
    result
}

fn filter_row(id: &'static str, names: &[&str], selected: usize, p: Palette, cx: &Context<Canvas>) -> Div {
    div().h_flex().flex_wrap().gap(px(3.)).flex_none().children(names.iter().enumerate().map(|(i, name)| {
        div()
            .id((id, i))
            .px(px(7.))
            .py(px(5.))
            .rounded(px(7.))
            .cursor_pointer()
            .t_caption()
            .text_color(if selected == i { p.accent } else { p.secondary })
            .when(selected == i, |d| d.bg(p.alpha2))
            .hover(|d| d.bg(p.surface_hover))
            .child(t(name))
            .on_click(cx.listener(move |this, _, _, cx| {
                let list = &mut this.manage.list;
                match id {
                    "node-kind" => list.kind = i,
                    "node-status" => list.status = i,
                    _ => list.sort = i,
                }
                cx.notify();
            }))
    }))
}

impl Canvas {
    pub(in crate::canvas) fn quick_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.panel == Some(Panel::Nodes) && self.manage.list.quick {
            self.filter.update(cx, |input, cx| {
                input.focus(window, cx);
                input.select_all(window, cx);
            });
            return;
        }
        self.panel = None;
        self.open_panel(Panel::Nodes, window, cx);
        self.manage.list.quick = true;
        self.filter.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    pub(in crate::canvas) fn matches(&self, cx: &App) -> Vec<&Value> {
        let filter = &self.manage.list;
        let q = if filter.quick { self.filter.read(cx).value().trim().to_lowercase() } else { String::new() };
        let mut found: Vec<_> = self
            .nodes
            .iter()
            .filter(|n| {
                if !self.boxes.contains_key(key(n)) {
                    return false;
                }
                if !filter.quick {
                    return (filter.kind == 0 || category(n) == filter.kind) && (filter.status == 0 || status(n) == filter.status);
                }
                n["kind"] != "draft"
                    && (q.is_empty()
                        || [edit::title(n), words(n), t(tag(n)), t(KINDS[category(n)])].join(" ").to_lowercase().contains(&q)
                        || self.groups.iter().any(|g| {
                            array(&g["members"]).contains(&n["key"]) && g["name"].as_str().is_some_and(|s| s.to_lowercase().contains(&q))
                        }))
            })
            .collect();
        let sort = if filter.quick { 0 } else { filter.sort };
        found.sort_by_cached_key(|n| {
            let rank = match sort {
                2 => category(n),
                3 => status(n),
                _ => 0,
            };
            let date = if filter.quick {
                timestamp(&n["createdAt"])
            } else {
                timestamp(&n["generation"]["createdAt"])
                    .or_else(|| timestamp(&n["upload"]["generation"]["createdAt"]))
                    .or_else(|| timestamp(&n["createdAt"]))
            }
            .unwrap_or_default();
            (rank, if sort == 1 { date } else { date.saturating_neg() })
        });
        if filter.quick {
            found.truncate(8)
        }
        found
    }

    pub(super) fn node_list(&self, window: &Window, cx: &Context<Self>) -> (Div, usize) {
        let p = cx.theme();
        let list = &self.manage.list;
        let found = self.matches(cx);
        let count = found.len();
        let mut body = div().v_flex().min_h_0().gap(px(5.));
        if list.quick {
            body = body.child(div().flex_none().child(ui::field::input(&self.filter, window, cx)));
        } else {
            body = body
                .child(filter_row("node-kind", &KINDS, list.kind, p, cx))
                .child(filter_row("node-status", &STATES, list.status, p, cx))
                .child(filter_row("node-sort", &SORT, list.sort, p, cx));
        }
        let mut rows = div().id("board-node-matches").v_flex().min_h_0().overflow_y_scroll();
        if found.is_empty() {
            rows = rows.child(div().p(px(10.)).t_caption().child(t("canvas.find.empty")))
        }
        for node in found {
            let id = key(node).to_owned();
            let selected = self.selected.last() == Some(&id);
            let state = status(node);
            let label = t(if !list.quick && matches!(state, 1 | 2) { STATES[state] } else { tag(node) });
            let glyph = match media(node) {
                "audio" => "music",
                "video" => "type-video",
                "tool" => "cube",
                "script" => "agent-script",
                "text" => "text",
                _ => "type-image",
            };
            let image = preview(node)
                .and_then(|path| self.store.read(cx).image(path))
                .map(ImageSource::from)
                .or_else(|| self.video_posters.get(node).map(|p| ImageSource::from(p.image.clone())));
            let name = edit::custom_title(node).map(str::to_owned).unwrap_or_else(|| {
                let words = words(node);
                if words.trim().is_empty() {
                    label.clone()
                } else {
                    words.trim().lines().next().unwrap_or_default().chars().take(80).collect()
                }
            });
            rows = rows.child(
                div()
                    .id(SharedString::from(format!("goto-{id}")))
                    .h_flex()
                    .h(px(38.))
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .px(px(7.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .hover(|d| d.bg(p.surface_hover))
                    .when(selected, |d| d.bg(p.alpha1))
                    .child(
                        div()
                            .flex_none()
                            .size(px(26.))
                            .rounded(px(6.))
                            .overflow_hidden()
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(p.background)
                            .when(image.is_none(), |d| d.child(icon(glyph, 16, p.secondary)))
                            .children(image.map(|im| img(im).size_full().object_fit(ObjectFit::Cover))),
                    )
                    .child(div().flex_1().min_w_0().truncate().t_body().child(name))
                    .child(div().t_caption().text_color(if state == 2 { p.warning } else { p.tertiary }).child(label))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.reveal(id.clone(), window, cx);
                        if !this.manage.list.quick {
                            this.panel = Some(Panel::Nodes)
                        }
                    })),
            );
        }
        (body.child(rows), count)
    }
}
