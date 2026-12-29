//! 拖动按未确认的最后落点接续。丢失回执时先检查整批位置、画框尺寸和成员归属

use super::*;
use std::borrow::Cow;

impl Command {
    fn moves(&self) -> &[Value] {
        if self.move_attempt.is_some() || matches!(self.guard.as_deref(), Some(Guard::Cover { .. })) {
            array(&self.body["nodes"])
        } else {
            &[]
        }
    }

    fn moved_frames(&self) -> impl Iterator<Item = &str> {
        array(&self.body["frames"]).iter().filter(|f| layout::positioned(f)).map(key)
    }

    pub(super) fn move_confirmed(&self, nodes: &[Value], frames: &[Value]) -> Result<bool, Error> {
        let conflict = || Error::Status { status: 409, message: String::new() };
        let current: HashMap<_, _> = nodes.iter().map(|n| (key(n), n)).collect();
        let mut saved = true;
        let mut unchanged = true;
        for patch in self.moves() {
            let node = current.get(key(patch)).ok_or_else(conflict)?;
            let frame = node["frame"].as_str().unwrap_or_default();
            let from = patch["expectFrame"].as_str().unwrap_or_default();
            let at = |pos: &Value| ["x", "y"].iter().all(|field| node[*field].as_f64() == pos[*field].as_f64());
            // 缩放画框的成员只变更归属，节点本身的落点保持不变
            let target = if layout::positioned(patch) { patch } else { &patch["expectPosition"] };
            saved &= frame == patch["frame"].as_str().unwrap_or(from) && at(target);
            unchanged &= frame == from && at(&patch["expectPosition"]);
        }
        // 即使没有成员跨过边界，也要核对画框本身的移动或缩放
        for patch in array(&self.body["frames"]) {
            let frame = frames.iter().find(|f| key(f) == key(patch)).ok_or_else(conflict)?;
            let expected = &patch["expect"];
            if ["locked", "collapsed"].iter().any(|&k| (frame[k] == true) != (expected[k] == true)) {
                return Err(conflict());
            }
            for field in ["x", "y", "w", "h"] {
                let value = frame[field].as_f64();
                unchanged &= value == expected[field].as_f64();
                saved &= value == patch.get(field).unwrap_or(&expected[field]).as_f64();
            }
        }
        if saved || unchanged { Ok(saved) } else { Err(conflict()) }
    }
}

impl Canvas {
    // 合并前核对拖动起点。改名、改正文等操作不改变拖动依据
    pub(super) fn drag_target_changed(&self, updates: &[Value], auto: bool) -> bool {
        match &self.drag {
            Some(Drag::Move { original, .. }) => {
                auto || updates.iter().any(|new| {
                    let id = key(new);
                    original.contains_key(id)
                        && self.node(id).is_none_or(|old| {
                            old["frame"].as_str() != new["frame"].as_str() || ["x", "y"].iter().any(|&f| old[f].as_f64() != new[f].as_f64())
                        })
                })
            }
            Some(Drag::Wire { source, sources, .. }) => {
                auto != self.auto
                    || updates.iter().any(|new| {
                        let id = key(new);
                        (id == source || sources.iter().any(|k| k == id))
                            && self.node(id).is_none_or(|old| {
                                old["kind"] != new["kind"]
                                    || media(old) != media(new)
                                    || edit::can_feed(old) != edit::can_feed(new)
                                    || old["generation"]["key"] != new["generation"]["key"]
                                    || old["output"] != new["output"]
                                    || output(old)["id"] != output(new)["id"]
                                    || layout::output_index(old) != layout::output_index(new)
                                    || old["inputs"] != new["inputs"]
                            })
                    })
            }
            _ => false,
        }
    }

    // 合并后按最新可见性、画框成员和锁定状态判断能否继续
    pub(super) fn drag_valid(&self) -> bool {
        match &self.drag {
            Some(Drag::Move { original, .. }) => {
                !self.read_only
                    && !self.auto
                    && original.keys().all(|id| self.boxes.contains_key(id) && self.node(id).is_some_and(|node| !self.locked(node)))
            }
            Some(Drag::Frame(drag)) => drag.valid(self),
            Some(Drag::Wire { source, sources, .. }) => {
                !self.read_only && self.boxes.contains_key(source) && sources.iter().all(|id| self.boxes.contains_key(id))
            }
            _ => true,
        }
    }

    fn pending_commands(&self) -> impl DoubleEndedIterator<Item = &Command> {
        self.writes.iter().rev().filter_map(Queued::command).chain(self.active_write.as_deref())
    }

    pub(in crate::canvas) fn pending_move(&self, id: &str) -> Option<&Value> {
        self.pending_commands().flat_map(Command::moves).find(|patch| key(patch) == id)
    }

    pub(in crate::canvas) fn pending_membership(&self) -> HashMap<&str, &str> {
        self.pending_commands().rev().flat_map(Command::moves).filter_map(|patch| Some((key(patch), patch["frame"].as_str()?))).collect()
    }

    // 队列中的画框拖动包含完整几何信息，锁定和折叠状态沿用已确认的画框
    pub(in crate::canvas) fn current_frame<'a>(&self, frame: &'a Value) -> Cow<'a, Value> {
        let patch = self
            .pending_commands()
            .filter(|cmd| matches!(cmd.guard.as_deref(), Some(Guard::FrameDrag(_) | Guard::Cover { .. })))
            .flat_map(|cmd| array(&cmd.body["frames"]))
            .find(|patch| key(patch) == key(frame));
        let Some(patch) = patch else { return Cow::Borrowed(frame) };
        let mut next = frame.clone();
        for field in ["x", "y", "w", "h"] {
            next[field] = patch[field].clone();
        }
        Cow::Owned(next)
    }

    pub(in crate::canvas) fn apply_pending_moves(&mut self) {
        let commands = self.active_write.as_deref().into_iter().chain(self.writes.iter().filter_map(Queued::command));
        for patch in commands.flat_map(Command::moves) {
            if layout::positioned(patch)
                && let Some(rect) = self.boxes.get_mut(key(patch))
            {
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
        let mut frames: HashSet<_> = command.moved_frames().map(str::to_owned).collect();
        self.writes.retain(|entry| {
            let Some(pending) = entry.command() else { return false };
            if pending.moves().iter().any(|n| affected.contains(key(n)))
                || (pending.move_attempt.is_some() && array(&pending.body["frames"]).iter().any(|f| frames.contains(key(f))))
            {
                affected.extend(pending.moves().iter().map(|n| key(n).to_owned()));
                frames.extend(pending.moved_frames().map(str::to_owned));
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
