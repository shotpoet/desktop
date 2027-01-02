//! 主题：颜色、阴影、圆角与字号，取值见 `DESIGN.md`；
//! 深浅色跟随系统，通过全局 `Theme` 读取，用 `cx.theme()` 取当前色板

use std::cell::Cell;

use gpui_kit::*;

#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub dark: bool,
    pub background: Rgba,
    pub surface: Rgba,
    pub surface_hover: Rgba,
    pub surface_pressed: Rgba,
    pub primary: Rgba,
    pub secondary: Rgba,
    pub tertiary: Rgba,
    pub disabled: Rgba,
    pub inverse: Rgba,
    pub on_image: Rgba,
    pub border: Rgba,
    pub border_strong: Rgba,
    pub accent: Rgba,
    pub warning: Rgba,
    pub success: Rgba,
    pub overlay_image: Rgba,
    pub alpha1: Rgba,
    pub alpha2: Rgba,
}

impl Palette {
    pub const LIGHT: Palette = Palette {
        dark: false,
        background: hex(0xF1EEE7),
        surface: hex(0xFAF8F3),
        surface_hover: hex(0xEAE5DC),
        surface_pressed: hex(0xE0D9CE),
        primary: hex(0x191816),
        secondary: hex(0x625F59),
        tertiary: hex(0x8C8880),
        disabled: hex(0xB6B0A7),
        inverse: hex(0xFFFFFF),
        on_image: hex(0xFFFFFF),
        border: hex(0xD3CDC2),
        border_strong: hex(0xBEB6AA),
        accent: hex(0xB84F3A),
        warning: hex(0xE5484D),
        success: hex(0x2E9B62),
        overlay_image: rgba_u32(0x0000007A),
        alpha1: rgba_u32(0x0000000A),
        alpha2: rgba_u32(0x00000014),
    };

    pub const DARK: Palette = Palette {
        dark: true,
        background: hex(0x0F0F0D),
        surface: hex(0x181714),
        surface_hover: hex(0x24231F),
        surface_pressed: hex(0x2D2B26),
        primary: hex(0xF1EEE7),
        secondary: hex(0xB7B2A8),
        tertiary: hex(0x88837A),
        disabled: hex(0x5E5B56),
        inverse: hex(0x0D0D0D),
        on_image: hex(0xFFFFFF),
        border: hex(0x302E29),
        border_strong: hex(0x46423B),
        accent: hex(0xD36A53),
        warning: hex(0xFF6369),
        success: hex(0x45B97C),
        overlay_image: rgba_u32(0x0000007A),
        alpha1: rgba_u32(0xFFFFFF0F),
        alpha2: rgba_u32(0xFFFFFF1A),
    };

    /// 剪辑台的深色板：面板比页面底色高一级，控件再高一级
    pub const STUDIO: Palette = Palette {
        surface: hex(0x24231F),
        surface_hover: hex(0x38352F),
        surface_pressed: hex(0x46423B),
        border: hex(0x46423B),
        border_strong: hex(0x5E5B56),
        ..Self::DARK
    };

    /// 跟随客户端外观的剪辑台与专业剪辑：深色用剪辑台的深色板，浅色不变
    pub fn desk(self) -> Self {
        if self.dark { Self::STUDIO } else { self }
    }

    /// 悬浮面板的底色：侧栏、创作区、搜索框与对话栏
    pub fn panel(&self) -> Rgba {
        if self.dark { Self::DARK.surface_hover } else { self.surface }
    }

    /// 悬浮面板的描边
    pub fn panel_border(&self) -> Rgba {
        if self.dark { self.border_strong } else { self.border }
    }

    /// 悬浮面板上选中项的底色：侧栏的当前页面与打开弹层的按钮
    pub fn chosen(&self) -> Rgba {
        if self.dark { Self::DARK.surface_pressed } else { self.surface_hover }
    }

    /// 嵌在悬浮面板里的凹槽底色
    pub fn well(&self) -> Rgba {
        self.background
    }

    /// 分段控件与页签里选中块的底色
    pub fn slider(&self) -> Rgba {
        if self.dark { Self::DARK.border_strong } else { self.surface }
    }

