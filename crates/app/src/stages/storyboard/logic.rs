//! 故事板的纯数据逻辑：提示词引用、标签、视频状态、媒体显示信息与模型参数

use shotpoet_core::agent::{
    Asset, Episode, Media, Message, MessageContent, Output, PlanContent, PlanItem, SegmentQuote, Shot, ShotContentPatch, Workspace,
};
use shotpoet_core::api::models::{InputMode, Kind, Model};

/// 段落提示词里的一段：文字，或对资产的引用（提示词里写成 `@[资产标识]`）
#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    Text(String),
    Asset(String),
}

fn mention_at(text: &str) -> Option<(usize, usize, &str)> {
    let mut search = 0;

    while let Some(offset) = text[search..].find("@[") {
        let start = search + offset;
        let rest = &text[start + 2..];

        if let Some(end) = rest.find(']') {
            let key = &rest[..end];

            if !key.is_empty() && key.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()) {
                return Some((start, start + 2 + end + 1, key));
            }
        }

        search = start + 2;
    }

    None
}

/// 把段落提示词拆成文字与资产引用
pub fn parse_prompt(text: &str) -> Vec<Part> {
    let mut parts = Vec::new();
    let mut rest = text;

    while let Some((start, end, key)) = mention_at(rest) {
        if start > 0 {
            parts.push(Part::Text(rest[..start].to_owned()));
        }

        parts.push(Part::Asset(key.to_owned()));
        rest = &rest[end..];
    }

    if !rest.is_empty() {
        parts.push(Part::Text(rest.to_owned()));
    }

    parts
}

/// 提示词引用的资产，按首次出现的顺序
pub fn mentioned_assets(text: &str) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();

    for part in parse_prompt(text) {
        if let Part::Asset(key) = part
            && !keys.contains(&key)
        {
            keys.push(key);
        }
    }

    keys
}

/// 提示词的纯文字：资产引用换成资产名称，用于字数
pub fn prompt_text(text: &str, assets: &[Asset]) -> String {
    parse_prompt(text)
        .into_iter()
        .map(|part| match part {
            Part::Text(text) => text,
            Part::Asset(key) => assets.iter().find(|asset| asset.key == key).map(|asset| asset.name.clone()).unwrap_or_default(),
        })
        .collect()
}

/// 段落提示词的字数上限，按资产引用换成名称后的纯文字计
pub const MAX_SEGMENT_PROMPT: usize = 4000;

/// 段落名称的字数上限
pub const MAX_SHOT_NAME: usize = 80;

/// 段落的两位编号，如 `01`
pub fn shot_number(number: i64) -> String {
    format!("{number:02}")
}

/// 段落的显示名：两位编号加名称，名称为空时只有编号
pub fn shot_label(shot: &Shot) -> String {
    let name = shot.name.trim();

    if name.is_empty() { shot_number(shot.number) } else { format!("{} {}", shot_number(shot.number), name) }
}

/// 段落时长写成 `00:08`
pub fn duration_label(seconds: f64) -> String {
    let total = seconds.round().max(0.0) as i64;

    format!("{:02}:{:02}", total / 60, total % 60)
}

/// 播放器的时间，不带小数
pub fn clock(seconds: f64) -> String {
    duration_label(seconds.floor())
}

/// 集的编号写成 `EP 01`
pub fn episode_tag(number: i64) -> String {
    format!("EP {number:02}")
}

/// 项目的视频模型为 `auto`（或未设置）时由系统选择
pub const AUTO_MODEL: &str = "auto";

pub fn is_auto_model(id: &str) -> bool {
    id.is_empty() || id == AUTO_MODEL
}

pub fn episode_ratio(board: &Workspace, episode: &str) -> String {
    board
        .episodes
        .iter()
        .find(|item| item.key == episode)
        .and_then(|item| item.ratio.clone())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| board.project.ratio.clone())
}

pub fn episode_resolution(board: &Workspace, episode: &str) -> String {
    board
        .episodes
        .iter()
        .find(|item| item.key == episode)
        .and_then(|item| item.resolution.clone())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| board.project.resolution.clone())
}

/// 段落这次生成用的视频模型：项目解除段落统一设置且段落自选了模型时取段落的，否则取项目的
pub fn shot_model(board: &Workspace, shot: &Shot) -> String {
    match shot.video_model.as_deref() {
        Some(model) if !board.project.segment_locked && !model.is_empty() => model.to_owned(),
        _ => board.project.video_model.clone(),
    }
}

