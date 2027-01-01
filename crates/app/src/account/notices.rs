//! 通知：站点公告与更新日志，宽 400、高 492 的弹层，可筛选未读与展开正文；已读记录存在本机

use std::collections::HashSet;

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::api::site::{Announcement, ChangelogEntry, Translation};

use crate::chat::time::parse_millis;
use crate::i18n::{self, t};
use crate::store::{AppStore, Load};
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::motion::{cubic_out, element_tween};
use crate::ui::popup::CellMap;
use crate::ui::{button, icon, segmented::segmented};

const WIDTH: f32 = 400.;
const HEIGHT: f32 = 492.;
/// 收起时的正文高度：两行
const BRIEF: f32 = 36.;
/// 一次读取的更新日志条数
const ENTRIES: u32 = 20;

#[derive(Clone)]
struct Notice {
    id: String,
    /// 更新日志，否则是公告
    release: bool,
    at: i64,
    title: String,
    body: String,
}

pub struct Notices {
    store: Entity<AppStore>,
    items: Load<Vec<Notice>>,
    unread: bool,
    opened: HashSet<String>,
    bodies: CellMap,
}

/// 当前语言的标题与正文，没有译文时用英文原文
fn localized(title: &str, body: &str, translations: &std::collections::HashMap<String, Translation>) -> (String, String) {
    translations
        .get(i18n::language().code())
        .filter(|text| !text.title.is_empty())
        .map_or_else(|| (title.to_owned(), plain(body)), |text| (text.title.clone(), plain(&text.body)))
}

/// 去掉 Markdown 标记：链接保留文字，列表项改为「·」
fn plain(body: &str) -> String {
    let mut lines = Vec::new();
    for line in body.lines() {
        let line = line.trim();
        let line = line.trim_start_matches('#').trim_start();
        let (mark, line) = match line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            Some(rest) => ("· ", rest),
            None => ("", line),
        };
        let mut text = String::from(mark);
        let mut rest = line;
        while let Some(start) = rest.find('[') {
            let Some(middle) = rest[start..].find("](").map(|at| at + start) else { break };
            let Some(end) = rest[middle..].find(')').map(|at| at + middle) else { break };
            text.push_str(rest[..start].trim_end_matches('!'));
            text.push_str(&rest[start + 1..middle]);
            rest = &rest[end + 1..];
        }
        text.push_str(rest);
        let text = text.replace("**", "").replace('`', "");
        if !text.is_empty() {
            lines.push(text);
        }
    }

    lines.join("\n")
}

/// 本机时区的 `2026.12.24  10:00`
fn stamp(millis: i64) -> String {
    use chrono::TimeZone as _;

    chrono::Local.timestamp_millis_opt(millis).single().map(|at| at.format("%Y.%m.%d  %H:%M").to_string()).unwrap_or_default()
}

fn announcement(item: Announcement) -> Notice {
    let published = item.published_at.or(item.starts_at).unwrap_or_default();
    let (title, body) = localized(&item.title, &item.body, &item.translations);

    Notice { id: format!("announcement/{}/{published}", item.id), release: false, at: parse_millis(&published).unwrap_or(0), title, body }
}

fn release(item: ChangelogEntry) -> Notice {
    let published = item.published_at.unwrap_or_else(|| format!("{}T00:00:00Z", item.date));
    let (title, body) = localized(&item.title, &item.body, &item.translations);

    Notice { id: format!("changelog/{}", item.slug), release: true, at: parse_millis(&published).unwrap_or(0), title, body }
}

impl Notices {
    pub fn new(store: Entity<AppStore>, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();

        Self { store, items: Load::Idle, unread: false, opened: HashSet::new(), bodies: CellMap::default() }
    }

