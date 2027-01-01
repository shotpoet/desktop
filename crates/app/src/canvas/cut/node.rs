//! 画布剪辑节点与剪辑方案一一对应。节点的标题和封面来自方案

use super::*;

impl Cut {
    pub(super) fn sync_versions(&mut self, nodes: &[Value], cx: &App) -> bool {
        let Some(store) = &self.store else { return false };
        let versions: HashMap<_, _> = nodes
            .iter()
            .filter_map(|n| {
                let cut = &n["cut"];
                Some((cut["edit"].as_str()?.to_owned(), cut["revision"].as_i64()?))
            })
            .collect();
        if versions == self.versions {
            return false;
        }
        let previous = std::mem::replace(&mut self.versions, versions);
        let local = store.read(cx);
        if !self.open() && !local.editing.cuts_ready {
            return false;
        }
        let stale = local.board.as_ref().is_some_and(|board| {
            self.versions.iter().any(|(key, &revision)| {
                previous.get(key) != Some(&revision)
                    && board.edits.iter().find(|e| e.key == *key).is_none_or(|e| e.revision.unwrap_or_default() < revision)
            })
        });
        stale || previous.keys().any(|id| !self.versions.contains_key(id))
    }
}

impl Canvas {
    pub(in crate::canvas) fn cut_name_store(&self, cx: &App) -> Option<Entity<AppStore>> {
        let store = self.cut.store.as_ref()?;
        let cut = store.read(cx);
        (self.owner() && cut.canvas_board.as_deref() == Some(self.board.as_str()) && same_account(self.store.read(cx), cut))
            .then(|| store.clone())
    }

    pub(super) fn cut_node(&self, edit: &str) -> Option<&str> {
        self.nodes.iter().find(|n| n["cut"]["edit"] == edit).map(key)
    }

    pub(super) fn show_cut_node(&mut self, edit: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.denied || self.closing || edit.is_empty() || !self.realtime() || !self.owner() {
            return;
        }
        if self.cut.open() {
            self.dock_for_node(window, cx);
        }
        self.flush_inspector(cx);
        self.stop_following(cx);
        self.close_storyboard();
        if let Some(id) = self.cut_node(edit) {
            if self.boxes.contains_key(id) {
                self.reveal(id.to_owned(), window, cx);
            }
        } else {
            self.focus.focus(window, cx);
            self.send(Method::POST, format!("/api/canvas/edits/{edit}/node"), Value::Null, cx);
        }
    }

    pub(in crate::canvas) fn open_cut_node(&mut self, node: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.node(node).and_then(|v| v["cut"]["edit"].as_str()) else { return };
        self.open_cut_id(edit.to_owned(), true, window, cx);
    }

    pub(in crate::canvas) fn request_cut(&mut self, id: String, cx: &mut Context<Self>) {
        if self.owner() && !self.closing && !id.is_empty() {
            self.cut.requested = Some(id);
            cx.notify();
        }
    }

    pub(in crate::canvas) fn open_requested_cut(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.cut.requested.take() {
            self.open_cut_id(id, false, window, cx);
        }
    }

    fn open_cut_id(&mut self, edit: String, full: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.owner() || self.denied || self.closing || !self.realtime() || edit.is_empty() {
            return;
        }
        self.flush_inspector(cx);
        if full {
            self.stop_following(cx);
            self.panel = None;
            self.anchor = None;
        }
        if self.cut.stage.is_none() {
            self.init_cut(window, cx);
        } else if !self.cut.open() || !full {
            // 对话操作可能只改动时间线，没有对应节点。跳转以操作完成后的方案列表为准
            self.cut.pending_refresh = true;
            self.refresh_cuts(cx);
        }
        if full || !self.cut.open() {
            self.set_cut_view(if full { CutView::Full } else { CutView::Dock }, cx);
        }
        if full && let Some(stage) = &self.cut.stage {
            let focus = stage.read(cx).focus.clone();
            focus.focus(window, cx);
        }
        if let Some(store) = &self.cut.store {
            store.update(cx, |store, cx| store.open_canvas_cut(edit, cx));
        }
        cx.notify();
    }
}