pub fn shot_resolution(board: &Workspace, shot: &Shot) -> String {
    match shot.resolution.as_deref() {
        Some(value) if !board.project.segment_locked && !value.is_empty() => value.to_owned(),
        _ => episode_resolution(board, &shot.episode),
    }
}

/// 比例的宽高比，`auto` 与无法解析时为 1
pub fn ratio_value(ratio: &str) -> f32 {
    let mut parts = ratio.split(':').filter_map(|part| part.parse::<f32>().ok());

    match (parts.next(), parts.next()) {
        (Some(width), Some(height)) if width > 0.0 && height > 0.0 => width / height,
        _ => 1.0,
    }
}

pub const VIDEO_RESOLUTIONS: [&str; 8] = ["480p", "540p", "720p", "768p", "1080p", "1440p", "2K", "4K"];

fn rank(value: &str) -> usize {
    VIDEO_RESOLUTIONS.iter().position(|item| *item == value).unwrap_or(VIDEO_RESOLUTIONS.len())
}

/// 能以多张参考图生成视频的模型
pub fn segment_models(models: &[Model]) -> Vec<&Model> {
    models.iter().filter(|model| model.kind == Kind::Video && model.capabilities_by_input.contains_key(&InputMode::Reference)).collect()
}

/// 段落生成可选的比例与分辨率：所选模型以多张参考图生成时开放的选项，Auto 时取全部这类模型的并集；
/// 比例从宽到窄（不含 `auto`），分辨率按档位从低到高
pub fn segment_options(models: &[Model], model_id: &str) -> (Vec<String>, Vec<String>) {
    let mut ratios: Vec<String> = Vec::new();
    let mut resolutions: Vec<String> = Vec::new();
    let list: Vec<&Model> =
        if is_auto_model(model_id) { segment_models(models) } else { models.iter().filter(|model| model.id == model_id).collect() };

    for model in list {
        let Some(capabilities) = model.capabilities_by_input.get(&InputMode::Reference) else { continue };

        for ratio in &capabilities.ratios {
            if ratio != "auto" && !ratios.contains(ratio) {
                ratios.push(ratio.clone());
            }
        }

        for value in &capabilities.resolutions {
            if !resolutions.contains(value) {
                resolutions.push(value.clone());
            }
        }
    }

    ratios.sort_by(|a, b| ratio_value(b).total_cmp(&ratio_value(a)));
    resolutions.sort_by_key(|value| rank(value));

    (ratios, resolutions)
}

/// 可选分辨率中与当前档位最接近的一档，同样接近时取较低的
pub fn nearest_resolution(options: &[String], value: &str) -> String {
    let target = rank(value) as i64;

    options.iter().min_by_key(|item| ((rank(item) as i64 - target).abs(), rank(item))).cloned().unwrap_or_else(|| value.to_owned())
}

/// 当前比例不可用时依次改用 16:9、1:1 与第一个可选比例
pub fn pick_ratio(options: &[String], value: &str) -> String {
    [value, "16:9", "1:1"]
        .iter()
        .find(|ratio| options.iter().any(|item| item == *ratio))
        .map(|ratio| (*ratio).to_owned())
        .or_else(|| options.first().cloned())
        .unwrap_or_else(|| "16:9".to_owned())
}

/// 镜头的视频候选与分镜图版本，按版本号排列
pub fn shot_videos(shot: &Shot) -> Vec<&Media> {
    let mut videos: Vec<&Media> = shot.media.iter().filter(|media| media.kind == "video").collect();

    videos.sort_by_key(|media| media.number);

    videos
}

/// 视频块的状态
#[derive(Clone, Debug)]
pub enum VideoState {
    /// 有采用的视频（完成或文件已删除）
    Video(Media),
    /// 没有采用的视频时最近一条完成但未采用的
    Candidate(Media),
    Generating,
    Failed(String),
    Empty,
}

fn parsed_plan(message: &Message) -> Option<PlanContent> {
    match message.card().ok()? {
        MessageContent::Plan(plan) => Some(*plan),
        _ => None,
    }
}

