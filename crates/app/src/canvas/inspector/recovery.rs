//! 原节点已被移除或更换内容时，保留未提交的输入，按当前画布的可用来源另存

use super::*;

fn available_name(nodes: &[Value], name: &str) -> String {
    let taken: HashSet<_> = nodes.iter().filter_map(|n| n["name"].as_str()).map(str::to_lowercase).collect();
    let mut candidate: String = name.chars().take(40).collect();
    let mut index = 2;
    while taken.contains(&candidate.to_lowercase()) {
        let suffix = format!(" {index}");
        candidate = name.chars().take(40 - suffix.len()).collect();
        candidate.push_str(&suffix);
        index += 1;
    }
    candidate
}

impl Canvas {
    fn discard_edit(&mut self, id: EntityId, cx: &mut Context<Self>) {
        if self.inspector.active.as_ref().is_some_and(|edit| edit.editor.entity_id() == id) {
            self.inspector.active = None;
            self.inspector.timer = None;
            self.inspector.sheet = None;
            self.inspector.menu = None;
        }
        self.inspector.held.retain(|e| e.editor.entity_id() != id);
        cx.notify();
    }

    pub(in crate::canvas) fn begin_fork(&mut self, id: EntityId, target: String) {
        let edit = self.inspector.active.iter().chain(&self.inspector.held).find(|e| e.editor.entity_id() == id);
        self.inspector.fork = edit.map(|e| (id, target, e.value.clone()));
    }

    pub(in crate::canvas) fn finish_fork(&mut self, cx: &mut Context<Self>) {
        let Some((id, target, submitted)) = self.inspector.fork.as_ref() else { return };
        let Some(node) = self.node(target) else { return };
        let id = *id;
        // 只清除已另存的内容，请求发出后继续输入的内容仍属于原节点
        let unchanged = self
            .inspector
            .active
            .iter()
            .chain(&self.inspector.held)
            .any(|edit| edit.editor.entity_id() == id && edit.saving == 0 && &edit.value == submitted);
        if !self.read_only
            && string(&node["name"]).is_empty()
            && let name = string(&submitted["name"]).trim()
            && !name.is_empty()
        {
            self.name_fork(target.clone(), available_name(&self.nodes, name), cx);
        }
        self.inspector.fork = None;
        if unchanged {
            self.discard_edit(id, cx);
        }
    }

    pub(super) fn fork_edit(&mut self, id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only || self.busy || self.loading || self.failed {
            return;
        }
        let Some(edit) = self.inspector.active.iter().chain(&self.inspector.held).find(|e| e.editor.entity_id() == id) else { return };
        let fields = &edit.value;
        let mut node = json!({"id":edit.key,"inputs":fields["inputs"],"x":0,"y":0});
        match edit.kind.as_str() {
            "text" | "script" => {
                node["kind"] = json!(edit.kind);
                node["text"] = fields["text"].clone();
                if fields["script"].is_object() {
                    node["script"] = fields["script"].clone();
                }
            }
            "draft" | "generation" if fields["draft"]["prompt"].is_array() => {
                node["kind"] = json!("draft");
                let (draft, inputs) = copied_draft(&edit.kind, fields);
                node["draft"] = draft;
                node["inputs"] = inputs;
            }
            _ => {
                node["kind"] = json!("text");
                node["text"] = fields["name"].clone();
                node["inputs"] = json!([]);
            }
        }
        let clip = json!({"nodes":[node],"board":self.board});
        self.focus.focus(window, cx);
        self.anchor = None;
        self.insert_fork(&clip, id, cx);
    }

    pub(in crate::canvas) fn recovery_notice(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if self.read_only || self.denied || self.panel.is_some() {
            return None;
        }
        let edit = self.inspector.active.iter().chain(&self.inspector.held).find(|e| {
            e.saving == 0
                && (e.dirty() || e.save_error.is_some() || (e.modified() && !self.node(&e.key).is_some_and(|node| e.matches(node))))
                && !(self.selected.len() == 1 && self.selected[0] == e.key && self.node(&e.key).is_some_and(|n| e.matches(n)))
        })?;
        let id = edit.editor.entity_id();
        let key = edit.key.clone();
        let motion = edit.broken();
        let exists = self.node(&key).is_some_and(|node| edit.matches(node)) && self.boxes.contains_key(&key);
        let version = self
            .node(&key)
            .filter(|node| !exists && self.owner() && edit.kind == "generation" && node["kind"] == "generation")
            .and_then(|node| array(&node["versions"]).iter().position(|id| id == &edit.version));
        let browsable = version.is_some() && self.selected.len() == 1 && self.selected[0] == key;
        let history_key = key.clone();
        let anchor = self.inspector.history.recovery.clone();
        let p = cx.theme();
        let prompt = display_prompt(&edit.value);
        let name = string(&edit.value["name"]);
        let renamed = if edit.value["name"] != edit.base["name"] { name } else { "" };
        let preview = [renamed, prompt.text().as_ref(), string(&edit.value["script"]["title"]), name]
            .into_iter()
            .find(|s| !s.trim().is_empty())
            .unwrap_or_default()
            .lines()
            .next()
            .unwrap_or_default()
            .chars()
            .take(100)
            .collect::<String>();
        let pending = self.busy || self.loading;
        let action = if exists {
            button::dark("resume-edit", t("canvasInspector.resume")).small().disabled(pending).on_click(cx.listener(
                move |this, _, window, cx| {
                    this.inspector.motion_new = motion.then(|| key.clone());
                    this.reveal(key.clone(), window, cx)
                },
            ))
        } else {
            button::dark("fork-lost", t("canvas.director.fork"))
                .small()
                .disabled(pending || self.failed)
                .on_click(cx.listener(move |this, _, window, cx| this.fork_edit(id, window, cx)))
        };
        let notice = div()
            .id("unsaved-edit")
            .absolute()
            .top(px(16.))
            .left(px(((self.visible_size().0 - 384.) / 2.).max(72.)))
            .w(px(384.))
            .rounded(px(16.))
            .bg(p.surface)
            .shadow(p.popover())
            .occlude()
            .v_flex()
            .gap(px(10.))
            .p(px(14.))
            .t_body()
            .text_color(p.primary)
            .child(if let Some(index) = version {
                t_with("canvasVersions.kept", &[("number", (index + 1).to_string())])
            } else {
                t(if !exists {
                    "canvasInspector.detached"
                } else if edit.waiting() {
                    "canvasInspector.retrying"
                } else {
                    "canvasInspector.unsaved"
                })
            })
            .when(!preview.is_empty(), |d| d.child(div().truncate().t_small().text_color(p.secondary).child(preview)))
            .child(
                div()
                    .h_flex()
                    .gap(px(8.))
                    .justify_end()
                    .flex_wrap()
                    .when(browsable, |row| {
                        row.child(
                            div().relative().flex_none().child(anchor.track()).child(
                                button::outline("resume-version", t("canvas.history.title"))
                                    .small()
                                    .disabled(pending)
                                    .on_click(cx.listener(move |this, _, _, cx| this.open_node_history(&history_key, anchor.clone(), cx))),
                            ),
                        )
                    })
                    .child(
                        button::outline("discard-lost", t("canvas.composer.discard"))
                            .small()
                            .disabled(pending)
                            .on_click(cx.listener(move |this, _, _, cx| this.discard_edit(id, cx))),
                    )
                    .child(action),
            );
        Some(notice.into_any_element())
    }
}