    /// 面板投影：侧栏与悬浮面板
    pub fn rail(&self) -> Vec<BoxShadow> {
        vec![shadow(0., 4., 40., 0., if self.dark { 0x0000007A } else { 0xEAE5DCFF })]
    }

    /// 顶栏标志的投影
    pub fn badge(&self) -> Vec<BoxShadow> {
        vec![shadow(0., 4., 20., 0., if self.dark { 0x00000066 } else { 0x00000014 })]
    }

    /// 画布的底色
    pub fn board(&self) -> Rgba {
        if self.dark { self.background } else { rgb(0xF3F0E9) }
    }

    /// 小地图的底色
    pub fn map(&self) -> Rgba {
        if self.dark { self.surface_hover } else { rgb(0xE6E4DF) }
    }

    /// 画布悬浮工具栏的投影
    pub fn tools(&self) -> Vec<BoxShadow> {
        vec![shadow(0., 5., 18., 0., if self.dark { 0x00000066 } else { 0xEAE5DCFF })]
    }

    /// 票券投影
    pub fn ticket(&self) -> Vec<BoxShadow> {
        vec![shadow(0., 10., 40., 0., if self.dark { 0x0000007A } else { 0xE0D9CEFF })]
    }

    /// 项目卡投影：`lift` 为悬停的进度
    pub fn sheet(&self, lift: f32) -> Vec<BoxShadow> {
        vec![shadow(0., 4. + 6. * lift, 20. + 8. * lift, 0., if self.dark { 0x0000007A } else { 0xE0D9CEFF })]
    }

    /// 画布节点的投影
    pub fn node(&self) -> Vec<BoxShadow> {
        let (far, near) = if self.dark { (0x00000066, 0x0000003D) } else { (0x00000014, 0x0000000A) };
        vec![shadow(0., 5., 18., 0., far), shadow(0., 2., 5., 0., near)]
    }

    /// 悬浮输入框的投影
    pub fn field(&self) -> Vec<BoxShadow> {
        vec![shadow(0., 4., 8., 0., if self.dark { 0x0000003D } else { 0x0000000D })]
    }

    /// 节点生成器的投影
    pub fn maker(&self) -> Vec<BoxShadow> {
        let (far, near) = if self.dark { (0x00000080, 0x0000003D) } else { (0x00000014, 0x0000000A) };
        vec![shadow(0., 9., 32., 0., far), shadow(0., 2., 9., 0., near)]
    }

    /// 图片与视频上的衬底
    pub fn shade(&self) -> Rgba {
        rgba(0x0000007A)
    }

    /// 弹层阴影：`--shadow-popover`
    pub fn popover(&self) -> Vec<BoxShadow> {
        if self.dark {
            vec![shadow(0., 4., 8., 0., 0x0000003D), shadow(0., 1., 2., 0., 0x0000003D), shadow(0., 0., 0., 1., 0xF1EEE714)]
        } else {
            vec![shadow(0., 4., 8., 0., 0x0000000D), shadow(0., 1., 2., 0., 0x0000000D), hairline()]
        }
    }

    /// 卡片的描边与浅投影：`--shadow-tile`
    pub fn tile(&self) -> Vec<BoxShadow> {
        if self.dark {
            vec![shadow(0., 1., 2., 0., 0x0000003D), shadow(0., 0., 0., 1., 0xF1EEE714)]
        } else {
            vec![shadow(0., 1., 2., 0., 0x0000000D), shadow(0., 0., 1., 0., 0x0000004D)]
        }
    }

    /// 对话框阴影：`--shadow-dialog`
    pub fn dialog(&self) -> Vec<BoxShadow> {
        if self.dark {
            vec![shadow(0., 20., 60., 0., 0x00000080), shadow(0., 1., 2., 0., 0x0000003D), shadow(0., 0., 0., 1., 0xF1EEE714)]
        } else {
            vec![shadow(0., 20., 60., 0., 0x0000001A), shadow(0., 1., 2., 0., 0x0000000D), hairline()]
        }
    }

    /// 缩略图的浅投影：`--shadow-thumb`
    pub fn thumb(&self) -> Vec<BoxShadow> {
        vec![shadow(0., 1., 2., 0., if self.dark { 0x00000066 } else { 0x1918160D })]
    }
}