/// 各镜头最近一次执行过（执行中、已结束或中途停止）的计划里的视频项：只遍历一遍消息，值为计划状态与那一项
#[derive(Default)]
pub struct VideoIndex(std::collections::HashMap<String, (String, PlanItem)>);

impl VideoIndex {
    pub fn build(messages: &[Message]) -> Self {
        let mut map = std::collections::HashMap::new();

        for message in messages.iter().rev().filter(|message| message.kind == "plan") {
            let Some(plan) = parsed_plan(message) else { continue };

            if plan.status == "pending" || plan.status == "declined" {
                continue;
            }

            for item in plan.items.into_iter().filter(|item| item.kind == "video") {
                if let Some(shot) = item.target.shot.clone() {
                    map.entry(shot).or_insert_with(|| (plan.status.clone(), item));
                }
            }
        }

        Self(map)
    }

    fn get(&self, shot: &str) -> Option<&(String, PlanItem)> {
        self.0.get(shot)
    }
}

/// 视频块的状态：执行中的计划里有这个镜头的视频项（等待或生成中）或最近一条视频媒体在生成时为生成中；其次最近一条视频失败为失败；
/// 有采用的视频为 `Video`；没有采用的视频时最近一条完成但未采用的为 `Candidate`；没有视频媒体时最近一次计划里该项失败为失败；都没有为 `Empty`
pub fn video_state(shot: &Shot, index: &VideoIndex) -> VideoState {
    let videos = shot_videos(shot);
    let latest = videos.last().copied();
    let found = index.get(&shot.key);
    let live = found.is_some_and(|(plan, item)| plan == "running" && ["pending", "waiting", "running"].contains(&item.status.as_str()));

    if live || latest.is_some_and(|media| media.status == "pending") {
        return VideoState::Generating;
    }

    if let Some(media) = latest.filter(|media| media.status == "failed") {
        let error = media
            .error
            .clone()
            .filter(|text| !text.is_empty())
            .or_else(|| found.filter(|(_, item)| item.status == "failed").and_then(|(_, item)| item.error.clone()))
            .unwrap_or_default();

        return VideoState::Failed(error);
    }

    if let Some(media) = videos.iter().rev().find(|media| media.adopted && media.status != "pending" && media.status != "failed") {
        return VideoState::Video((*media).clone());
    }

    if let Some(media) = latest {
        return VideoState::Candidate(media.clone());
    }

    if let Some((_, item)) = found.filter(|(_, item)| item.status == "failed") {
        return VideoState::Failed(item.error.clone().unwrap_or_default());
    }

    VideoState::Empty
}

/// 只带这个段落用到的数据的工作台副本：项目、集与它的媒体指向的生成和上传文件，渲染时代替整份工作台的克隆
pub fn slim(board: &Workspace, shot: &Shot) -> Workspace {
    let generations = board
        .generations
        .iter()
        .filter(|item| shot.media.iter().any(|media| media.generation.as_deref() == Some(item.key.as_str())))
        .cloned()
        .collect();
    let uploads = board
        .uploads
        .iter()
        .filter(|item| shot.media.iter().any(|media| media.upload.as_deref() == Some(item.output.id.as_str())))
        .cloned()
        .collect();

    Workspace {
        project: board.project.clone(),
        episodes: board.episodes.clone(),
        credits: board.credits,
        member_left: board.member_left,
        generations,
        uploads,
        ..Default::default()
    }
}

/// 只带资产与它们的版本指向的生成和上传文件的工作台副本，取资产缩略图用
pub fn slim_assets(board: &Workspace) -> Workspace {
    let used = |key: &str, upload: bool| {
        board
            .assets
            .iter()
            .flat_map(|asset| asset.versions.iter())
            .any(|version| if upload { version.upload.as_deref() == Some(key) } else { version.generation.as_deref() == Some(key) })
    };
    let generations = board.generations.iter().filter(|item| used(&item.key, false)).cloned().collect();
    let uploads = board.uploads.iter().filter(|item| used(&item.output.id, true)).cloned().collect();

    Workspace { assets: board.assets.clone(), generations, uploads, ..Default::default() }
}

/// 段落选模型用到的模型：能以多张参考图生成的视频模型，加上给出标识的那一个
pub fn slim_models(models: &[Model], extra: &str) -> Vec<Model> {
    models
        .iter()
        .filter(|model| (model.kind == Kind::Video && model.capabilities_by_input.contains_key(&InputMode::Reference)) || model.id == extra)
        .cloned()
        .collect()
}

