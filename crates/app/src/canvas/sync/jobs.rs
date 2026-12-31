//! 反推、改写、写代码和拆解在写入队列之外等待结果。队列按顺序核对内容并发出请求，随后继续保存其他改动

use super::*;
use std::time::Instant;

/// 关闭画布前为刚发出的请求保留的时间
const SENDING: Duration = Duration::from_secs(1);
/// 回执丢失后重新读取画布的间隔
const RECHECK: Duration = Duration::from_secs(5);
/// 回执丢失后等待结果出现在画布上的最长时间，从发出请求算起
const LIMIT: Duration = Duration::from_secs(360);

#[derive(Clone, Copy, PartialEq, Debug)]
pub(in crate::canvas) enum Work {
    Describe,
    Write,
    Motion,
    Breakdown,
}

impl Work {
    fn running(self, video: bool) -> &'static str {
        match self {
            Self::Describe => "canvas.text.describing",
            Self::Write => "canvas.text.writing",
            Self::Motion => "canvasMotion.writing",
            Self::Breakdown if video => "canvas.script.watching",
            Self::Breakdown => "canvas.script.running",
        }
    }

    fn failed(self, video: bool) -> &'static str {
        match self {
            Self::Describe => "canvas.text.describeFailed",
            Self::Write => "canvas.text.writeFailed",
            Self::Motion => "canvasMotion.writeFailed",
            Self::Breakdown if video => "canvas.script.watchFailed",
            Self::Breakdown => "canvas.script.failed",
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    /// 刚交给网络发送
    Sending,
    /// 等待回执
    Waiting,
    /// 回执丢失，站点可能仍在处理
    Unconfirmed,
    /// 站点找不到节点，等下一次读取核对
    Missing,
}

pub(in crate::canvas) struct Job {
    work: Work,
    stage: Stage,
    since: Instant,
    started: Value,
    request: Value,
}

#[derive(PartialEq, Debug)]
enum Verdict {
    Waiting,
    Finished,
    Failed,
    Unconfirmed,
}

impl Job {
    fn verdict(&self, node: Option<&Value>, elapsed: Duration) -> Verdict {
        let Some(node) = node else { return Verdict::Finished };
        match self.stage {
            Stage::Sending | Stage::Waiting => Verdict::Waiting,
            Stage::Missing => Verdict::Failed,
            Stage::Unconfirmed if node["output"].is_string() && node["output"] != self.started["output"] => Verdict::Finished,
            Stage::Unconfirmed if elapsed < LIMIT => Verdict::Waiting,
            Stage::Unconfirmed => Verdict::Unconfirmed,
        }
    }
}

/// 站点可能已经收到请求并继续处理
fn unconfirmed(error: &Error) -> bool {
    match error {
        Error::Network(error) => !error.is_connect(),
        Error::Decode(_) => true,
        Error::Status { status: 500, message } => message.is_empty(),
        Error::Status { status, .. } => matches!(status, 408 | 502 | 504..=599),
        _ => false,
    }
}

/// 模型只改写内容和版本，等待期间的移动、改名和归框保持不变
pub(super) fn merge(node: &mut Value, reply: &Value) {
    let Some(fields) = node.as_object_mut() else { return };
    for field in ["text", "script", "broken", "output", "versions"] {
        match reply.get(field) {
            Some(value) => fields.insert(field.to_owned(), value.clone()),
            None => fields.remove(field),
        };
    }
}

impl Command {
    pub(super) fn model_work(&self) -> Option<(&str, Work)> {
        if self.method != Method::POST {
            return None;
        }
        let (id, action) = self.path.strip_prefix("/api/canvas/nodes/")?.split_once('/')?;
        let work = match action {
            "describe" => Work::Describe,
            "write" => Work::Write,
            "motion" => Work::Motion,
            "breakdown" => Work::Breakdown,
            _ => return None,
        };
        Some((id, work))
    }
}

impl Canvas {
    /// 模型正在处理的节点，包括还在队列中等待发出的请求
    fn work(&self, id: &str) -> Option<Work> {
        self.jobs.get(id).map(|job| job.work).or_else(|| {
            self.active_write
                .as_deref()
                .into_iter()
                .chain(self.writes.iter().filter_map(Queued::command))
                .filter_map(Command::model_work)
                .find_map(|(node, work)| (node == id).then_some(work))
        })
    }

