//! 导出中心：按类别筛选项目里的文件（资产、分镜图、视频、成片与剧本），选中后打包成 `<项目名>.zip` 保存到下载目录，剧本为 `<项目名>.md`

use std::collections::HashSet;

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::agent::Workspace as Board;

use super::export::{modal, outline_button, solid_button};
use crate::i18n::{t, t_with};
use crate::stages::thumb;
use crate::store::{AppStore, Material, ZipEvent, ZipFile, material_of_output, output_of};
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::wash::Wash as _;
use crate::ui::{dialog::leave_in, icon};

/// 导出中心的关闭请求
pub enum ExportCenterEvent {
    Close,
}

impl EventEmitter<ExportCenterEvent> for ExportCenter {}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Category {
    Characters,
    Scenes,
    Props,
    Storyboards,
    Videos,
    Films,
    Script,
}

impl Category {
    fn key(self) -> &'static str {
        match self {
            Category::Characters => "characters",
            Category::Scenes => "scenes",
            Category::Props => "props",
            Category::Storyboards => "storyboards",
            Category::Videos => "videos",
            Category::Films => "films",
            Category::Script => "script",
        }
    }
}

/// 筛选：`None` 为全部
const FILTERS: [Option<Category>; 8] = [
    None,
    Some(Category::Characters),
    Some(Category::Scenes),
    Some(Category::Props),
    Some(Category::Storyboards),
    Some(Category::Videos),
    Some(Category::Films),
    Some(Category::Script),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Ready,
    Pending,
    Failed,
    Missing,
}

/// 导出中心的一项：`material` 是原文件，剧本没有；`poster` 是预览图（站内路径）
#[derive(Clone)]
struct Entry {
    id: String,
    category: Category,
    name: String,
    material: Option<Material>,
    poster: Option<String>,
    video: bool,
    size: i64,
    state: State,
}

fn two(number: i64) -> String {
    format!("{number:02}")
}

fn episode_label(number: i64) -> String {
    format!("EP {}", two(number))
}

fn state_of(status: &str, has_file: bool) -> State {
    match status {
        "ready" if has_file => State::Ready,
        "ready" => State::Missing,
        "failed" => State::Failed,
        "missing" => State::Missing,
        _ => State::Pending,
    }
}