/// 镜头媒体的显示信息：`src` 是视频或图片的地址（站内路径或本机路径），`poster` 是视频的封面，`local` 为原文件在本机
#[derive(Clone, Debug)]
pub struct MediaView {
    pub video: bool,
    pub src: String,
    pub poster: Option<String>,
    pub name: String,
    pub download_name: String,
    pub local: bool,
    pub duration: Option<f64>,
}

fn file_name(output: &Output, path: &str) -> String {
    let original = path.split(['?', '#']).next().unwrap_or(path).rsplit(['/', '\\']).next().unwrap_or_default();
    let name = output.title.replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|'], " ").replace(char::is_control, " ");
    let name = name.trim();
    if name.is_empty() || matches!(name, "." | "..") {
        return original.to_owned();
    }
    if let Some((_, ext)) = original.rsplit_once('.')
        && matches!(ext.to_ascii_lowercase().as_str(), "mp4" | "mov" | "webm" | "png" | "jpeg" | "jpg" | "webp")
        && !name.rsplit_once('.').is_some_and(|(_, suffix)| suffix.eq_ignore_ascii_case(ext))
    {
        return format!("{name}.{ext}");
    }
    name.to_owned()
}

pub type LocalPaths = std::collections::HashMap<String, std::path::PathBuf>;

fn local_missing(output: &Output, paths: &LocalPaths) -> bool {
    output.location.as_deref() == Some("local") && !paths.contains_key(&output.id)
}

/// 媒体是否为本机文件且找不到了
pub fn media_missing(board: &Workspace, media: &Media, paths: &LocalPaths) -> bool {
    media.status == "missing" || board.media_output(media).is_some_and(|output| local_missing(output, paths))
}

pub fn media_view(board: &Workspace, media: &Media, paths: &LocalPaths) -> Option<MediaView> {
    if media.status != "ready" {
        return None;
    }

    let output = board.media_output(media)?;
    if local_missing(output, paths) {
        return None;
    }

    let path = paths.get(&output.id).map(|path| path.to_string_lossy().into_owned());
    let local = path.is_some();
    let name = output.display_name().unwrap_or(&output.id).to_owned();

    if media.kind == "video" {
        let src = path.or_else(|| output.video.clone()).or_else(|| output.file.clone())?;
        let generation = media.generation.as_deref().and_then(|key| board.generations.iter().find(|item| item.key == key));
        let download_name = file_name(output, &src);

        return Some(MediaView {
            video: true,
            src,
            poster: output.image.clone(),
            name,
            download_name,
            local,
            duration: generation.map(|item| item.duration).filter(|value| *value > 0.0),
        });
    }

    let src = path.or_else(|| output.image.clone()).or_else(|| output.file.clone())?;

    Some(MediaView { video: false, name, download_name: file_name(output, &src), src, poster: None, local, duration: None })
}

/// 视频是否带声音：生成的视频看生成时的设置，上传的文件不知道
pub fn media_sound(board: &Workspace, media: &Media) -> Option<bool> {
    let generation = media.generation.as_deref()?;

    board.generations.iter().find(|item| item.key == generation)?.sound
}

/// 两组资产标识是否相同（不计顺序）
pub fn same_assets(a: &[String], b: &[String]) -> bool {
    a.len() == b.len() && b.iter().all(|key| a.contains(key)) && a.iter().all(|key| b.contains(key))
}

/// 拖动排序的预览：把 `key` 移到其余项中的第 `index` 个位置
pub fn move_key(keys: &[String], key: &str, index: usize) -> Vec<String> {
    let mut rest: Vec<String> = keys.iter().filter(|item| item.as_str() != key).cloned().collect();

    rest.insert(index.min(rest.len()), key.to_owned());

    rest
}

/// 资产类别的图标
pub fn asset_kind_icon(kind: &str) -> &'static str {
    match kind {
        "character" => "profile",
        "scene" => "media-image",
        _ => "category-all",
    }
}

/// 资产类别的语言包键
pub fn asset_kind_label(kind: &str) -> &'static str {
    match kind {
        "character" => "agent.assets.character",
        "scene" => "agent.assets.scene",
        _ => "agent.assets.prop",
    }
}

