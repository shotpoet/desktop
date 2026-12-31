//! `shotpoet.com` 的成片标识：上传到站点的成片由站点标识，存在本机的一份由客户端补上

use super::{
    Board, ExportPhase, ExportRequest, Failure, Film, PathBuf, Pipeline, Resolution, Shared, client_key, material_of, media_output, set,
};
use crate::i18n::t;
use shotpoet_editor::{Item, Timeline, TrackKind};

/// 片段的素材是否由 AI 生成，没有文件或已删除的素材不算
fn generated(board: &Board, item: &Item) -> bool {
    if material_of(board, item).is_none() {
        return false;
    }

    if let Some(key) = item.media.as_deref() {
        return board.shots.iter().flat_map(|shot| &shot.media).find(|media| media.key == key).is_some_and(|media| {
            media.generation.as_deref().is_some_and(|key| !key.is_empty())
                || media_output(board, media).is_some_and(|output| output.ai_generated)
        });
    }

    let upload = board.uploads.iter().find(|upload| Some(&upload.output.id) == item.upload.as_ref());

    upload.is_none_or(|upload| upload.output.ai_generated)
}

/// 时间线上看得到或听得到的内容是否含有 AI 生成的素材或文字
pub fn has_generated(board: &Board, timeline: &Timeline) -> bool {
    timeline.tracks.iter().filter(|track| track.hidden != Some(true)).any(|track| match track.kind {
        TrackKind::Text => {
            track.items.iter().any(|item| item.ai_generated == Some(true) && item.text.as_deref().is_some_and(|text| !text.is_empty()))
        }
        TrackKind::Audio => track.muted != Some(true) && track.items.iter().any(|item| item.muted != Some(true) && generated(board, item)),
        _ => track.items.iter().any(|item| generated(board, item)),
    })
}

/// 把成片换成带标识的一份，已经换过时不再处理
pub(super) async fn apply(context: &Pipeline, request: &ExportRequest, shared: &Shared, film: &mut Film) -> Result<(), Failure> {
    if let Some(copy) = copy(context, request, shared, film).await? {
        std::fs::rename(copy, &film.path).map_err(|_| Failure::Message(t("agent.editing.exportWriteFailed")))?;
        film.marked = true;
    }

    Ok(())
}

/// 另存一份带标识的副本并返回它的位置，成片保持原样；不需要标识时返回 `None`
pub(super) async fn copy(context: &Pipeline, request: &ExportRequest, shared: &Shared, film: &Film) -> Result<Option<PathBuf>, Failure> {
    if !context.generated || film.marked {
        return Ok(None);
    }

    let resolution = Resolution::parse(&request.resolution).unwrap_or(Resolution::P1080);
    let output = film.path.with_extension("marked.mp4");
    let (input, target) = (film.path.clone(), output.clone());
    let (fps, progress, cancel) = (request.fps, shared.clone(), context.cancel.clone());

    set(shared, ExportPhase::Rendering(0.0));

    tokio::task::spawn_blocking(move || {
        shotpoet_exporter::mark_generated(
            &input,
            &target,
            &client_key(),
            resolution,
            fps,
            move |state| set(&progress, ExportPhase::Rendering(state.fraction())),
            &cancel,
        )
    })
    .await
    .map_err(|_| Failure::Message(t("agent.editing.exportFailed")))?
    .map_err(Failure::from)?;

    Ok(Some(output))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn check(tracks: Value) -> bool {
        let file = |id: &str| json!({ "id": id, "kind": "video", "status": "succeeded", "file": "/api/files/a.mp4" });
        let board = serde_json::from_value(json!({
            "project": { "key": "p" },
            "uploads": [
                { "output": file("plain") },
                { "output": file("unknown"), "aiGenerated": null },
                { "output": file("film"), "aiGenerated": true },
            ],
            "generations": [{ "key": "g", "outputs": [file("made")] }],
            "shots": [{ "key": "s", "media": [{ "key": "m", "status": "ready", "generation": "g", "output": 0 }] }],
        }))
        .unwrap();

        has_generated(&board, &serde_json::from_value(json!({ "tracks": tracks })).unwrap())
    }

    fn track(kind: &str, item: Value) -> Value {
        let mut item = item;
        item["key"] = json!("i");
        json!({ "key": "t", "kind": kind, "items": [item] })
    }

    #[test]
    fn only_audible_and_visible_generated_content_counts() {
        for id in ["plain", "unknown", "gone"] {
            assert!(!check(json!([track("video", json!({ "upload": id }))])), "{id}");
        }
        assert!(check(json!([track("video", json!({ "upload": "film" }))])));
        assert!(check(json!([track("video", json!({ "upload": "made" }))])));
        assert!(check(json!([track("video", json!({ "media": "m" }))])));

        let mut hidden = track("video", json!({ "media": "m" }));
        hidden["hidden"] = json!(true);
        assert!(!check(json!([hidden])));

        let mut muted = track("audio", json!({ "upload": "film" }));
        assert!(check(json!([muted])));
        muted["muted"] = json!(true);
        assert!(!check(json!([muted])));
        assert!(!check(json!([track("audio", json!({ "upload": "film", "muted": true }))])));

        assert!(check(json!([track("text", json!({ "text": "a", "aiGenerated": true }))])));
        assert!(!check(json!([track("text", json!({ "text": "", "aiGenerated": true }))])));
        assert!(!check(json!([track("text", json!({ "text": "a" }))])));
    }
}
