//! 按镜头内容拼出分镜图与运动提示词，以及对白的说话人

use super::*;

/// 对白写成「说话人：台词」时拆开，说话人过长或换行时整句都是台词
pub(super) fn dialogue(value: &str) -> (Option<&str>, &str) {
    let value = value.trim();
    let split = value.find(['：', ':']).map(|at| {
        let mark = value[at..].chars().next().map_or(1, char::len_utf8);
        (value[..at].trim(), value[at + mark..].trim())
    });
    match split {
        Some((who, line)) if !who.is_empty() && !line.is_empty() && who.chars().count() <= 16 && !who.contains('\n') => (Some(who), line),
        _ => (None, value),
    }
}

/// 几段文字合成一句话，去掉各段末尾的标点后统一收尾
fn sentence(parts: &[&str]) -> Option<String> {
    let trimmed = parts.iter().map(|part| part.trim().trim_end_matches(['。', '，', '.', ',', '；', ';'])).filter(|part| !part.is_empty());
    let joined = trimmed.collect::<Vec<_>>().join(&t("desktop.canvas.board.compose.comma"));
    (!joined.is_empty()).then(|| format!("{joined}{}", t("desktop.canvas.board.compose.stop")))
}

fn closed(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let ended = text.ends_with(['。', '！', '？', '…', '”', '.', '!', '?']);
    Some(if ended { text.to_owned() } else { format!("{text}{}", t("desktop.canvas.board.compose.stop")) })
}

/// 分镜图：场景与出场的角色、画面、景别与光影
pub(super) fn still(shot: &Value) -> String {
    let scene = string(&shot["scene"]);
    let cast = array(&shot[PEOPLE]).iter().map(string);
    let refs: Vec<_> = std::iter::once(scene).chain(cast).filter(|part| !part.is_empty()).map(|part| format!("@[{part}]")).collect();
    let refs: Vec<_> = refs.iter().map(String::as_str).collect();
    [sentence(&refs), closed(string(&shot["action"])), sentence(&[string(&shot["size"]), string(&shot["light"])])]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(&t("desktop.canvas.board.compose.space"))
}

/// 视频运动：运镜与画面里的动作。台词在生成时另起一行写入
pub(super) fn motion(shot: &Value) -> String {
    [sentence(&[string(&shot["camera"])]), closed(string(&shot["action"]))]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(&t("desktop.canvas.board.compose.space"))
}

/// 镜头的分镜图提示词，没有写过时按镜头内容拼出
pub(super) fn still_or(shot: &Value) -> String {
    let written = string(&shot["image"]).trim();
    if written.is_empty() { still(shot) } else { written.to_owned() }
}

pub(super) fn motion_or(shot: &Value) -> String {
    let written = string(&shot["video"]).trim();
    if written.is_empty() { motion(shot) } else { written.to_owned() }
}

/// 只补写空着的提示词，`over` 为真时覆盖
pub(super) fn fill(shot: &mut Value, over: bool) {
    let (image, video) = (still(shot), motion(shot));
    for (field, text) in [("image", image), ("video", video)] {
        if over || string(&shot[field]).trim().is_empty() {
            shot[field] = json!(text);
        }
    }
}

/// 脚本的文稿：标题、画面风格、角色、场景与逐镜内容
fn manuscript(doc: &Value) -> String {
    let title = string(&doc["title"]).trim();
    let title = if title.is_empty() { t("desktop.canvas.board.untitled") } else { title.to_owned() };
    let mut lines = vec![format!("# {title}")];
    let style = string(&doc["style"]).trim();
    if !style.is_empty() {
        lines.push(format!("## {}", t("desktop.canvas.board.style.title")));
        lines.push(style.to_owned());
    }
    for (group, label) in [(PEOPLE, "desktop.assets.character"), (SCENES, "desktop.assets.scene")] {
        let items = array(&doc[group]);
        if items.is_empty() {
            continue;
        }
        lines.push(format!("## {}", t(label)));
        for item in items {
            lines.push(format!("### {}", title_of(item)));
            lines.push(string(&item["prompt"]).trim().to_owned());
        }
    }
    for (index, shot) in array(&doc[SHOTS]).iter().enumerate() {
        lines.push(format!("## {}", super::prompts::shot_number(index)));
        let place = array(&doc[SCENES]).iter().find(|scene| scene["id"] == shot["scene"]).map(title_of);
        let people: Vec<_> =
            array(&doc[PEOPLE]).iter().filter(|person| array(&shot[PEOPLE]).contains(&person["id"])).map(title_of).collect();
        let rows = [
            ("seconds", t_with("composer.seconds", &[("seconds", super::shots::seconds(shot).to_string())])),
            ("cast", place.into_iter().chain(people).collect::<Vec<_>>().join(&t("composer.script.separator"))),
            ("size", string(&shot["size"]).to_owned()),
            ("camera", string(&shot["camera"]).to_owned()),
            ("light", string(&shot["light"]).to_owned()),
            ("action", string(&shot["action"]).to_owned()),
            ("dialogue", string(&shot["dialogue"]).to_owned()),
            ("still", named(doc, string(&shot["image"]))),
            ("motion", string(&shot["video"]).to_owned()),
        ];
        let rows = rows.iter().filter(|(_, value)| !value.trim().is_empty());
        let rows = rows.map(|(field, value)| {
            let label = if matches!(*field, "still" | "motion") { format!("writer.{field}") } else { format!("columns.{field}") };
            format!("- {}: {}", t(&format!("desktop.canvas.board.{label}")), value.trim().replace('\n', " "))
        });
        lines.push(rows.collect::<Vec<_>>().join("\n"));
    }
    lines.retain(|line| !line.is_empty());
    lines.join("\n\n") + "\n"
}

impl Canvas {
    pub(in crate::canvas) fn download_story(&self, node: &str, cx: &mut Context<Self>) {
        let Some(doc) = self.story_doc(node) else { return };
        let title = string(&doc["title"]).trim();
        let title = if title.is_empty() { t("desktop.canvas.board.untitled") } else { title.to_owned() };
        let text = manuscript(doc);
        super::super::writing::save_markdown(&title, &text, cx);
    }
}
