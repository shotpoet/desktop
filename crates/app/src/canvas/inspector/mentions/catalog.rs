//! 提示词引用候选。同一张图使用画布自定义名、关联项目资产名或角色造型名

use super::*;
use crate::canvas::{edit, layout, panels::Library};
use crate::store::assets::thumb;
use shotpoet_core::api::Client;

#[derive(Default)]
pub(super) struct Catalog {
    pub(super) choices: Vec<Choice>,
    pub(super) project: Option<String>,
    pub(super) failed: bool,
}

fn choice(id: String, name: &str, label: String, media: &Value) -> Option<Choice> {
    let entry = Library::mention_entry(media)?;
    if entry["media"] != "image" || name.trim().is_empty() {
        return None;
    }
    let cover = [&media["file"]["image"], &media["file"]["file"]].into_iter().filter_map(Value::as_str).find(|s| s.starts_with("/api/"))?;
    Some(Choice { id, label, name: name.to_owned(), cover: Some(thumb(cover, 240)), file: string(&entry["id"]).to_owned(), entry })
}

fn project_assets(data: &Value, project: &str) -> Option<Vec<Choice>> {
    if data["project"]["key"] != project {
        return None;
    }
    Some(
        array(&data["assets"])
            .iter()
            .filter_map(|item| {
                let kind = string(&item["kind"]);
                let key = layout::key(item);
                if key.is_empty() || !matches!(kind, "character" | "scene" | "prop") {
                    return None;
                }
                let name = string(&item["name"]);
                let label = format!("{} · {}", name, t(&format!("canvas.mention.{kind}")));
                choice(format!("asset:{key}"), name, label, item)
            })
            .collect(),
    )
}

fn looks(data: &Value) -> Vec<Choice> {
    let mut choices = vec![];
    for role in array(data) {
        let name = string(&role["name"]);
        for look in array(&role["looks"]) {
            let key = layout::key(look);
            if key.is_empty() {
                continue;
            }
            let label = string(&look["name"]);
            let label = if label.is_empty() { name.to_owned() } else { format!("{name} · {label}") };
            if let Some(item) = choice(format!("look:{key}"), &label, label.clone(), &look["media"]) {
                choices.push(item);
            }
        }
    }
    choices
}

pub(super) async fn load(client: &Client, project: Option<String>, path: String) -> Result<Catalog, Error> {
    let mut catalog = Catalog::default();
    let assets = async {
        match project.as_deref() {
            Some(_) => client.get::<Value>(&path).await,
            None => Ok(Value::Null),
        }
    };
    let (assets, characters) = tokio::join!(assets, client.get::<Value>("/api/characters"));
    if matches!(assets, Err(Error::Unauthorized)) || matches!(characters, Err(Error::Unauthorized)) {
        return Err(Error::Unauthorized);
    }
    if let Some(project) = project {
        match assets.ok().and_then(|data| project_assets(&data, &project)) {
            Some(items) => {
                catalog.project = Some(project);
                catalog.choices.extend(items);
            }
            None => catalog.failed = true,
        }
    }
    match characters {
        Ok(data) => catalog.choices.extend(looks(&data)),
        Err(_) => catalog.failed = true,
    }
    Ok(catalog)
}

pub(super) fn current(data: &Value, project: Option<&str>, item: &Choice) -> bool {
    if item.id.starts_with("asset:") {
        project.and_then(|project| project_assets(data, project)).is_some_and(|items| items.contains(item))
    } else {
        looks(data).contains(item)
    }
}

fn allowed_size(kind: &str, bytes: u64) -> bool {
    match kind {
        "video" => bytes <= 30 << 20,
        "audio" => bytes <= 15 << 20,
        _ => true,
    }
}