    /// 打开弹层时读取，已有的内容在读取期间保留
    pub fn load(&mut self, cx: &mut Context<Self>) {
        if matches!(self.items, Load::Loading) {
            return;
        }
        if self.items.ready().is_none() {
            self.items = Load::Loading;
        }
        cx.notify();

        let client = self.store.read(cx).client.clone();
        cx.spawn(async move |this, cx| {
            let result =
                shotpoet_core::spawn(async move { tokio::join!(client.announcements(), client.changelog(0, Some(ENTRIES))) }).await;
            let _ = this.update(cx, |this, cx| {
                let (mut items, mut read) = (Vec::new(), false);
                if let Ok((announcements, changelog)) = result {
                    if let Ok(list) = announcements {
                        read = true;
                        items.extend(list.into_iter().map(announcement));
                    }
                    if let Ok(page) = changelog {
                        read = true;
                        items.extend(page.items.into_iter().map(release));
                    }
                }
                if read {
                    items.sort_by_key(|item| std::cmp::Reverse(item.at));
                    this.items = Load::Ready(items);
                } else if this.items.ready().is_none() {
                    this.items = Load::Failed;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.opened.remove(id) {
            self.opened.insert(id.to_owned());
            self.store.update(cx, |store, cx| store.mark_read([id.to_owned()], cx));
        }
        cx.notify();
    }

    fn card(&self, notice: &Notice, fresh: bool, p: Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let open = self.opened.contains(&notice.id);
        let id = |part: &str| SharedString::from(format!("notice-{part}-{}", notice.id));
        let t_open = element_tween(window, cx, id("open"), if open { 1. } else { 0. }, 280, cubic_out);
        let cell = self.bodies.get(&notice.id);
        let full = f32::from(cell.get().size.height).max(BRIEF);
        let (fill, ink, label) = if notice.release {
            (p.tertiary.opacity(0.14), p.secondary, "desktop.notice.release")
        } else {
            (p.accent.opacity(0.11), p.accent, "desktop.notice.announcement")
        };
        let key = notice.id.clone();

        div()
            .id(id("card"))
            .flex_none()
            .v_flex()
            .p(px(11.))
            .pb(px(15.))
            .rounded(px(12.))
            .bg(p.well())
            .border_1()
            .border_color(p.panel_border())
            .cursor_pointer()
            .hover(|card| card.border_color(p.border_strong))
            .child(
                div()
                    .h(px(20.))
                    .h_flex()
                    .items_center()
                    .gap(px(8.))
                    .t_caption()
                    .child(div().h(px(20.)).px(px(6.)).flex().items_center().rounded(px(6.)).bg(fill).text_color(ink).child(t(label)))
                    .child(div().tabular().text_color(p.tertiary).child(stamp(notice.at)))
                    .when(fresh, |line| line.child(div().size(px(6.)).rounded_full().bg(p.accent)))
                    .child(div().flex_1())
                    .child(div().text_color(p.secondary).child(t(if open { "desktop.notice.collapse" } else { "desktop.notice.expand" })))
                    .child(
                        icon("chevron-right", 16, p.tertiary)
                            .ml(px(-6.))
                            .with_transformation(Transformation::rotate(radians((0.5 - t_open) * std::f32::consts::PI))),
                    ),
            )
            .child(
                div()
                    .mt(px(8.))
                    .text_size(px(14.))
                    .line_height(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(!open, |title| title.truncate())
                    .child(notice.title.clone()),
            )
            .child(
                div().mt(px(6.)).h(px(BRIEF + (full - BRIEF) * t_open)).overflow_hidden().child(
                    div()
                        .relative()
                        .text_size(px(12.))
                        .line_height(px(18.))
                        .text_color(p.secondary)
                        .when(t_open == 0., |body| body.line_clamp(2).text_ellipsis())
                        .child(cell.track())
                        .child(notice.body.clone()),
                ),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(&key, cx)))
            .into_any_element()
    }

    fn blank(&self, text: &str, p: Palette) -> AnyElement {
        div()
            .flex_1()
            .v_flex()
            .items_center()
            .pt(px(102.))
            .child(img(if p.dark { "illustrations/bell-dark.webp" } else { "illustrations/bell-light.webp" }).w(px(114.)).h(px(104.)))
            .child(div().mt(px(24.)).t_body().text_color(p.primary).child(t(text)))
            .into_any_element()
    }
}

impl Render for Notices {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let items = self.items.ready().cloned().unwrap_or_default();
        let fresh: Vec<String> = {
            let shelf = &self.store.read(cx).shelf;
            items.iter().filter(|item| !shelf.read.contains(&item.id)).map(|item| item.id.clone()).collect()
        };
        let waiting = fresh.len();
        let view = cx.weak_entity();
        let unread = match waiting {
            0 => t("desktop.notice.unread"),
            count => format!("{}  {count}", t("desktop.notice.unread")),
        };
        let tabs = segmented(
            "notice-filter",
            vec![(false, t("desktop.notice.all").into()), (true, unread.into())],
            &self.unread,
            cx,
            move |value, _, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.unread = value;
                    cx.notify();
                });
            },
        );
        let shown: Vec<Notice> = items.iter().filter(|item| !self.unread || fresh.contains(&item.id)).cloned().collect();
        let content = match &self.items {
            Load::Failed => div()
                .flex_1()
                .v_flex()
                .items_center()
                .justify_center()
                .gap(px(12.))
                .t_body()
                .text_color(p.secondary)
                .child(t("desktop.notice.failed"))
                .child(button::outline("notice-retry", t("common.retry")).small().on_click(cx.listener(|this, _, _, cx| {
                    this.items = Load::Idle;
                    this.load(cx);
                })))
                .into_any_element(),
            Load::Ready(_) if shown.is_empty() => {
                self.blank(if self.unread { "desktop.notice.noUnread" } else { "desktop.notice.empty" }, p)
            }
            Load::Ready(_) => div()
                .id("notice-list")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .v_flex()
                .gap(px(8.))
                .px(px(16.))
                .pb(px(16.))
                .children(shown.iter().map(|item| self.card(item, fresh.contains(&item.id), p, window, cx)))
                .into_any_element(),
            _ => div()
                .flex_1()
                .v_flex()
                .gap(px(8.))
                .px(px(16.))
                .children((0..3usize).map(|index| {
                    div().h(px(118.)).flex_none().rounded(px(12.)).bg(p.alpha1).with_animation(
                        ("notice-skeleton", index),
                        Animation::new(std::time::Duration::from_millis(1400)).repeat(),
                        |element, t| element.opacity(0.55 + 0.45 * (1. - (t * 2. - 1.).abs())),
                    )
                }))
                .into_any_element(),
        };

        div()
            .id("notices")
            .w(px(WIDTH))
            .h(px(HEIGHT))
            .v_flex()
            .overflow_hidden()
            .rounded(px(20.))
            .bg(p.surface)
            .shadow(p.popover())
            .text_color(p.primary)
            .child(
                div()
                    .px(px(16.))
                    .pt(px(16.))
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .child(div().t_body().child(t("desktop.notice.title")))
                    .child(
                        div()
                            .id("notice-read-all")
                            .t_caption()
                            .text_color(p.secondary)
                            .when(waiting == 0, |action| action.opacity(0.42))
                            .when(waiting > 0, |action| {
                                action.cursor_pointer().hover(|action| action.text_color(p.primary)).on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        let ids = fresh.clone();
                                        this.store.update(cx, |store, cx| store.mark_read(ids, cx));
                                    },
                                ))
                            })
                            .child(t("desktop.notice.markAll")),
                    ),
            )
            .child(div().px(px(16.)).pt(px(8.)).pb(px(16.)).child(tabs))
            .child(content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn markdown_marks_are_removed() {
        assert_eq!(plain("## 标题\n\n- **粗体** 与 [链接](https://example.com/a) `代码`\n![图](b)"), "标题\n· 粗体 与 链接 代码\n图");
    }
}