/// 项目里的全部文件，按资产、分镜图、视频候选、成片与剧本排列
fn collect(board: &Board) -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::new();

    for asset in &board.assets {
        let mut versions: Vec<_> = asset.versions.iter().collect();

        versions.sort_by_key(|version| version.number);

        for version in versions {
            let output = output_of(board, version.generation.as_deref(), version.output, version.upload.as_deref());
            let material = output.and_then(material_of_output);

            entries.push(Entry {
                id: version.key.clone(),
                category: match asset.kind.as_str() {
                    "scene" => Category::Scenes,
                    "prop" => Category::Props,
                    _ => Category::Characters,
                },
                name: format!("{} · v{}", asset.name, version.number),
                poster: output.and_then(|output| output.image.clone().or_else(|| material.as_ref().map(|material| material.file.clone()))),
                video: false,
                size: output.map_or(0, |output| output.storage_bytes),
                state: state_of(&version.status, material.is_some()),
                material,
            });
        }
    }

    let mut episodes: Vec<_> = board.episodes.iter().collect();

    episodes.sort_by_key(|episode| episode.number);

    let prefix = |episode: &str| {
        if episodes.len() > 1 {
            format!("{} · ", episode_label(board.episodes.iter().find(|item| item.key == episode).map_or(0, |item| item.number)))
        } else {
            String::new()
        }
    };

    for kind in ["image", "video"] {
        for episode in &episodes {
            let mut shots: Vec<_> = board.shots.iter().filter(|shot| shot.episode == episode.key).collect();

            shots.sort_by_key(|shot| shot.number);

            for shot in shots {
                let mut media: Vec<_> = shot.media.iter().filter(|media| media.kind == kind).collect();

                media.sort_by_key(|media| media.number);

                for media in media {
                    let output = output_of(board, media.generation.as_deref(), media.output, media.upload.as_deref());
                    let material = output.and_then(material_of_output);
                    let key = if kind == "image" { "agent.export.storyboardName" } else { "agent.export.videoName" };

                    entries.push(Entry {
                        id: media.key.clone(),
                        category: if kind == "image" { Category::Storyboards } else { Category::Videos },
                        name: prefix(&shot.episode) + &t_with(key, &[("shot", two(shot.number)), ("version", media.number.to_string())]),
                        poster: output.and_then(|output| {
                            output
                                .image
                                .clone()
                                .or_else(|| (kind == "image").then(|| material.as_ref().map(|material| material.file.clone())).flatten())
                        }),
                        video: kind == "video",
                        size: output.map_or(0, |output| output.storage_bytes),
                        state: state_of(&media.status, material.is_some()),
                        material,
                    });
                }
            }
        }
    }

    let number_of = |episode: &str| board.episodes.iter().find(|item| item.key == episode).map_or(0, |item| item.number);
    let mut exports: Vec<_> = board.exports.iter().collect();

    exports.sort_by_key(|export| (number_of(&export.episode), export.number));

    for export in exports {
        let output = (export.status == "done")
            .then(|| {
                export.upload.as_deref().and_then(|upload| {
                    output_of(board, None, None, Some(upload)).or_else(|| {
                        board.generations.iter().flat_map(|generation| generation.outputs.iter()).find(|output| output.id == upload)
                    })
                })
            })
            .flatten();
        let material = output.and_then(material_of_output);

        entries.push(Entry {
            id: export.key.clone(),
            category: Category::Films,
            name: format!("{} · v{}", episode_label(number_of(&export.episode)), export.number),
            poster: output.and_then(|output| output.image.clone()),
            video: true,
            size: output.map_or(0, |output| output.storage_bytes),
            state: match export.status.as_str() {
                "done" if material.is_some() => State::Ready,
                "done" => State::Missing,
                "failed" => State::Failed,
                _ => State::Pending,
            },
            material,
        });
    }

    if board.script.is_some() || board.episodes.iter().any(|item| !item.screenplay.trim().is_empty()) {
        entries.push(Entry {
            id: "script".into(),
            category: Category::Script,
            name: t("agent.export.script"),
            material: None,
            poster: None,
            video: false,
            size: markdown(board).len() as i64,
            state: State::Ready,
        });
    }

    entries
}

/// 导出用的 Markdown：剧本正文、世界观、分场剧本与每集故事板段落的附录
fn markdown(board: &Board) -> String {
    let script = board.script.clone().unwrap_or_default();
    let body = script.body.trim();
    let mut lines = vec![if body.is_empty() { format!("# {}", board.project.name) } else { body.to_owned() }];
    let worldview = script.worldview.trim();

    if !worldview.is_empty() {
        lines.push(String::new());
        lines.push(if worldview.starts_with('#') { worldview.to_owned() } else { format!("# Worldview\n\n{worldview}") });
    }

    crate::stages::script::append_screenplays(&mut lines, board);
    let mut episodes: Vec<_> = board.episodes.iter().collect();

    episodes.sort_by_key(|episode| episode.number);

    for episode in episodes {
        let mut shots: Vec<_> = board.shots.iter().filter(|shot| shot.episode == episode.key).collect();

        if shots.is_empty() {
            continue;
        }

        shots.sort_by_key(|shot| shot.number);
        lines.push(String::new());
        lines.push(format!(
            "## Storyboard · {}{}",
            episode_label(episode.number),
            if episode.title.is_empty() { String::new() } else { format!(" · {}", episode.title) }
        ));

        for shot in shots {
            let prompt = mentions_to_names(&shot.prompt, board);
            let references: Vec<String> = shot
                .assets
                .iter()
                .filter_map(|key| board.assets.iter().find(|asset| &asset.key == key).map(|asset| asset.name.clone()))
                .collect();
            let seconds = shot.seconds.round().max(0.0) as u64;
            let scene = if shot.scene.is_empty() { String::new() } else { format!(" · {}", shot.scene) };

            lines.extend([
                String::new(),
                format!("### SEG {}{scene} · {:02}:{:02}", two(shot.number), seconds / 60, seconds % 60),
                String::new(),
                prompt.trim().to_owned(),
            ]);

            if !references.is_empty() {
                lines.extend([String::new(), format!("References: {}", references.join(", "))]);
            }
        }
    }

    format!("{}\n", lines.join("\n"))
}

