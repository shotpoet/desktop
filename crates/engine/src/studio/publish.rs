//! 用原生工程的当前序列生成成片，素材来源只用于项目登记

use std::{
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

use concat_host::{export::ExportSpec, export_apart};
use shotpoet_editor::Timeline;

use super::Editor;

pub struct Publication {
    order: export_apart::Order,
    pub timeline: Timeline,
    pub size: (u32, u32),
    pub fps: u32,
    pub seconds: f64,
}

impl Publication {
    pub fn capture(editor: &Editor, folder: &Path, root: PathBuf) -> Result<Self, String> {
        let doc = editor.snapshot().ok_or("Missing project")?;
        let sequence = doc.view.showing.ok_or("Missing timeline")?;
        let frame = &doc.sequences.get(sequence).ok_or("Missing sequence")?.frame;
        let timeline = super::sources::report(&doc, folder, sequence)?;
        let seconds = doc
            .lanes
            .index()
            .of(sequence)
            .flat_map(|(lane, _)| doc.items.index().on_lane(lane))
            .map(|(_, _, end)| end.display_seconds())
            .fold(0., f64::max);
        let size = (frame.width.get(), frame.height.get());
        let rate = frame.rate.num() as f64 / frame.rate.den() as f64;
        let fps =
            [24u32, 25, 30, 60].into_iter().min_by(|a, b| (*a as f64 - rate).abs().total_cmp(&(*b as f64 - rate).abs())).unwrap_or(30);
        let spec = ExportSpec {
            crf: 20,
            preset: "veryfast".to_owned(),
            codec: concat_media::VideoCodec::H264,
            rate_mode: concat_media::RateMode::Average,
            ..Default::default()
        };
        let mut order = export_apart::Order::new(&doc, folder.to_owned(), &spec, size.0, size.1, i64::from(fps), 1);
        order.app_root = Some(root);
        Ok(Self { order, timeline, size, fps, seconds })
    }

    pub fn render(
        mut self,
        path: &Path,
        size: (u32, u32),
        bitrate: u64,
        cancel: &AtomicBool,
        mut progress: impl FnMut(f64),
    ) -> Result<(), String> {
        self.order.width = size.0;
        self.order.height = size.1;
        self.order.output = path.to_str().ok_or("Invalid export path")?.to_owned();
        self.order.bitrate_kbps = (bitrate / 1000) as u32;
        let mut report = |step: concat_host::export::Progress| {
            if step.total > 0 {
                progress((step.frame as f64 / step.total as f64).clamp(0., 1.));
            }
        };
        let result = std::env::current_exe()
            .ok()
            .and_then(|exe| export_apart::run(&exe, &self.order, cancel, &mut report))
            .unwrap_or_else(|| export_apart::run_here(&self.order, cancel, &mut report));
        result.map(|_| ()).map_err(|error| error.to_string())
    }
}