/// 本地先改：把修改应用到段落上
pub fn apply_patch(shot: &mut Shot, patch: &ShotContentPatch) {
    if let Some(name) = &patch.name {
        shot.name = name.clone();
    }
    if let Some(prompt) = &patch.prompt {
        shot.prompt = prompt.clone();
    }
    if let Some(assets) = &patch.assets {
        shot.assets = assets.clone();
    }
    if let Some(seconds) = patch.seconds {
        shot.seconds = seconds;
    }
}

/// 保存失败时只回滚仍与本次提交一致的字段
pub fn restore_patch(patch: &ShotContentPatch, previous: &Shot, current: &Shot) -> ShotContentPatch {
    ShotContentPatch {
        name: (patch.name.as_ref() == Some(&current.name)).then(|| previous.name.clone()),
        prompt: (patch.prompt.as_ref() == Some(&current.prompt)).then(|| previous.prompt.clone()),
        assets: (patch.assets.as_ref() == Some(&current.assets)).then(|| previous.assets.clone()),
        seconds: (patch.seconds == Some(current.seconds)).then_some(previous.seconds),
        ..Default::default()
    }
}

/// 站位图和视频各自只采用一个版本
pub fn set_adopted(shot: &mut Shot, media: &str) {
    let Some(kind) = shot.media.iter().find(|item| item.key == media).map(|item| item.kind.clone()) else { return };
    for item in shot.media.iter_mut().filter(|item| item.kind == kind) {
        item.adopted = item.key == media;
    }
}

/// 按给出的顺序给一集的段落重新编号，不在 `keys` 里的段落不动
pub fn apply_order(shots: &mut [Shot], episode: &str, keys: &[String]) {
    for shot in shots.iter_mut().filter(|shot| shot.episode == episode) {
        if let Some(position) = keys.iter().position(|key| key == &shot.key) {
            shot.number = position as i64 + 1;
        }
    }
}

/// 删除段落：同集其后的段落依次前移
pub fn remove_shot(shots: &mut Vec<Shot>, key: &str) {
    let Some(removed) = shots.iter().find(|shot| shot.key == key).cloned() else { return };

    shots.retain(|shot| shot.key != key);

    for shot in shots.iter_mut().filter(|shot| shot.episode == removed.episode && shot.number > removed.number) {
        shot.number -= 1;
    }
}

/// 在第 `index` 个位置插入一集，之后各集的集号依次后移
pub fn insert_episode_at(episodes: &mut Vec<Episode>, episode: Episode, index: usize) {
    episodes.retain(|item| item.key != episode.key);
    episodes.sort_by_key(|item| item.number);
    episodes.insert(index.min(episodes.len()), episode);

    for (position, item) in episodes.iter_mut().enumerate() {
        item.number = position as i64 + 1;
    }
}

pub fn quote_credits(quote: Option<&SegmentQuote>) -> Option<i64> {
    quote.filter(|q| q.error.as_deref().is_none_or(str::is_empty) && q.credits >= 0).map(|q| q.credits)
}

pub fn credit_short(board: &Workspace, cost: i64) -> Option<&'static str> {
    if board.credits < cost {
        Some("agent.storyboard.notEnoughCredits")
    } else if board.member_left.is_some_and(|left| left < cost) {
        Some("agent.cards.memberLimited")
    } else {
        None
    }
}