/// 提示词里的资产引用 `@[key]` 换成资产名称
fn mentions_to_names(text: &str, board: &Board) -> String {
    let mut out = String::new();
    let mut rest = text;

    while let Some(start) = rest.find("@[") {
        out.push_str(&rest[..start]);

        let after = &rest[start + 2..];
        let Some(end) = after.find(']') else {
            out.push_str(&rest[start..]);
            rest = "";
            break;
        };
        let key = &after[..end];

        if !key.is_empty() && key.chars().all(|char| char.is_ascii_lowercase() || char.is_ascii_digit()) {
            out.push_str(board.assets.iter().find(|asset| asset.key == key).map_or("", |asset| asset.name.as_str()));
        } else {
            out.push_str(&rest[start..start + 2 + end + 1]);
        }

        rest = &after[end + 1..];
    }

    out.push_str(rest);

    out
}

/// 文件名去掉路径分隔符与控制字符，补上原文件的扩展名
fn entry_name(name: &str, file: Option<&str>) -> String {
    let clean: String = name.chars().map(|char| if char < ' ' || "\\/:*?\"<>|".contains(char) { '_' } else { char }).collect();
    let clean = clean.trim();
    let clean = if clean.is_empty() { "file" } else { clean };
    let extension = match file {
        Some(file) => std::path::Path::new(file.split(['?', '#']).next().unwrap_or_default())
            .extension()
            .and_then(|value| value.to_str())
            .map(str::to_lowercase),
        None => Some("md".to_owned()),
    };

    match extension {
        Some(extension) => format!("{clean}.{extension}"),
        None => clean.to_owned(),
    }
}

/// ZIP 内重名的文件追加 ` (2)`、` (3)`……，不区分大小写
fn unique_names(names: Vec<String>) -> Vec<String> {
    let mut used: HashSet<String> = HashSet::new();

    names
        .into_iter()
        .map(|name| {
            let dot = name.rfind('.').filter(|dot| *dot > 0);
            let (stem, extension) = match dot {
                Some(dot) => (name[..dot].to_owned(), name[dot..].to_owned()),
                None => (name.clone(), String::new()),
            };
            let mut next = name;
            let mut suffix = 1;

            while used.contains(&next.to_lowercase()) {
                suffix += 1;
                next = format!("{stem} ({suffix}){extension}");
            }

            used.insert(next.to_lowercase());

            next
        })
        .collect()
}

fn format_bytes(bytes: i64) -> String {
    if bytes >= 1024 * 1024 {
        t_with("detail.bytes.mb", &[("value", format!("{:.1}", bytes as f64 / 1024.0 / 1024.0))])
    } else if bytes >= 1024 {
        t_with("detail.bytes.kb", &[("value", format!("{}", (bytes as f64 / 1024.0).round() as i64))])
    } else {
        t_with("detail.bytes.b", &[("value", bytes.to_string())])
    }
}

/// 所选文件合计超过 4 GiB 时不能打包
fn fits_zip(sizes: &[i64]) -> bool {
    let limit = 1i64 << 32;

    sizes.iter().all(|size| *size < limit) && sizes.iter().sum::<i64>() + sizes.len() as i64 * 2048 < limit
}

