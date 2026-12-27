//! 故事板发送到项目关联的画布，预检所选段落、采用的媒体及参考资产

use super::*;
use shotpoet_core::agent::{Asset, Shot};

#[derive(PartialEq)]
struct Segment {
    shot: Shot,
    episode: i64,
    ratio: Option<String>,
    resolution: Option<String>,
}

#[derive(PartialEq)]
struct Transfer {
    project: String,
    name: String,
    style: String,
    ratio: String,
    resolution: String,
    video: String,
    image: String,
    locked: bool,
    segments: Vec<Segment>,
    assets: Vec<Asset>,
}

impl Transfer {
    /// 仅比较本次发送采用的版本，工作台中其他段落的更新不影响发送
    fn read(board: &Board, keys: &[String]) -> Option<Self> {
        let project = &board.project;
        let mut segments = Vec::with_capacity(keys.len());
        let mut references = HashSet::new();
        for key in keys {
            let mut shot = board.shots.iter().find(|shot| shot.key == *key)?.clone();
            let episode = board.episodes.iter().find(|episode| episode.key == shot.episode)?;
            references.extend(shot.assets.iter().cloned());
            references.extend(logic::mentioned_assets(&shot.prompt));
            shot.media.retain(|media| media.adopted);
            shot.video_failure = None;
            segments.push(Segment { shot, episode: episode.number, ratio: episode.ratio.clone(), resolution: episode.resolution.clone() });
        }
        let mut assets: Vec<_> =
            board.assets.iter().filter(|a| references.contains(&a.key) || references.contains(&a.name)).cloned().collect();
        for asset in &mut assets {
            asset.versions.retain(|version| version.number == asset.current);
        }
        assets.sort_by(|a, b| a.key.cmp(&b.key));
        Some(Self {
            project: project.key.clone(),
            name: project.name.clone(),
            style: project.style.clone(),
            ratio: project.ratio.clone(),
            resolution: project.resolution.clone(),
            video: project.video_model.clone(),
            image: project.image_model.clone(),
            locked: project.segment_locked,
            segments,
            assets,
        })
    }
}

impl AppStore {
    /// 从已勾选段落发送时包含所有勾选的段落，其他入口只发送当前段落
    pub fn send_to_canvas(
        &mut self,
        shot: &str,
        saved: impl Fn(&Shot, &App) -> bool + 'static,
        done: impl FnOnce(OpenCanvas, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(board) = &self.board else { return };
        let project = board.project.key.clone();
        let keys = self.selection.shots(shot);
        if !self.agent_available()
            || self.project.as_ref() != Some(&project)
            || keys.iter().any(|key| self.storyboard.sending_to_canvas.contains(key))
        {
            return;
        }
        if self.selection.changed && self.selection.contains(&format!("shot:{shot}")) {
            return self.sb_toast(t("agentSelection.removed"), cx);
        }
        let Some(snapshot) = Transfer::read(board, &keys) else {
            return self.sb_toast(t("agentSelection.changed"), cx);
        };
        let shot = shot.to_owned();
        let navigation = self.start.navigation;
        let role = self.account.workspace.as_ref().map(|team| team.role.clone());
        let active = move |store: &AppStore| {
            store.agent_available()
                && store.start.navigation == navigation
                && store.account.workspace.as_ref().map(|team| &team.role) == role.as_ref()
                && store.project.as_ref() == Some(&project)
        };
        self.storyboard.sending_to_canvas.extend(keys.iter().cloned());
        cx.notify();

        let client = self.client.clone();
        let target = snapshot.project.clone();
        cx.spawn(async move |this, cx| {
            let reader = client.clone();
            let remote = shotpoet_core::spawn(async move { reader.workspace(&target).await }).await;
            let prepare = this.update(cx, |store, cx| {
                let issue = match remote {
                    _ if !active(store) => None,
                    Ok(Ok(board)) => {
                        if store.selection.shots(&shot) == keys
                            && snapshot.segments.iter().all(|segment| saved(&segment.shot, cx))
                            && store.board.as_ref().and_then(|board| Transfer::read(board, &keys)).as_ref() == Some(&snapshot)
                            && Transfer::read(&board, &keys).as_ref() == Some(&snapshot)
                        {
                            return true;
                        }
                        store.check_board(cx);
                        Some(t("agentSelection.changed"))
                    }
                    Ok(Err(error)) => Some(store.transfer_error(&error, cx)),
                    Err(_) => Some(t("agent.storyboard.sendToCanvasFailed")),
                };
                store.release_transfer(&keys, cx);
                if let Some(issue) = issue {
                    store.sb_toast(issue, cx);
                }
                false
            });
            if !matches!(prepare, Ok(true)) {
                return;
            }
            let outgoing = keys.clone();
            let result = shotpoet_core::spawn(async move { client.send_segments_to_canvas(&snapshot.project, &outgoing).await }).await;
            let _ = this.update(cx, |store, cx| {
                store.release_transfer(&keys, cx);
                if !active(store) {
                    return;
                }
                let sent = match result {
                    Ok(Ok(sent)) => sent,
                    Ok(Err(error)) => {
                        let message = store.transfer_error(&error, cx);
                        return store.sb_toast(message, cx);
                    }
                    Err(_) => return store.sb_toast(t("agent.storyboard.sendToCanvasFailed"), cx),
                };
                let Some(target) = OpenCanvas::new(sent.project.slug, sent.nodes) else {
                    return store.sb_toast(t("agent.storyboard.sendToCanvasFailed"), cx);
                };
                let label = if sent.created > 0 { "agent.storyboard.sentToCanvas" } else { "canvas.alreadyAdded" };
                let message = t_with(label, &[("name", sent.project.name), ("count", sent.created.to_string())]);
                crate::ui::toast::show(cx, message, true);
                cx.defer(move |cx| done(target, cx));
            });
        })
        .detach();
    }

    fn release_transfer(&mut self, keys: &[String], cx: &mut Context<Self>) {
        for key in keys {
            self.storyboard.sending_to_canvas.remove(key);
        }
        cx.notify();
    }

    fn transfer_error(&mut self, error: &Error, cx: &mut Context<Self>) -> String {
        match error {
            Error::Unauthorized => cx.emit(SessionExpired),
            Error::Status { status: 403 | 404, .. } => self.recheck_agent_access(cx),
            _ => {}
        }
        failure_text(error, &t("agent.storyboard.sendToCanvasFailed"))
    }
}