fn node_choice(node: &Value, index: usize) -> Option<Choice> {
    let output = layout::output(node);
    let kind = layout::media(node);
    let id = layout::key(node);
    if !matches!(string(&node["kind"]), "generation" | "asset")
        || !matches!(kind, "image" | "audio" | "video")
        || output.is_null()
        || !output["deletedAt"].is_null()
        || output["pending"] == true
        || (node["kind"] == "generation" && !layout::output_ready(output))
        || (kind == "video" && node["kind"] == "generation" && layout::preview(node).is_none())
        || ((kind == "audio" || node["kind"] == "asset") && !allowed_size(kind, output["storageBytes"].as_u64().unwrap_or_default()))
    {
        return None;
    }
    let file = string(&output["id"]);
    if file.is_empty() {
        return None;
    }
    let name = if let Some(title) = edit::custom_title(node) { title.to_owned() } else { format!("{} {}", edit::title(node), index + 1) };
    Some(Choice {
        id: format!("node:{id}"),
        label: name.clone(),
        name,
        file: file.to_owned(),
        cover: layout::preview(node).map(|path| thumb(path, 240)),
        entry: edit::input(node),
    })
}

impl Canvas {
    // 只有当前画布内名称唯一、输出可用且引用明确的节点可以从预设自动连线
    pub(in crate::canvas::inspector) fn preset_sources(&self) -> HashMap<String, (String, Value)> {
        let mut sources = HashMap::new();
        let Some(edit) = &self.inspector.active else { return sources };
        if self.studio.active()
            || self.loading
            || self.failed
            || self.busy
            || self.fetching
            || params::counts(&edit.value["inputs"]).end_frame
        {
            return sources;
        }
        let mut seen = HashSet::new();
        let inputs = array(&edit.value["inputs"]);
        for (index, node) in self.nodes.iter().enumerate() {
            let name = string(&node["name"]);
            if name.trim().is_empty() || !matches!(layout::media(node), "image" | "video" | "audio") {
                continue;
            }
            if !seen.insert(name) {
                sources.remove(name);
                continue;
            }
            let key = layout::key(node);
            if key == edit.key || !self.boxes.contains_key(key) {
                continue;
            }
            let mut prior = inputs.iter().filter(|link| link["node"] == key);
            let Some(choice) = node_choice(node, index) else { continue };
            let link = prior.next().unwrap_or(&choice.entry);
            if prior.next().is_none() && self.input_source(link).is_some_and(|(_, out)| out["id"] == choice.file) {
                sources.insert(name.to_owned(), (choice.file, link.clone()));
            }
        }
        sources
    }

    fn prior_input(&self, value: &Value, index: usize) -> Option<Choice> {
        let inputs = array(&value["inputs"]);
        let link = &inputs[index];
        let (node, output) = self.input_source(link)?;
        let file = output["id"].as_str()?;
        if file.is_empty()
            || !self.boxes.contains_key(string(&link["node"]))
            || self.source_issue(std::slice::from_ref(link), &[]).is_some()
        {
            return None;
        }
        let part = prompt::mention(inputs, index, "")?;
        let label = prompt::as_token(&part).label().trim_start_matches('@').to_owned();
        let name = array(&value["draft"]["prompt"])
            .iter()
            .find_map(|old| {
                let same = ["ref", "video", "audio"].iter().any(|&key| !part[key].is_null() && part[key] == old[key]);
                same.then_some(string(&old["name"])).filter(|name| !name.is_empty())
            })
            .or_else(|| node["name"].as_str().filter(|s| !s.is_empty()))
            .or_else(|| edit::display_name(output))
            .or_else(|| edit::custom_title(node))
            .unwrap_or(&label)
            .to_owned();
        let label = if name == label { label } else { format!("{label} · {name}") };
        let cover = output["image"]
            .as_str()
            .or_else(|| (layout::media(node) == "image").then(|| output["file"].as_str()).flatten())
            .filter(|s| s.starts_with("/api/"))
            .map(|path| thumb(path, 240));
        Some(Choice { id: format!("node:{}", string(&link["node"])), label, name, file: file.to_owned(), cover, entry: link.clone() })
    }

    fn excluded_sources<'a>(&'a self, key: &'a str) -> HashSet<&'a str> {
        let mut links: HashMap<&str, Vec<&str>> = HashMap::new();
        for node in &self.nodes {
            for source in self.edge_inputs(node).iter().filter_map(|link| link["node"].as_str()) {
                links.entry(source).or_default().push(layout::key(node));
            }
        }
        let mut stack = vec![key];
        let mut seen = HashSet::new();
        while let Some(id) = stack.pop() {
            if seen.insert(id)
                && let Some(next) = links.get(id)
            {
                stack.extend(next);
            }
        }
        seen
    }

