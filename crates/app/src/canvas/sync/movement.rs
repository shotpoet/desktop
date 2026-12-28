//! 拖动按未确认的最后落点接续。丢失回执时先检查整批位置和画框归属

use super::*;

impl Command {
    fn moves(&self) -> &[Value] {
        if self.move_attempt.is_some() { array(&self.body["nodes"]) } else { &[] }
    }

    pub(super) fn move_confirmed(&self, snapshot: &Snapshot, board: &str) -> Result<bool, Error> {
        let conflict = || Error::Status { status: 409, message: String::new() };
        if key(&snapshot.board) != board || snapshot.board["mode"] != "free" {
            return Err(conflict());
        }
        let current: HashMap<_, _> = snapshot.content.nodes.iter().map(|n| (key(n), n)).collect();
        let mut saved = true;
        let mut unchanged = true;
        for patch in self.moves() {
            let node = current.get(key(patch)).ok_or_else(conflict)?;
            let frame = node["frame"].as_str().unwrap_or_default();
            let from = patch["expectFrame"].as_str().unwrap_or_default();
            let at = |pos: &Value| ["x", "y"].iter().all(|field| node[*field].as_f64() == pos[*field].as_f64());
            saved &= frame == patch["frame"].as_str().unwrap_or(from) && at(patch);
            unchanged &= frame == from && at(&patch["expectPosition"]);
        }
        if saved || unchanged { Ok(saved) } else { Err(conflict()) }
    }
}

impl Canvas {
    pub(in crate::canvas) fn pending_move(&self, id: &str) -> Option<&Value> {
        self.writes
            .iter()
            .rev()
            .filter_map(Queued::command)
            .chain(self.active_write.as_deref())
            .flat_map(Command::moves)
            .find(|patch| key(patch) == id)
    }

    pub(in crate::canvas) fn apply_pending_moves(&mut self) {
        let commands = self.active_write.as_deref().into_iter().chain(self.writes.iter().filter_map(Queued::command));
        for patch in commands.flat_map(Command::moves) {
            if let Some(rect) = self.boxes.get_mut(key(patch)) {
                rect.x = num(&patch["x"]);
                rect.y = num(&patch["y"]);
            }
        }
    }

    pub(in crate::canvas) fn send_move(&mut self, nodes: Vec<Value>, frames: Vec<Value>, cx: &mut Context<Self>) {
        if self.read_only || self.board.is_empty() {
            return;
        }
        let body = json!({"nodes":nodes,"frames":frames,"layoutVersion":LAYOUT_VERSION});
        let mut command = Command::new(Method::PATCH, self.endpoint("nodes"), body);
        if self.realtime() {
            command.move_attempt = Some(0);
        }
        self.enqueue(command, Direction::Normal, cx);
    }

    pub(super) fn retry_move(&self, command: &Command, direction: Direction, error: &Error, cx: &mut Context<Self>) -> bool {
        let Some(attempt) = command.move_attempt.filter(|n| *n < 2) else { return false };
        let Some(delay) = save_retry_delay(error, attempt).filter(|d| *d <= Duration::from_secs(30)) else { return false };
        if attempt == 0 {
            toast::show(cx, t("canvasCollab.retryMove"), false);
        }
        let epoch = self.access_epoch;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |this, cx| {
                if epoch != this.access_epoch || this.denied {
                    return;
                }
                let Some(active) = this.active_write.take() else { return };
                let mut command = std::sync::Arc::unwrap_or_clone(active);
                command.move_attempt = Some(attempt + 1);
                this.busy = false;
                this.writes.push_front(Queued::Write(command, direction));
                this.run_next(cx);
            });
        })
        .detach();
        true
    }

    pub(super) fn move_conflict(&mut self, command: &Command, direction: Direction, cx: &mut Context<Self>) {
        // 同批节点的后续拖动依赖这次落点，其他节点的操作仍可提交
        let mut affected: HashSet<_> = command.moves().iter().map(|n| key(n).to_owned()).collect();
        self.writes.retain(|entry| {
            let Some(pending) = entry.command() else { return false };
            if pending.moves().iter().any(|n| affected.contains(key(n))) {
                affected.extend(pending.moves().iter().map(|n| key(n).to_owned()));
                return false;
            }
            true
        });
        self.cancel_close();
        self.full_pending = true;
        self.refresh_pending = true;
        toast::error(cx, t(if direction == Direction::Normal { "canvas.history.changed" } else { "canvas.history.conflict" }));
        self.run_next(cx);
    }
}