    pub(in crate::canvas) fn working(&self, id: &str) -> bool {
        self.work(id).is_some()
    }

    pub(in crate::canvas) fn work_label(&self, node: &Value) -> Option<&'static str> {
        self.work(key(node)).map(|work| work.running(self.script_video(node)))
    }

    /// 站点收到请求后，关闭画布不影响处理和保存
    pub(in crate::canvas) fn sending_work(&self) -> bool {
        self.jobs.values().any(|job| job.stage == Stage::Sending)
    }

    pub(super) fn start_job(&mut self, command: &Command, cx: &mut Context<Self>) {
        let Some((id, work)) = command.model_work() else { return };
        let Some(node) = self.node(id).cloned() else { return };
        let id = id.to_owned();
        self.jobs
            .insert(id.clone(), Job { work, stage: Stage::Sending, since: Instant::now(), started: node, request: command.body.clone() });
        cx.notify();
        let epoch = self.access_epoch;
        let client = self.client(cx);
        let (window, path, body) = (self.client_key.clone(), command.path.clone(), command.body.clone());
        let sent = id.clone();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SENDING).await;
            let _ = this.update(cx, |this, cx| {
                if epoch != this.access_epoch {
                    return;
                }
                if let Some(job) = this.jobs.get_mut(&sent).filter(|job| job.stage == Stage::Sending) {
                    job.stage = Stage::Waiting;
                }
                if this.closing {
                    this.run_next(cx);
                }
            });
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.canvas_write(&window, Method::POST, &path, &body).await })
                .await
                .unwrap_or_else(|_| Err(Error::Server(String::new())));
            let _ = this.update(cx, |this, cx| {
                if epoch == this.access_epoch && !this.denied {
                    this.job_replied(&id, result, cx);
                }
            });
        })
        .detach();
    }

    fn job_replied(&mut self, id: &str, result: Result<(u16, Value), Error>, cx: &mut Context<Self>) {
        let Some(mut job) = self.jobs.remove(id) else { return };
        cx.notify();
        // 在这之前发出的读取可能不含模型写入的内容
        self.revision += 1;
        match result {
            Ok((_, reply)) if key(&reply) == id => {
                let endpoint = self.endpoint("nodes");
                if let Some(node) = self.nodes.iter_mut().find(|node| key(node) == id) {
                    // 新版本可能已随画布同步先到
                    let before = if node["output"] == reply["output"] { std::mem::take(&mut job.started) } else { node.clone() };
                    merge(node, &reply);
                    if let Some(undo) = written::undo(&before, node, endpoint) {
                        document::push_history(&mut self.undo, undo);
                        self.redo.clear();
                    }
                    self.relayout();
                    self.grow_frames(cx);
                }
                self.job_finished(id, &job, cx);
                self.refresh(cx);
            }
            Err(Error::Unauthorized) => self.store.update(cx, |_, cx| cx.emit(SessionExpired)),
            Err(Error::Status { status: 404, .. }) => {
                job.stage = Stage::Missing;
                self.jobs.insert(id.to_owned(), job);
                self.refresh(cx);
            }
            Err(err) if !unconfirmed(&err) => {
                if let Some(node) = self.node(id) {
                    let message = match &err {
                        Error::Status { status: 409, .. } => t("canvas.history.changed"),
                        Error::Status { status: 400..=499, message }
                        | Error::RateLimited { message, .. }
                        | Error::PaymentRequired { message }
                            if !message.is_empty() =>
                        {
                            translate_server(message)
                        }
                        Error::WorkspaceGone => translate_server(&err.to_string()),
                        _ => t(job.work.failed(self.script_video(node))),
                    };
                    toast::error(cx, message);
                }
                self.load(matches!(err, Error::WorkspaceGone | Error::Status { status: 403 | 409, .. }), cx);
            }
            // 不重发请求，等结果随画布同步出现
            Ok(_) | Err(_) => {
                job.stage = Stage::Unconfirmed;
                self.jobs.insert(id.to_owned(), job);
                self.refresh(cx);
                self.recheck_job(id.to_owned(), cx);
            }
        }
    }

    fn job_finished(&mut self, id: &str, job: &Job, cx: &mut Context<Self>) {
        if job.work == Work::Motion {
            self.motion_written(id, &job.request, cx);
        }
        if job.request["dialogue"] == true {
            self.store.update(cx, |store, cx| store.load_profile(cx));
        }
    }

    fn recheck_job(&mut self, id: String, cx: &mut Context<Self>) {
        let epoch = self.access_epoch;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(RECHECK).await;
                let waiting = this.update(cx, |this, cx| {
                    let waiting = epoch == this.access_epoch && this.jobs.get(&id).is_some_and(|job| job.stage == Stage::Unconfirmed);
                    // 断线后由画布自身的重试恢复读取
                    if waiting && !this.failed && !this.closing {
                        this.refresh(cx);
                    }
                    waiting
                });
                if !matches!(waiting, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// 按刚读到的画布核对没有回执的请求
    pub(super) fn settle_jobs(&mut self, cx: &mut Context<Self>) {
        let waiting: Vec<_> = self
            .jobs
            .iter()
            .filter(|(_, job)| matches!(job.stage, Stage::Unconfirmed | Stage::Missing))
            .map(|(id, _)| id.clone())
            .collect();
        for id in waiting {
            let node = self.node(&id);
            let video = node.is_some_and(|node| self.script_video(node));
            let verdict = self.jobs[&id].verdict(node, self.jobs[&id].since.elapsed());
            if verdict == Verdict::Waiting {
                continue;
            }
            let Some(job) = self.jobs.remove(&id) else { continue };
            match verdict {
                Verdict::Failed => toast::error(cx, t(job.work.failed(video))),
                Verdict::Unconfirmed => toast::error(cx, t("canvasCollab.resultUnconfirmed")),
                _ => self.job_finished(&id, &job, cx),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    fn job(stage: Stage) -> Job {
        Job { work: Work::Write, stage, since: Instant::now(), started: json!({"key":"a","text":"old","output":"v1"}), request: json!({}) }
    }

    #[test]
    fn result_keeps_changes_made_while_waiting() {
        let mut node = json!({"key":"a","kind":"script","name":"new name","x":40,"frame":"f","text":"story","output":"v1"});
        let reply = json!({"key":"a","kind":"script","name":"","x":0,"text":"team story","script":{"shots":[]},"broken":"story",
            "output":"v2","versions":["v1","v2"]});
        merge(&mut node, &reply);
        assert_eq!(
            node,
            json!({"key":"a","kind":"script","name":"new name","x":40,"frame":"f","text":"team story","script":{"shots":[]},
                "broken":"story","output":"v2","versions":["v1","v2"]})
        );
    }

    #[test]
    fn lost_replies_wait_for_the_canvas_instead_of_failing() {
        let (old, new) = (json!({"key":"a","output":"v1"}), json!({"key":"a","output":"v2"}));
        let soon = Duration::from_secs(5);
        let lost = job(Stage::Unconfirmed);
        assert_eq!(lost.verdict(Some(&old), soon), Verdict::Waiting);
        assert_eq!(lost.verdict(Some(&new), soon), Verdict::Finished);
        assert_eq!(lost.verdict(None, soon), Verdict::Finished);
        assert_eq!(lost.verdict(Some(&old), LIMIT), Verdict::Unconfirmed);
        // 队友移出节点时不提示失败，节点仍在时才提示
        assert_eq!(job(Stage::Missing).verdict(None, soon), Verdict::Finished);
        assert_eq!(job(Stage::Missing).verdict(Some(&old), soon), Verdict::Failed);

        let status = |status, message: &str| Error::Status { status, message: message.into() };
        assert!(unconfirmed(&status(504, "Gateway Timeout")) && unconfirmed(&status(500, "")));
        assert!(!unconfirmed(&status(500, "Internal Server Error")) && !unconfirmed(&status(503, "Service Unavailable")));
    }
}