const fn hex(value: u32) -> Rgba {
    // `Rgba` 的分量为 0 到 1 的浮点数，常量里用整数换算
    Rgba { r: ((value >> 16) & 0xFF) as f32 / 255.0, g: ((value >> 8) & 0xFF) as f32 / 255.0, b: (value & 0xFF) as f32 / 255.0, a: 1.0 }
}

const fn rgba_u32(value: u32) -> Rgba {
    Rgba {
        r: ((value >> 24) & 0xFF) as f32 / 255.0,
        g: ((value >> 16) & 0xFF) as f32 / 255.0,
        b: ((value >> 8) & 0xFF) as f32 / 255.0,
        a: (value & 0xFF) as f32 / 255.0,
    }
}

/// 浅色面板内侧 1px 的细描边，面板半透明时不显出底色
fn hairline() -> BoxShadow {
    BoxShadow { inset: true, ..shadow(0., 0., 0., 1., 0x00000014) }
}

fn shadow(x: f32, y: f32, blur: f32, spread: f32, color: u32) -> BoxShadow {
    BoxShadow { color: rgba(color).into(), offset: point(px(x), px(y)), blur_radius: px(blur), spread_radius: px(spread), inset: false }
}

/// 界面字体：macOS 用 SF Pro Text（与旧界面一致），其他平台用系统界面字体
pub const FONT: &str = if cfg!(target_os = "macos") { "SF Pro Text" } else { ".SystemUIFont" };

/// 标题字体：思源宋体的子集，随应用嵌入：Bold 用于标题，Regular 用于未选中的页签，Heavy 只含数字与拉丁字母；
/// 子集之外的字由系统字体补齐
pub const SERIF: &str = "ShotPoet Serif";

/// 票券上的时间用的等宽字体
const STAMP: &str = if cfg!(target_os = "macos") {
    "PT Mono"
} else if cfg!(windows) {
    "Consolas"
} else {
    "monospace"
};

/// 登记随应用嵌入的字体
pub fn load_fonts(cx: &App) {
    let fonts = ["Regular", "Bold", "Heavy"]
        .iter()
        .filter_map(|weight| cx.asset_source().load(&format!("fonts/ShotPoetSerif-{weight}.otf")).ok().flatten())
        .collect::<Vec<_>>();

    if let Err(error) = cx.text_system().add_fonts(fonts) {
        eprintln!("load fonts: {error}");
    }
}

/// 全局主题：深浅色跟随系统
#[derive(Clone, Copy)]
pub struct Theme(pub Palette);

impl Global for Theme {}

/// 用户选择的主题：浅色、深色或跟随系统，保存在用户数据目录的 `theme` 文件
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preference {
    Light,
    Dark,
    System,
}

impl Preference {
    pub const ALL: [Preference; 3] = [Preference::Light, Preference::Dark, Preference::System];

    pub fn code(self) -> &'static str {
        match self {
            Preference::Light => "light",
            Preference::Dark => "dark",
            Preference::System => "system",
        }
    }

    /// 菜单里的图标
    pub fn icon(self) -> &'static str {
        match self {
            Preference::Light => "theme-light",
            Preference::Dark => "theme-dark",
            Preference::System => "theme-system",
        }
    }

    fn from_code(code: &str) -> Self {
        match code.trim() {
            "light" => Preference::Light,
            "dark" => Preference::Dark,
            _ => Preference::System,
        }
    }
}

static PREFERENCE: std::sync::Mutex<Option<Preference>> = std::sync::Mutex::new(None);

fn preference_file() -> std::path::PathBuf {
    shotpoet_core::paths::data_dir().join("theme")
}

/// 当前保存的主题选择，没有保存时跟随系统
pub fn preference() -> Preference {
    let mut cached = PREFERENCE.lock().unwrap();

    *cached.get_or_insert_with(|| {
        std::fs::read_to_string(preference_file()).ok().map_or(Preference::System, |code| Preference::from_code(&code))
    })
}