pub struct ExportCenter {
    store: Entity<AppStore>,
    entries: Vec<Entry>,
    filter: Option<Category>,
    selected: HashSet<String>,
    focus: FocusHandle,
}

impl ExportCenter {
    pub fn new(store: Entity<AppStore>, cx: &mut Context<Self>) -> Self {
        let board = store.read(cx).board.clone().unwrap_or_default();
        let entries = collect(&board);
        let posters: Vec<String> = entries.iter().filter_map(|entry| entry.poster.clone()).collect();

        store.update(cx, |store, cx| store.fetch_images(posters, cx));
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&store, |_, _, _: &ZipEvent, cx| cx.emit(ExportCenterEvent::Close)).detach();

        Self { store, entries, filter: None, selected: HashSet::new(), focus: cx.focus_handle() }
    }

    fn busy(&self, cx: &App) -> bool {
        self.store.read(cx).export.zip.is_some()
    }

    fn toggle(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.selected.remove(id) {
            self.selected.insert(id.to_owned());
        }

        cx.notify();
    }

    /// 体积超过 ZIP 上限时不打包；剧本与文件按选中的顺序写入
    fn export(&mut self, cx: &mut Context<Self>) {
        let chosen: Vec<&Entry> = self.entries.iter().filter(|entry| self.selected.contains(&entry.id)).collect();

        if chosen.is_empty() || self.busy(cx) {
            return;
        }

        if !fits_zip(&chosen.iter().map(|entry| entry.size).collect::<Vec<_>>()) {
            self.store.update(cx, |store, cx| store.notify_export(t("agent.export.tooLarge"), false, cx));

            return;
        }

        let board = self.store.read(cx).board.clone().unwrap_or_default();
        let project = {
            let name = board.project.name.trim();

            entry_name(if name.is_empty() { "Untitled" } else { name }, None).trim_end_matches(".md").to_owned()
        };
        let files: Vec<&&Entry> = chosen.iter().filter(|entry| entry.material.is_some()).collect();
        let mut names: Vec<String> =
            files.iter().map(|entry| entry_name(&entry.name, entry.material.as_ref().map(|material| material.file.as_str()))).collect();
        let mut zip: Vec<ZipFile> =
            files.iter().map(|entry| ZipFile { name: String::new(), material: entry.material.clone(), bytes: None }).collect();

        if chosen.iter().any(|entry| entry.category == Category::Script) {
            names.push(entry_name(&project, None));
            zip.push(ZipFile { name: String::new(), material: None, bytes: Some(markdown(&board).into_bytes()) });
        }

        for (file, name) in zip.iter_mut().zip(unique_names(names)) {
            file.name = name;
        }

        self.store.update(cx, |store, cx| store.export_zip(project, zip, cx));
    }
}

fn pill(id: SharedString, p: Palette, label: String, count: usize, active: bool) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(28.))
        .px(px(12.))
        .flex()
        .items_center()
        .gap(px(4.))
        .rounded(px(9.))
        .t_caption()
        .cursor_pointer()
        .when(active, |pill| pill.bg(p.primary).text_color(p.inverse))
        .when(!active, |pill| {
            pill.bg(p.surface)
                .text_color(p.secondary)
                .border_1()
                .border_color(p.border)
                .hover(|style| style.bg(p.surface_hover).text_color(p.primary))
        })
        .child(label)
        .child(count.to_string())
}

impl Render for ExportCenter {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let (images, progress) = {
            let source = self.store.read(cx);

            (source.images.clone(), source.export.zip)
        };
        let entity = cx.entity();
        let shown: Vec<Entry> =
            self.entries.iter().filter(|entry| self.filter.is_none_or(|filter| entry.category == filter)).cloned().collect();
        let chosen: Vec<&Entry> = self.entries.iter().filter(|entry| self.selected.contains(&entry.id)).collect();
        let total: i64 = chosen.iter().map(|entry| entry.size).sum();
        let exportable: HashSet<String> =
            self.entries.iter().filter(|entry| entry.state == State::Ready).map(|entry| entry.id.clone()).collect();
        let busy = progress.is_some();

