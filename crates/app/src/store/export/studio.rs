//! 专业剪辑按当前序列渲染，登记和画布发布共用现有成片流程

use super::*;
use shotpoet_engine::studio::Publication;
use std::sync::atomic::{AtomicBool, Ordering};

impl AppStore {
    pub(crate) fn publish_studio(&mut self, edit: String, mut snapshot: Publication, cx: &mut Context<Self>) {
        let Some(board) = self.board.as_ref() else { return };
        let (w, h) = snapshot.size;
        let resolution = match w.min(h) {
            0..=720 => "720p",
            721..=1080 => "1080p",
            1081..=1440 => "2K",
            _ => "4K",
        };
        let request = ExportRequest {
            edit,
            project: board.project.name.clone(),
            timeline: std::mem::take(&mut snapshot.timeline),
            resolution: resolution.into(),
            ratio: f64::from(w) / f64::from(h),
            fps: snapshot.fps,
            normalize: false,
        };
        self.begin_export(request, Some(snapshot), cx);
    }
}

pub(super) async fn render(context: &Pipeline, request: &ExportRequest, snapshot: Publication, shared: &Shared) -> Result<Film, Failure> {
    let failed = || Failure::Message(t("agent.editing.exportFailed"));
    let resolution = Resolution::parse(&request.resolution).ok_or_else(failed)?;
    let bitrate = export_bitrate(resolution, snapshot.seconds, context.destination.is_some() || context.canvas)
        .ok_or_else(|| Failure::Message(t_with("agent.editing.exportTooLong", &[("resolution", request.resolution.clone())])))?;
    let (width, height) = shotpoet_exporter::frame_size(request.ratio, resolution);
    let film = Film {
        path: output_path(context)?,
        width,
        height,
        resolution: request.resolution.clone(),
        fps: request.fps,
        normalize: false,
        keep: false,
        saved: false,
        marked: false,
    };
    let output = film.path.clone();
    let progress = shared.clone();
    let stop = Arc::new(AtomicBool::new(context.cancel.is_cancelled()));
    let flag = stop.clone();
    set(shared, ExportPhase::Rendering(0.));
    let mut task = tokio::task::spawn_blocking(move || {
        snapshot.render(&output, (width, height), bitrate, &flag, |part| {
            set(&progress, ExportPhase::Rendering(part));
        })
    });
    let result = tokio::select! {
        res=&mut task=>res,
        _=context.cancel.cancelled()=>{
            stop.store(true,Ordering::Release);
            let _=task.await;
            return Err(Failure::Cancelled);
        }
    };
    if context.cancel.is_cancelled() {
        return Err(Failure::Cancelled);
    }
    result.map_err(|_| failed())?.map_err(Failure::Message)?;
    Ok(film)
}