/// 范围内没有视频或上次生成失败且本次有报价的段落及总积分
pub fn pending_generation(
    shots: &[&Shot],
    index: &VideoIndex,
    quotes: Option<&std::collections::HashMap<String, SegmentQuote>>,
) -> (Vec<String>, i64) {
    let mut keys = Vec::new();
    let mut total = 0_i64;

    for shot in shots {
        let Some(cost) = quote_credits(quotes.and_then(|list| list.get(&shot.key))) else { continue };
        if matches!(video_state(shot, index), VideoState::Empty | VideoState::Failed(_)) {
            keys.push(shot.key.clone());
            total = total.saturating_add(cost);
        }
    }

    (keys, total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_roundtrip() {
        let parts = parse_prompt("a @[x1] b\n@[y2]");

        assert_eq!(parts, vec![Part::Text("a ".into()), Part::Asset("x1".into()), Part::Text(" b\n".into()), Part::Asset("y2".into())]);
        assert_eq!(mentioned_assets("@[x1] @[x1] @[b2]"), vec!["x1", "b2"]);
        assert_eq!(parse_prompt("@[Bad] @[]"), vec![Part::Text("@[Bad] @[]".into())]);
    }

    #[test]
    fn labels() {
        assert_eq!(duration_label(8.0), "00:08");
        assert_eq!(episode_tag(3), "EP 03");
        assert_eq!(move_key(&["a".into(), "b".into(), "c".into()], "a", 1), vec!["b", "a", "c"]);
    }

    fn shot(key: &str, number: i64) -> Shot {
        Shot { key: key.into(), episode: "e1".into(), number, name: "n".into(), prompt: "p".into(), seconds: 4.0, ..Default::default() }
    }

    fn media(key: &str, status: &str, adopted: bool) -> Media {
        Media { key: key.into(), kind: "video".into(), number: 1, status: status.into(), adopted, ..Default::default() }
    }

    #[test]
    fn patch_applies_and_restores_only_given_fields() {
        let mut item = shot("s1", 1);
        let patch = ShotContentPatch { prompt: Some("new".into()), assets: Some(vec!["a1".into()]), ..Default::default() };
        let before = item.clone();

        apply_patch(&mut item, &patch);
        assert_eq!((item.prompt.as_str(), item.assets.len(), item.name.as_str()), ("new", 1, "n"));

        item.prompt = "newer".into();
        let restore = restore_patch(&patch, &before, &item);
        apply_patch(&mut item, &restore);
        assert_eq!((item.prompt.as_str(), item.assets.len(), restore.name.is_none()), ("newer", 0, true));
    }

    #[test]
    fn adopting_keeps_a_single_adopted_video() {
        let mut item = shot("s1", 1);

        item.media = vec![media("m1", "ready", true), media("m2", "ready", false)];
        set_adopted(&mut item, "m2");

        assert_eq!(item.media.iter().map(|media| media.adopted).collect::<Vec<_>>(), vec![false, true]);
    }

    #[test]
    fn ordering_deleting_and_inserting_renumber() {
        let mut shots = vec![shot("a", 1), shot("b", 2), shot("c", 3)];

        apply_order(&mut shots, "e1", &["c".into(), "a".into(), "b".into()]);
        assert_eq!(shots.iter().map(|shot| shot.number).collect::<Vec<_>>(), vec![2, 3, 1]);

        remove_shot(&mut shots, "a");
        assert_eq!(shots.iter().map(|shot| (shot.key.as_str(), shot.number)).collect::<Vec<_>>(), vec![("b", 2), ("c", 1)]);

        let mut episodes = vec![
            Episode { key: "e1".into(), number: 1, ..Default::default() },
            Episode { key: "e2".into(), number: 2, ..Default::default() },
        ];

        insert_episode_at(&mut episodes, Episode { key: "e3".into(), ..Default::default() }, 1);
        assert_eq!(
            episodes.iter().map(|episode| (episode.key.as_str(), episode.number)).collect::<Vec<_>>(),
            vec![("e1", 1), ("e3", 2), ("e2", 3)]
        );
    }

    #[test]
    fn generate_all_picks_empty_and_failed_shots_with_valid_quotes() {
        let empty = shot("s1", 1);
        let mut failed = shot("s2", 2);
        let mut done = shot("s3", 3);
        let blocked = shot("s4", 4);

        failed.media = vec![media("m1", "failed", false)];
        done.media = vec![media("m2", "ready", true)];

        let list = [&empty, &failed, &done, &blocked];
        let index = VideoIndex::default();
        let quote = |key: &str, credits: i64, error: Option<&str>| {
            (key.to_owned(), SegmentQuote { shot: key.into(), credits, error: error.map(str::to_owned), ..Default::default() })
        };
        let quotes: std::collections::HashMap<String, SegmentQuote> =
            [quote("s1", 8, None), quote("s2", 10, None), quote("s3", 6, None), quote("s4", 0, Some("no model"))].into_iter().collect();

        assert_eq!(pending_generation(&list, &index, Some(&quotes)), (vec!["s1".to_owned(), "s2".to_owned()], 18));
        assert_eq!(pending_generation(&list, &index, None), (Vec::new(), 0));
        let free = [quote("s1", 0, None)].into_iter().collect();
        assert_eq!(pending_generation(&list, &index, Some(&free)), (vec!["s1".to_owned()], 0));
    }
}