    pub(super) fn prompt_accepts(&self, kind: &str, cx: &App) -> bool {
        let Some(edit) = &self.inspector.active else { return false };
        if let Some(target) = &self.inspector.mentions.replace {
            return kind == target.media();
        }
        let mut trial = edit.value.clone();
        let role = if kind == "image" { "ref" } else { kind };
        self.append_role(&mut trial, json!({}), role, role == "ref", cx).is_ok()
    }

    pub(super) fn prompt_choices(&self, query: &str, cx: &App) -> Vec<Choice> {
        let picker = &self.inspector.mentions;
        let Some(edit) = &self.inspector.active else { return vec![] };
        let mut files: HashSet<_> =
            array(&edit.value["inputs"]).iter().filter_map(|link| self.input_source(link)?.1["id"].as_str().map(str::to_owned)).collect();
        let start = picker.page * PAGE;
        let owner = self.can_import(cx);
        if !picker.kind.is_empty() {
            if !owner || !self.prompt_accepts(picker.kind, cx) {
                return vec![];
            }
            return self
                .library
                .prompt_files(query)
                .filter(|item| item.kind == picker.kind && allowed_size(&item.kind, item.bytes()) && !files.contains(item.id()))
                .skip(start)
                .take(PAGE + 1)
                .map(|item| Choice {
                    id: format!("file:{}", item.id()),
                    label: item.name.clone(),
                    name: item.name.clone(),
                    file: item.id().to_owned(),
                    cover: item.cover(),
                    entry: item.input(),
                })
                .collect();
        }
        let linked = self.mention_project(cx);
        let inputs = array(&edit.value["inputs"]);
        // 替换时只列出同类的其他输入
        let replacing = picker.replace.as_ref().map(|target| (target.field, target.input(inputs)));
        let prior = (0..inputs.len())
            .filter(|&i| {
                replacing
                    .is_none_or(|(field, old)| old != Some(i) && prompt::mention(inputs, i, "").is_some_and(|part| part[field].is_u64()))
            })
            .filter_map(|i| self.prior_input(&edit.value, i))
            .collect::<Vec<_>>();
        let invalid = self.excluded_sources(&edit.key);
        let image = self.prompt_accepts("image", cx);
        let video = self.prompt_accepts("video", cx);
        let audio = self.prompt_accepts("audio", cx);
        let mut named = vec![];
        let mut other = vec![];
        for (i, node) in self.nodes.iter().enumerate().rev() {
            let key = layout::key(node);
            let allowed = match layout::media(node) {
                "audio" => audio,
                "video" if node["kind"] == "asset" => video,
                _ => image,
            };
            if !allowed || !self.boxes.contains_key(key) || invalid.contains(key) {
                continue;
            }
            let Some(item) = node_choice(node, i) else { continue };
            if string(&node["name"]).is_empty() {
                other.push(item);
            } else {
                named.push(item);
            }
        }
        let choices = &picker.catalog.choices;
        let project = choices
            .iter()
            .filter(|item| image && owner && item.id.starts_with("asset:") && linked.is_some() && linked == picker.catalog.project);
        let others = named.iter().chain(project).chain(&other).filter(|item| files.insert(item.file.clone()));
        // 角色造型按名称单列，已引用的造型图可复用当前输入
        let looks =
            choices.iter().filter(|item| owner && item.id.starts_with("look:") && (image || prior.iter().any(|old| old.file == item.file)));
        prior
            .iter()
            .chain(others)
            .chain(looks)
            .filter(|item| {
                query.is_empty()
                    || item.label.to_lowercase().contains(query)
                    || item.file.to_lowercase().contains(query)
                    || self.input_source(&item.entry).is_some_and(|(node, output)| {
                        edit::output_matches(output, query) || layout::prompt(node).to_lowercase().contains(query)
                    })
            })
            .skip(start)
            .take(PAGE + 1)
            .cloned()
            .collect()
    }
}
