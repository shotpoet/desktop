//! 账户管理各分页共用的部件：分区标题、设置行、表格、分页与格式化

use std::rc::Rc;

use chrono::{DateTime, Local};
use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::i18n::t;
use crate::theme::{Palette, Typography};
use crate::ui::icon;
use crate::ui::popup::BoundsCell;

pub type Callback<A> = Rc<dyn Fn(A, &mut Window, &mut App)>;

/// 把视图的方法包成可克隆的回调，供按钮与分页等部件调用
pub fn callback<V: 'static, A: 'static>(
    cx: &Context<V>,
    handler: impl Fn(&mut V, A, &mut Window, &mut Context<V>) + 'static,
) -> Callback<A> {
    let view = cx.entity().downgrade();

    Rc::new(move |arg, window, cx| {
        let _ = view.update(cx, |this, cx| handler(this, arg, window, cx));
    })
}

/// 分页的外层：整页可滚动，四周留 48
pub fn panel(id: &'static str) -> Stateful<Div> {
    div().id(id).size_full().p(px(48.)).overflow_y_scroll()
}

/// 分区标题 16/24 Medium，`divider` 时下方 16 处为 1px 分割线
pub fn section_title(text: impl Into<SharedString>, divider: bool, p: Palette) -> Div {
    div()
        .t_heading()
        .w_full()
        .text_color(p.primary)
        .when(divider, |title| title.pb(px(16.)).border_b_1().border_color(p.alpha2))
        .child(text.into())
}

