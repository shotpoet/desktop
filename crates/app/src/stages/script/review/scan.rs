//! 分场剧本的问题按出现次序排列，同一段落的说明合并在左侧标点

use std::collections::{HashMap, HashSet};

use shotpoet_core::agent::Workspace;

use super::super::doc::{Doc, Kind, Pos};
use super::super::screenplay::{Analysis, Parsed, parse, units};
use super::diff::Changes;
use crate::i18n::{t, t_with};

#[derive(Clone)]
pub(in crate::stages::script) struct Issue {
    pub at: Pos,
    pub message: String,
    pub quote: String,
}

pub(in crate::stages::script) struct Scene {
    pub seconds: f64,
    pub segments: usize,
    pub first: Option<String>,
    pub duration: f64,
    pub stale: bool,
}

#[derive(Default)]
pub(in crate::stages::script) struct Scan {
    pub changes: Changes,
    pub issues: Vec<Issue>,
    pub dots: HashMap<usize, Vec<usize>>,
    pub uncovered: HashSet<usize>,
    pub scenes: HashMap<usize, Scene>,
}

fn scene_id(text: &str) -> &str {
    let text = text.trim();
    let upper = text.to_ascii_uppercase();
    if ["INT.", "EXT.", "INT/EXT.", "I/E.", "内景", "外景", "内外景"].iter().any(|label| upper.starts_with(label)) {
        return text;
    }
    text.split(|ch: char| ch.is_whitespace() || ch == '·').find(|part| !part.is_empty()).unwrap_or_default()
}

fn comparable(text: &str) -> String {
    text.chars().filter(|ch| !ch.is_whitespace() && !"“”\"「」『』'‘’，,。.！!？?、；;：:…—-".contains(*ch)).collect()
}

fn quoted(text: &str) -> bool {
    text.contains(['“', '「', '『'])
        || text.split_once('"').and_then(|(_, tail)| tail.split_once('"')).is_some_and(|(line, _)| !line.is_empty())
}

impl Scan {
    fn issue(&mut self, at: Pos, message: String, text: &str) {
        self.dots.entry(at.block).or_default().push(self.issues.len());
        self.issues.push(Issue { at, message, quote: text.into() });
    }

    pub(super) fn screenplay(&mut self, doc: &Doc, board: &Workspace, episode: &str, analysis: &Analysis) {
        let characters = board
            .assets
            .iter()
            .filter(|asset| asset.kind == "character" && !asset.name.trim().is_empty())
            .map(|asset| asset.name.trim().to_lowercase())
            .collect::<HashSet<_>>();
        let shots = board.shots.iter().filter(|shot| shot.episode == episode && shot.status != "skipped").collect::<Vec<_>>();
        let prompts = shots.iter().map(|shot| comparable(&shot.prompt)).collect::<Vec<_>>();
        let mut seen = HashSet::new();
        let mut scene: Option<(Pos, String, bool)> = None;
        let mut preamble = false;
        let mut run = 0usize;
        let close = |scan: &mut Self, scene: Option<(Pos, String, bool)>| {
            if let Some((at, title, false)) = scene {
                scan.issue(at, t("agent.script.issues.noAction"), &title);
            }
        };
        for (block, part) in doc.blocks.iter().enumerate() {
            let raw = part.string();
            let at = Pos { block, off: 0 };
            if let Kind::Heading(level) = part.kind {
                run = 0;
                if level == 1 {
                    continue;
                }
                close(self, scene.take());
                let text = raw.trim();
                let id = scene_id(text);
                let key = id.to_uppercase();
                if !id.is_empty() && !seen.insert(key.clone()) {
                    self.issue(at, t_with("agent.script.issues.duplicate", &[("scene", id.to_owned())]), text);
                }
                let seconds = analysis.scenes.get(self.scenes.len()).map_or(0., |scene| scene.seconds);
                let segments = shots.iter().filter(|shot| !key.is_empty() && shot.scene.to_uppercase() == key).collect::<Vec<_>>();
                self.scenes.insert(
                    block,
                    Scene {
                        seconds,
                        segments: segments.len(),
                        first: segments.first().map(|shot| shot.key.clone()),
                        duration: segments.iter().map(|shot| shot.seconds).sum(),
                        stale: segments.iter().any(|shot| shot.scene_stale),
                    },
                );
                scene = Some((at, text.into(), false));
                continue;
            }
            if !matches!(part.kind, Kind::Paragraph) || part.item.is_some() || part.quote {
                run = 0;
                continue;
            }
            let mut offset = 0;
            for row in raw.split('\n') {
                let at = Pos { block, off: offset };
                offset += row.chars().count() + 1;
                let text = row.trim();
                if text.is_empty() {
                    continue;
                }
                if scene.is_none() && !preamble {
                    preamble = true;
                    self.issue(at, t("agent.script.issues.preamble"), text);
                }
                match parse(text) {
                    Parsed::Other => run = 0,
                    Parsed::Action => {
                        run = 0;
                        if let Some((_, _, action)) = &mut scene {
                            *action = true;
                        }
                        if quoted(text) {
                            self.issue(at, t("agent.script.issues.quoted"), text);
                        }
                    }
                    Parsed::Dialogue(line) => {
                        let previous = self.issues.len();
                        let (cjk, words) = units(&line.text);
                        if cjk > 35 || words > 25 {
                            self.issue(at, t("agent.script.issues.longLine"), text);
                        }
                        if !line.name.is_empty() && !characters.is_empty() && !characters.contains(&line.name.to_lowercase()) {
                            self.issue(at, t_with("agent.script.issues.speaker", &[("name", line.name)]), text);
                        }
                        run += 1;
                        if run == 5 {
                            self.issue(at, t_with("agent.script.issues.run", &[("count", "4".into())]), text);
                        }
                        if previous == self.issues.len() && !prompts.is_empty() {
                            let said = comparable(&line.text);
                            if !said.is_empty() && !prompts.iter().any(|prompt| prompt.contains(&said)) {
                                self.uncovered.insert(block);
                            }
                        }
                    }
                }
            }
        }
        close(self, scene);
    }
}