/// 切换主题并保存选择，深浅色立即生效
pub fn set_preference(preference: Preference, appearance: WindowAppearance, cx: &mut App) {
    *PREFERENCE.lock().unwrap() = Some(preference);

    let file = preference_file();
    let _ = std::fs::create_dir_all(file.parent().unwrap_or(&file));
    let _ = std::fs::write(file, preference.code());

    cx.set_global(Theme::of(appearance));
    sync_components(cx);
    cx.refresh_windows();
}

impl Theme {
    /// 按用户的主题选择取色板，跟随系统时按窗口外观
    pub fn of(appearance: WindowAppearance) -> Self {
        Theme(match preference() {
            Preference::Light => Palette::LIGHT,
            Preference::Dark => Palette::DARK,
            Preference::System => match appearance {
                WindowAppearance::Dark | WindowAppearance::VibrantDark => Palette::DARK,
                _ => Palette::LIGHT,
            },
        })
    }
}

pub trait ThemeExt {
    fn theme(&self) -> Palette;
}

thread_local! {
    /// 正在绘制的局部色板
    static SCOPE: Cell<Option<Palette>> = const { Cell::new(None) };
    /// 组件库的输入框等取剪辑台色板
    static STUDIO: Cell<bool> = const { Cell::new(false) };
    /// 专业剪辑已打开，组件库的输入框等跟随客户端外观取色
    static DESK: Cell<bool> = const { Cell::new(false) };
}

impl ThemeExt for App {
    fn theme(&self) -> Palette {
        SCOPE.get().or_else(|| self.try_global::<Theme>().map(|theme| theme.0)).unwrap_or(Palette::LIGHT)
    }
}

/// 让组件库的输入框、提示与滚动条换成剪辑台色板，或还原为当前主题
pub fn set_studio(on: bool, cx: &mut App) {
    if STUDIO.replace(on) != on {
        sync_components(cx);
    }
}

/// 专业剪辑打开或关闭时，更换组件库的色板
pub fn set_desk(on: bool, cx: &mut App) {
    if DESK.replace(on) != on {
        sync_components(cx);
    }
}

/// 组件库固定使用剪辑台的深色板
pub fn studio() -> bool {
    STUDIO.get() && !DESK.get()
}

/// `child` 及其中的视图在布局与绘制期间用 `palette` 代替当前主题
pub fn scoped(palette: Palette, child: impl IntoElement) -> Scoped {
    Scoped { palette, child: child.into_any_element() }
}

pub struct Scoped {
    palette: Palette,
    child: AnyElement,
}

impl Scoped {
    fn run<R>(palette: Palette, run: impl FnOnce() -> R) -> R {
        let outer = SCOPE.replace(Some(palette));
        let result = run();

        SCOPE.set(outer);
        result
    }
}