        let filters = div().flex().flex_wrap().gap(px(8.)).px(px(24.)).children(FILTERS.into_iter().map(|filter| {
            let count = self.entries.iter().filter(|entry| filter.is_none_or(|category| entry.category == category)).count();
            let key = filter.map_or("all", Category::key);

            pill(SharedString::from(format!("filter-{key}")), p, t(&format!("agent.export.filters.{key}")), count, self.filter == filter)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.filter = filter;
                    cx.notify();
                }))
        }));

        let cell_width = 176.;
        let cell_height = cell_width * 9. / 16.;
        let cells = shown.iter().map(|entry| {
            let selected = self.selected.contains(&entry.id);
            let disabled = entry.state != State::Ready;
            let id = entry.id.clone();
            let group = SharedString::from(format!("cell-{}", entry.id));
            let status = match entry.state {
                State::Pending => Some(t("agent.export.pending")),
                State::Failed => Some(t("agent.export.failed")),
                State::Missing => Some(t("agent.export.missing")),
                State::Ready => None,
            };
            let second = status.unwrap_or_else(|| if entry.size > 0 { format_bytes(entry.size) } else { String::new() });
            let cover: AnyElement = if entry.category == Category::Script {
                div()
                    .w(px(cell_width))
                    .h(px(cell_height))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("terms", 20, p.secondary))
                    .into_any_element()
            } else if entry.poster.is_some() {
                thumb(&images, entry.poster.as_deref(), px(cell_width), px(cell_height))
            } else {
                div()
                    .w(px(cell_width))
                    .h(px(cell_height))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(if entry.video { "type-video" } else { "image-sparkle" }, 20, p.tertiary))
                    .into_any_element()
            };

            div()
                .id(SharedString::from(format!("entry-{}", entry.id)))
                .group(group.clone())
                .w(px(cell_width))
                .flex_none()
                .v_flex()
                .gap(px(8.))
                .when(disabled, |cell| cell.opacity(0.4))
                .when(!disabled, |cell| cell.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| this.toggle(&id, cx))))
                .child(
                    div()
                        .relative()
                        .w(px(cell_width))
                        .h(px(cell_height))
                        .rounded(px(8.))
                        .overflow_hidden()
                        .bg(p.surface_hover)
                        .child(cover)
                        .when(selected, |frame| {
                            frame.child(div().absolute().top_0().left_0().size_full().rounded(px(8.)).border(px(2.)).border_color(p.accent))
                        })
                        .when(!disabled, |frame| {
                            frame.child(
                                div()
                                    .absolute()
                                    .top(px(6.))
                                    .right(px(6.))
                                    .when(!selected, |mark| mark.invisible().group_hover(group.clone(), |style| style.visible()))
                                    .child(icon(
                                        if selected { "checkbox-checked" } else { "checkbox" },
                                        20,
                                        if selected { p.accent } else { p.on_image },
                                    )),
                            )
                        })
                        .when(entry.video && entry.state == State::Ready, |frame| {
                            frame.child(
                                div()
                                    .absolute()
                                    .bottom(px(6.))
                                    .left(px(6.))
                                    .size(px(20.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded_full()
                                    .bg(p.overlay_image)
                                    .child(icon("play", 12, p.on_image)),
                            )
                        }),
                )
                .child(
                    div()
                        .v_flex()
                        .min_w_0()
                        .child(div().truncate().t_caption().child(entry.name.clone()))
                        .child(div().h(px(16.)).truncate().t_tag().text_color(p.tertiary).child(second)),
                )
        });

        let grid: AnyElement = if shown.is_empty() {
            div()
                .h(px(160.))
                .flex()
                .items_center()
                .justify_center()
                .t_body()
                .text_color(p.tertiary)
                .child(t("agent.export.empty"))
                .into_any_element()
        } else {
            div().flex().flex_wrap().gap(px(16.)).children(cells).into_any_element()
        };

        let select_all = outline_button("export-select-all", p, t("agent.export.selectAll"), exportable.is_empty() || busy).when(
            !exportable.is_empty() && !busy,
            |button| {
                button.on_click(cx.listener(move |this, _, _, cx| {
                    this.selected = exportable.clone();
                    cx.notify();
                }))
            },
        );
        let cancel = outline_button("export-center-cancel", p, t("agent.workspace.cancel"), false)
            .on_click(cx.listener(|_, _, window, cx| leave_in(window, cx, |_, _, cx| cx.emit(ExportCenterEvent::Close))));
        let run_label = match progress {
            Some((done, total)) => format!("{done} / {total}"),
            None => t("agent.export.exportSelected"),
        };
        let run = solid_button("export-center-run", p, run_label, chosen.is_empty() || busy)
            .min_w(px(144.))
            .when(!chosen.is_empty() && !busy, |button| button.on_click(cx.listener(|this, _, _, cx| this.export(cx))));

        let body = div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|_, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    leave_in(window, cx, |_, _, cx| cx.emit(ExportCenterEvent::Close));
                }
            }))
            .v_flex()
            .child(
                div()
                    .h(px(64.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pr(px(16.))
                    .pl(px(24.))
                    .child(div().t_title().child(t("agent.export.title")))
                    .child(
                        div()
                            .id("export-center-close")
                            .size(px(36.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(10.))
                            .cursor_pointer()
                            .wash(p.surface_hover)
                            .child(icon("close", 20, p.primary))
                            .on_click(cx.listener(|_, _, window, cx| leave_in(window, cx, |_, _, cx| cx.emit(ExportCenterEvent::Close)))),
                    ),
            )
            .child(filters)
            .child(
                div().id("export-center-grid").mt(px(16.)).max_h(px(480.)).min_h_0().overflow_y_scroll().px(px(24.)).pb(px(4.)).child(grid),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(16.))
                    .p(px(24.))
                    .child(
                        div()
                            .t_caption()
                            .text_color(p.secondary)
                            .child(t_with("agent.export.selected", &[("count", chosen.len().to_string()), ("size", format_bytes(total))])),
                    )
                    .child(div().flex().items_center().gap(px(8.)).child(select_all).child(cancel).child(run)),
            );

        modal(window, p, 800., 24., 0., body, move |window, cx| {
            entity.update(cx, |this, cx| {
                if !this.busy(cx) {
                    leave_in(window, cx, |_, _, cx| cx.emit(ExportCenterEvent::Close))
                }
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Board, entry_name, fits_zip, mentions_to_names, unique_names};

    #[test]
    fn names_are_cleaned_and_made_unique() {
        assert_eq!(entry_name("a/b:c", Some("/api/files/x.MP4?v=1")), "a_b_c.mp4");
        assert_eq!(entry_name("  ", None), "file.md");
        assert_eq!(unique_names(vec!["a.png".into(), "A.png".into(), "a.png".into()]), vec!["a.png", "A (2).png", "a (3).png"]);
    }

    #[test]
    fn mentions_become_names() {
        let mut board = Board::default();

        board.assets.push(shotpoet_core::agent::Asset { key: "a1".into(), name: "林夏".into(), ..Default::default() });

        assert_eq!(mentions_to_names("@[a1] 撑伞 @[zz] @[", &board), "林夏 撑伞  @[");
    }

    #[test]
    fn zip_limit() {
        assert!(fits_zip(&[1 << 30, 1 << 30]));
        assert!(!fits_zip(&[1 << 31, 1 << 31]));
    }
}
