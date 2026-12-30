//! 下载剧本：导出为 Markdown，正文之后依次为世界观、分场剧本与故事板段落

use shotpoet_core::agent::{Asset, Shot, Workspace};

use super::storyboard::{duration_label, episode_tag, prompt_text, segment_label, sorted_storyboard};

/// 下载的文件名：项目名去掉不能用于文件名的字符，没有名称时为 `script`
pub fn file_name(project: &str) -> String {
    let cleaned: String = project.chars().map(|c| if "\\/:*?\"<>|".contains(c) { '-' } else { c }).collect();
    let cleaned = cleaned.trim();

    format!("{}.md", if cleaned.is_empty() { "script" } else { cleaned })
}

/// 对话里的剧本卡优先取故事，没有总览时显示有分场剧本的最后一集
pub(crate) fn preview_body(board: &Workspace) -> String {
    if let Some(script) = &board.script {
        if !script.body.trim().is_empty() {
            return script.body.clone();
        }
        if !script.worldview.trim().is_empty() {
            return format!("# {}\n\n{}", board.project.name, script.worldview);
        }
    }
    let Some(episode) = board.episodes.iter().filter(|item| !item.screenplay.trim().is_empty()).max_by_key(|item| item.number) else {
        return String::new();
    };
    if episode.screenplay.trim_start().starts_with("# ") {
        return episode.screenplay.trim_start().to_owned();
    }
    format!("# {}\n\n{}", super::screen::heading(episode), episode.screenplay)
}

pub(crate) fn append_screenplays(lines: &mut Vec<String>, board: &Workspace) {
    let mut episodes = board.episodes.iter().filter(|episode| !episode.screenplay.trim().is_empty()).collect::<Vec<_>>();
    episodes.sort_by_key(|ep| ep.number);
    for episode in episodes {
        lines.push(String::new());
        lines.push(format!("## Screenplay · {}", super::screen::heading(episode)));
        lines.push(String::new());
        lines.push(episode.screenplay.trim().to_owned());
    }
}

pub fn markdown(board: &Workspace) -> String {
    let script = board.script.clone().unwrap_or_default();
    let body = script.body.trim();
    let mut lines = vec![if body.is_empty() { format!("# {}", board.project.name) } else { body.to_owned() }];
    let worldview = script.worldview.trim();

    if !worldview.is_empty() {
        lines.push(String::new());
        lines.push(if worldview.starts_with('#') { worldview.to_owned() } else { format!("# Worldview\n\n{worldview}") });
    }

    append_screenplays(&mut lines, board);

    for (episode, segments) in sorted_storyboard(&board.episodes, &board.shots) {
        let title = if episode.title.is_empty() { String::new() } else { format!(" · {}", episode.title) };

        lines.push(String::new());
        lines.push(format!("## Storyboard · {}{title}", episode_tag(episode.number)));

        for shot in segments {
            lines.push(String::new());
            let scene = if shot.scene.is_empty() { String::new() } else { format!(" · {}", shot.scene) };
            lines.push(format!("### {}{scene} · {}", segment_label(shot.number), duration_label(shot.seconds)));
            lines.push(String::new());
            lines.push(prompt_text(&shot.prompt, &board.assets).trim().to_owned());

            let references = reference_names(shot, &board.assets);

            if !references.is_empty() {
                lines.push(String::new());
                lines.push(format!("References: {}", references.join(", ")));
            }
        }
    }

    format!("{}\n", lines.join("\n"))
}

pub fn reference_names(shot: &Shot, assets: &[Asset]) -> Vec<String> {
    shot.assets.iter().filter_map(|key| assets.iter().find(|asset| &asset.key == key).map(|asset| asset.name.clone())).collect()
}