impl Element for Scoped {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (Self::run(self.palette, || self.child.request_layout(window, cx)), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        Self::run(self.palette, || {
            self.child.prepaint(window, cx);
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        Self::run(self.palette, || self.child.paint(window, cx));
    }
}

/// 字号与行高：`text-body`、`text-caption` 等；`strong` 为 500 字重
pub trait Typography: Styled + Sized {
    /// 页面与区块标题：宋体，24/32
    fn t_display(self) -> Self {
        self.font_family(SERIF).text_size(px(24.)).line_height(px(32.)).font_weight(FontWeight::BOLD)
    }

    /// 一级页签：宋体 24/32，选中 Bold，未选 Regular
    fn t_tab(self, selected: bool) -> Self {
        self.t_display().font_weight(if selected { FontWeight::BOLD } else { FontWeight::NORMAL })
    }

    /// 统计数字：宋体 Heavy，24/32
    fn t_figure(self) -> Self {
        self.t_display().font_weight(FontWeight::BLACK)
    }

    /// 卡片名称：16/22
    fn t_name(self) -> Self {
        self.text_size(px(16.)).line_height(px(22.)).font_weight(FontWeight::SEMIBOLD)
    }

    fn t_headline(self) -> Self {
        self.text_size(px(24.)).line_height(px(32.)).font_weight(FontWeight::MEDIUM)
    }

    fn t_title(self) -> Self {
        self.text_size(px(18.)).line_height(px(24.)).font_weight(FontWeight::MEDIUM)
    }

    fn t_heading(self) -> Self {
        self.text_size(px(16.)).line_height(px(24.)).font_weight(FontWeight::SEMIBOLD)
    }

    fn t_lead(self) -> Self {
        self.text_size(px(16.)).line_height(px(24.)).font_weight(FontWeight::NORMAL)
    }

    fn t_body(self) -> Self {
        self.text_size(px(14.)).line_height(px(20.)).font_weight(FontWeight::NORMAL)
    }

    fn t_body_strong(self) -> Self {
        self.text_size(px(14.)).line_height(px(20.)).font_weight(FontWeight::MEDIUM)
    }

    fn t_small(self) -> Self {
        self.text_size(px(13.)).line_height(px(18.)).font_weight(FontWeight::NORMAL)
    }

    fn t_caption(self) -> Self {
        self.text_size(px(12.)).line_height(px(16.)).font_weight(FontWeight::NORMAL)
    }

    fn t_caption_strong(self) -> Self {
        self.text_size(px(12.)).line_height(px(16.)).font_weight(FontWeight::MEDIUM)
    }

    fn t_tag(self) -> Self {
        self.text_size(px(11.)).line_height(px(12.)).font_weight(FontWeight::NORMAL)
    }

    /// 票券上的时间：等宽字体 12/16
    fn t_stamp(self) -> Self {
        self.font_family(STAMP).text_size(px(12.)).line_height(px(16.)).font_weight(FontWeight::NORMAL)
    }

    /// 等宽数字：`tabular-nums`
    fn tabular(self) -> Self {
        self.font_features(FontFeatures(std::sync::Arc::new(vec![("tnum".to_owned(), 1)])))
    }

    fn t_label(self) -> Self {
        self.text_size(px(10.)).line_height(px(12.)).font_weight(FontWeight::NORMAL)
    }
}

impl<T: Styled + Sized> Typography for T {}

/// 把品牌色板同步给 gpui-component 的主题，让它的按钮、对话框、菜单与输入框随品牌配色
pub fn sync_components(cx: &mut App) {
    use gpui_kit::component::{Theme as Components, ThemeMode};

    let palette = match (DESK.get(), STUDIO.get()) {
        (true, _) => cx.theme().desk(),
        (_, true) => Palette::STUDIO,
        _ => cx.theme(),
    };
    Components::change(if palette.dark { ThemeMode::Dark } else { ThemeMode::Light }, None, cx);

    Components::update(cx, |theme| apply_palette(theme, palette));
}

fn apply_palette(theme: &mut gpui_kit::component::Theme, palette: Palette) {
    let c = |color: Rgba| -> Hsla { color.into() };
    let colors = &mut theme.colors;

    colors.background = c(palette.surface);
    colors.foreground = c(palette.primary);
    colors.border = c(palette.border);
    colors.input = c(palette.border);
    colors.primary = c(palette.primary);
    colors.primary_hover = c(palette.primary).opacity(0.88);
    colors.primary_active = c(palette.primary).opacity(0.8);
    colors.primary_foreground = c(palette.inverse);
    colors.secondary = c(palette.surface_hover);
    colors.secondary_hover = c(palette.surface_pressed);
    colors.secondary_active = c(palette.surface_pressed);
    colors.secondary_foreground = c(palette.primary);
    colors.muted = c(palette.surface_hover);
    colors.muted_foreground = c(palette.tertiary);
    colors.accent = c(palette.alpha1);
    colors.accent_foreground = c(palette.primary);
    colors.popover = c(palette.surface);
    colors.popover_foreground = c(palette.primary);
    colors.ring = c(palette.accent);
    colors.link = c(palette.accent);
    colors.danger = c(palette.warning);
    colors.success = c(palette.success);
    colors.list_hover = c(palette.alpha1);
    colors.list_active = c(palette.alpha2);
    colors.selection = c(palette.accent).opacity(0.25);
    colors.caret = c(palette.primary);
    colors.scrollbar_thumb = c(palette.alpha2);
    colors.title_bar = c(palette.background);
    colors.sidebar = c(palette.surface_hover);
    colors.switch = c(palette.border_strong);

    theme.radius = px(8.);
    theme.radius_lg = px(12.);
}