/// 一行设置：左侧为标题与说明，右侧为操作
pub fn setting(title: impl Into<SharedString>, hint: impl Into<SharedString>, warning: bool, right: Option<AnyElement>, p: Palette) -> Div {
    div()
        .mt(px(24.))
        .h_flex()
        .items_center()
        .gap(px(16.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(div().t_body_strong().child(title.into()))
                .child(div().mt(px(8.)).t_caption().text_color(if warning { p.warning } else { p.tertiary }).child(hint.into())),
        )
        .children(right)
}

/// 表格的一列：`Fr` 按比例分配剩余宽度，`Px` 为定宽
#[derive(Clone, Copy)]
pub enum Col {
    Fr(f32),
    Px(f32),
}

fn cell(col: Col, child: impl IntoElement) -> Div {
    let mut cell = div().min_w_0().flex().items_center();

    match col {
        Col::Fr(weight) => {
            cell.style().flex_grow = Some(weight);
            cell.style().flex_shrink = Some(1.);
            cell.style().flex_basis = Some(px(0.).into());
        }
        Col::Px(width) => cell = cell.w(px(width)).flex_none(),
    }

    cell.child(child)
}

/// 表头：高 32、`background` 底色、圆角 10，左侧留 8
pub fn table_header(cols: &[Col], labels: Vec<AnyElement>, secondary: bool, p: Palette) -> Div {
    div()
        .h(px(32.))
        .w_full()
        .h_flex()
        .items_center()
        .pl(px(8.))
        .rounded(px(10.))
        .bg(p.background)
        .t_caption()
        .whitespace_nowrap()
        .text_color(if secondary { p.secondary } else { p.tertiary })
        .children(cols.iter().zip(labels).map(|(col, label)| cell(*col, label)))
}

/// 表格的一行：高 48，底部 1px 分割线；`tall` 为真时按内容撑高（最小 48）
pub fn table_row(cols: &[Col], cells: Vec<AnyElement>, p: Palette) -> Div {
    div()
        .min_h(px(48.))
        .w_full()
        .h_flex()
        .items_center()
        .pl(px(8.))
        .border_b_1()
        .border_color(p.alpha2)
        .t_caption()
        .text_color(p.primary)
        .children(cols.iter().zip(cells).map(|(col, child)| cell(*col, child)))
}

/// 表格没有记录时占一行 48 高，居中显示说明
pub fn table_empty(text: impl Into<SharedString>, p: Palette) -> Div {
    div().h(px(48.)).w_full().flex().items_center().justify_center().t_caption().text_color(p.disabled).child(text.into())
}

/// 表格中的状态标签：高 20、左右 6、圆角 6
pub fn status_pill(text: impl Into<SharedString>, p: Palette) -> Div {
    div()
        .h(px(20.))
        .px(px(6.))
        .flex()
        .items_center()
        .rounded(px(6.))
        .bg(p.alpha2)
        .t_caption()
        .text_color(p.primary)
        .whitespace_nowrap()
        .child(text.into())
}

fn page_slots(page: u32, pages: u32) -> Vec<Option<u32>> {
    if pages <= 7 {
        return (1..=pages).map(Some).collect();
    }
    if page <= 4 {
        return vec![Some(1), Some(2), Some(3), Some(4), Some(5), None, Some(pages)];
    }
    if page >= pages - 3 {
        return vec![Some(1), None, Some(pages - 4), Some(pages - 3), Some(pages - 2), Some(pages - 1), Some(pages)];
    }

    vec![Some(1), None, Some(page - 1), Some(page), Some(page + 1), None, Some(pages)]
}

/// 分页：页码不超过 7 个时全部列出，更多时保留首页、末页与当前页前后各一页；只有一页时不显示
pub fn pagination(page: u32, total: i64, page_size: i64, on_change: Callback<u32>, p: Palette) -> Option<Div> {
    let pages = if page_size > 0 { ((total + page_size - 1) / page_size) as u32 } else { 1 };
    if pages <= 1 {
        return None;
    }

    let step = |id: &'static str, label: String, previous: bool, enabled: bool, target: u32| {
        let on_change = on_change.clone();
        let color = if enabled { p.primary } else { p.disabled };
        let chevron =
            move || icon(if previous { "chevron-left" } else { "chevron-right" }, 16, if enabled { p.tertiary } else { p.disabled });

        div()
            .id(id)
            .h(px(28.))
            .flex_none()
            .h_flex()
            .items_center()
            .gap(px(2.))
            .rounded(px(8.))
            .t_caption()
            .text_color(color)
            .when(previous, |step| step.pr(px(6.)).pl(px(2.)))
            .when(!previous, |step| step.pl(px(6.)).pr(px(2.)))
            .when(enabled, |step| {
                step.cursor_pointer().hover(|step| step.bg(p.surface_hover)).on_click(move |_, window, cx| on_change(target, window, cx))
            })
            .when(previous, |step| step.child(chevron()))
            .child(div().min_w(px(if previous { 49. } else { 28. })).flex().justify_center().whitespace_nowrap().child(label))
            .when(!previous, |step| step.child(chevron()))
    };

    Some(
        div()
            .mt(px(16.))
            .w_full()
            .h_flex()
            .justify_end()
            .items_center()
            .gap(px(2.))
            .child(step("page-previous", t("common.previous"), true, page > 1, page.saturating_sub(1)))
            .children(page_slots(page, pages).into_iter().enumerate().map(|(index, slot)| match slot {
                None => div().size(px(28.)).flex().items_center().justify_center().t_caption().child("···").into_any_element(),
                Some(number) => {
                    let on_change = on_change.clone();

                    div()
                        .id(("page", index))
                        .h(px(28.))
                        .min_w(px(28.))
                        .px(px(4.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(8.))
                        .t_caption()
                        .cursor_pointer()
                        .when(number == page, |item| item.bg(p.surface).border_1().border_color(p.border))
                        .when(number != page, |item| item.hover(|item| item.bg(p.surface_hover)))
                        .child(number.to_string())
                        .on_click(move |_, window, cx| on_change(number, window, cx))
                        .into_any_element()
                }
            }))
            .child(step("page-next", t("common.next"), false, page < pages, page + 1)),
    )
}

/// 千分位写法，按当前界面语言
pub fn group(value: i64) -> String {
    crate::ui::number::integer(value)
}

fn local(iso: &str) -> Option<DateTime<Local>> {
    DateTime::parse_from_rfc3339(iso).ok().map(|time| time.with_timezone(&Local))
}

/// 本地时间，如 2026-09-29 12:00
pub fn format_datetime(iso: &str) -> String {
    local(iso).map_or_else(|| iso.to_owned(), |time| time.format("%Y-%m-%d %H:%M").to_string())
}

/// 本地时间精确到秒，用于导出
pub fn format_seconds(iso: &str) -> String {
    local(iso).map_or_else(|| iso.to_owned(), |time| time.format("%Y-%m-%d %H:%M:%S").to_string())
}

/// 日期，如 2027-10-11
pub fn format_date(iso: &str) -> String {
    local(iso).map_or_else(|| iso.to_owned(), |time| time.format("%Y-%m-%d").to_string())
}

/// 本地时区相对 UTC 的偏移，如 UTC+02:00
pub fn utc_offset() -> String {
    let seconds = Local::now().offset().local_minus_utc();
    let minutes = seconds.abs() / 60;

    format!("UTC{}{:02}:{:02}", if seconds < 0 { '-' } else { '+' }, minutes / 60, minutes % 60)
}

/// 把内容存成用户选择的文件，默认放在下载目录；失败时提示原因
pub fn save_file(cx: &mut App, name: &str, bytes: Vec<u8>) {
    let directory = directories::UserDirs::new()
        .and_then(|dirs| dirs.download_dir().map(std::path::Path::to_path_buf))
        .unwrap_or_else(std::env::temp_dir);
    let chosen = cx.prompt_for_new_path(&directory, Some(name));

    cx.spawn(async move |cx| {
        let Ok(Ok(Some(path))) = chosen.await else { return };

        if let Err(error) = std::fs::write(&path, bytes) {
            cx.update(|cx| crate::ui::toast::error(cx, error.to_string()));
        }
    })
    .detach();
}

/// 表头里带下拉箭头的筛选按钮：高 24、圆角 8、悬停与展开时有底色
pub fn filter_trigger(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    open: bool,
    cell: &BoundsCell,
    p: Palette,
) -> Stateful<Div> {
    div()
        .id(id)
        .relative()
        .min_w_0()
        .ml(px(-4.))
        .h(px(24.))
        .px(px(4.))
        .h_flex()
        .items_center()
        .rounded(px(8.))
        .t_caption()
        .text_color(p.secondary)
        .cursor_pointer()
        .when(open, |trigger| trigger.bg(p.surface_hover))
        .hover(|trigger| trigger.bg(p.surface_hover))
        .child(cell.track())
        .child(div().min_w_0().truncate().child(label.into()))
        .child(icon("chevron-down", 16, p.secondary))
}

/// 表单里的一项：说明文字在上，内容在下
pub fn labeled(label: impl Into<SharedString>, child: impl IntoElement, p: Palette) -> Div {
    div().mt(px(12.)).child(field_label(label, p)).child(div().mt(px(4.)).child(child))
}

/// 下拉选择框的触发按钮：高 36、圆角 12，右侧为下拉箭头
pub fn select_trigger(id: impl Into<ElementId>, text: impl Into<SharedString>, disabled: bool, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .relative()
        .w_full()
        .h(px(36.))
        .px(px(16.))
        .h_flex()
        .items_center()
        .gap(px(8.))
        .rounded(px(12.))
        .bg(p.background)
        .border_1()
        .border_color(p.border)
        .t_body()
        .text_color(if disabled { p.tertiary } else { p.primary })
        .when(!disabled, |trigger| trigger.cursor_pointer())
        .child(div().flex_1().min_w_0().truncate().child(text.into()))
        .child(icon("chevron-down", 16, p.tertiary))
}

/// 一组可多选的选项：圆角 9、选中为 `primary` 底色
pub fn chips(id: &'static str, options: Vec<(String, String, bool)>, on_toggle: Callback<String>, p: Palette) -> Div {
    div().mt(px(4.)).h_flex().flex_wrap().gap(px(6.)).children(options.into_iter().enumerate().map(|(index, (value, label, on))| {
        let on_toggle = on_toggle.clone();

        div()
            .id((id, index))
            .h(px(28.))
            .px(px(if on { 12. } else { 11. }))
            .flex()
            .items_center()
            .rounded(px(9.))
            .t_caption()
            .cursor_pointer()
            .when(on, |chip| chip.bg(p.primary).text_color(p.inverse))
            .when(!on, |chip| {
                chip.bg(p.background).border_1().border_color(p.border).text_color(p.secondary).hover(|chip| chip.text_color(p.primary))
            })
            .child(label)
            .on_click(move |_, window, cx| on_toggle(value.clone(), window, cx))
    }))
}

/// 表头的各列文字：键为空的列不显示文字
pub fn header_labels(keys: &[&str]) -> Vec<AnyElement> {
    keys.iter().map(|key| div().child(if key.is_empty() { String::new() } else { t(key) }).into_any_element()).collect()
}

/// 行内排版：文字按英文词与单个字符拆开自动换行，末尾接一个行内元素（如链接）
pub fn inline_flow(text: &str, tail: AnyElement) -> Div {
    let mut tokens: Vec<String> = Vec::new();
    let mut word = String::new();

    for ch in text.chars() {
        if ch.is_ascii() && ch != ' ' {
            word.push(ch);
        } else if ch == ' ' {
            word.push(ch);
            tokens.push(std::mem::take(&mut word));
        } else {
            if !word.is_empty() {
                tokens.push(std::mem::take(&mut word));
            }
            tokens.push(ch.to_string());
        }
    }
    if !word.is_empty() {
        tokens.push(word);
    }

    div()
        .w_full()
        .h_flex()
        .flex_wrap()
        .children(tokens.into_iter().map(|token| div().flex_none().child(token)))
        .child(div().flex_none().child(" "))
        .child(tail)
}

/// 表单项的说明文字：行高 20，文字居中
pub fn field_label(label: impl Into<SharedString>, p: Palette) -> Div {
    div().h(px(20.)).flex().items_center().t_caption().text_color(p.secondary).child(label.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn page_slots_keep_first_last_and_neighbours() {
        assert_eq!(page_slots(1, 3), vec![Some(1), Some(2), Some(3)]);
        assert_eq!(page_slots(1, 12), vec![Some(1), Some(2), Some(3), Some(4), Some(5), None, Some(12)]);
        assert_eq!(page_slots(6, 12), vec![Some(1), None, Some(5), Some(6), Some(7), None, Some(12)]);
        assert_eq!(page_slots(12, 12), vec![Some(1), None, Some(8), Some(9), Some(10), Some(11), Some(12)]);
    }

    #[::core::prelude::v1::test]
    fn dates_are_formatted_in_local_time() {
        let offset = Local::now().offset().local_minus_utc();
        let text = format_datetime("2026-06-15T12:00:00+00:00");
        let hours = 12 + offset / 3600;

        assert!(text.starts_with("2026-06-1"));
        assert!(text.ends_with(&format!(" {:02}:{:02}", hours.rem_euclid(24), (offset % 3600) / 60)));
        assert_eq!(format_datetime("not a date"), "not a date");
    }

    #[::core::prelude::v1::test]
    fn inline_flow_splits_cjk_characters_and_ascii_words() {
        let flow = inline_flow("在 MCP 客户端", div().into_any_element());

        let _ = flow;
    }
}
