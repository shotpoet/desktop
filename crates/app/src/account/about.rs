//! 关于：版本、许可证与开源致谢。名单随依赖、`packaging/engine/NOTICE.md` 与 `packaging/ffmpeg/NOTICE.md` 更新

use gpui_kit::base::StyledExt as _;
use gpui_kit::*;
use shotpoet_core::update::REPOSITORY;

use super::parts::{panel, section_title};
use crate::i18n::{t, t_with};
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::wash::Wash as _;
use crate::ui::{button, icon};

/// 开源项目的名称、`about.uses` 中的用途键、许可证与主页
struct Project(&'static str, &'static str, &'static str, &'static str);

/// `about.groups` 中的分组键与组内的项目
const PROJECTS: [(&str, &[Project]); 5] = [
    (
        "media",
        &[
            Project("Concat", "concat", "AGPL-3.0-or-later", "https://github.com/jub0t/Concat"),
            Project("FFmpeg", "ffmpeg", "LGPL-3.0", "https://ffmpeg.org"),
            Project("Bungee", "bungee", "MPL-2.0", "https://github.com/bungee-audio-stretch/bungee"),
            Project("CPAL", "cpal", "Apache-2.0", "https://github.com/RustAudio/cpal"),
            Project("PFFFT", "pffft", "FFTPACK", "https://bitbucket.org/jpommier/pffft"),
            Project("Eigen", "eigen", "MPL-2.0", "https://gitlab.com/libeigen/eigen"),
        ],
    ),
    (
        "interface",
        &[
            Project("GPUI", "gpui", "Apache-2.0", "https://github.com/zed-industries/gpui"),
            Project("GPUI Kit", "gpuiKit", "Apache-2.0", "https://github.com/longbridge/gpui-kit"),
            Project("Slint", "slint", "GPL-3.0", "https://github.com/slint-ui/slint"),
            Project("Skia", "skia", "BSD-3-Clause", "https://skia.org"),
            Project("rust-skia", "rustSkia", "MIT", "https://github.com/rust-skia/rust-skia"),
            Project("wgpu", "wgpu", "MIT / Apache-2.0", "https://github.com/gfx-rs/wgpu"),
            Project("resvg", "resvg", "MIT / Apache-2.0", "https://github.com/linebender/resvg"),
        ],
    ),
    (
        "intelligence",
        &[
            Project("ONNX Runtime", "onnx", "MIT", "https://github.com/microsoft/onnxruntime"),
            Project("ort", "ort", "MIT / Apache-2.0", "https://github.com/pykeio/ort"),
            Project("tract", "tract", "MIT / Apache-2.0", "https://github.com/sonos/tract"),
            Project("whisper.cpp", "whisperCpp", "MIT", "https://github.com/ggml-org/whisper.cpp"),
            Project("Whisper", "transcribe", "MIT", "https://github.com/openai/whisper"),
            Project("NVIDIA Parakeet", "transcribe", "CC BY 4.0", "https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3"),
            Project("Silero VAD", "vad", "MIT", "https://github.com/snakers4/silero-vad"),
            Project("DeepFilterNet", "denoise", "MIT", "https://github.com/Rikorose/DeepFilterNet"),
            Project("Beat This!", "beat", "MIT", "https://github.com/CPJKU/beat_this"),
            Project("Kokoro", "speech", "Apache-2.0", "https://huggingface.co/hexgrad/Kokoro-82M"),
            Project("Chatterbox", "speech", "MIT", "https://github.com/resemble-ai/chatterbox"),
            Project("Kyutai Pocket TTS", "speech", "CC BY 4.0", "https://github.com/kyutai-labs/pocket-tts"),
            Project("MediaPipe", "mediapipe", "Apache-2.0", "https://github.com/google-ai-edge/mediapipe"),
            Project("Robust Video Matting", "matting", "GPL-3.0", "https://github.com/PeterL1n/RobustVideoMatting"),
            Project("IS-Net", "objects", "Apache-2.0", "https://github.com/xuebinqin/DIS"),
            Project("SlimSAM", "brush", "Apache-2.0", "https://github.com/czg1225/SlimSAM"),
        ],
    ),
    (
        "foundation",
        &[
            Project("Rust", "rust", "MIT / Apache-2.0", "https://www.rust-lang.org"),
            Project("Tokio", "tokio", "MIT", "https://github.com/tokio-rs/tokio"),
            Project("reqwest", "reqwest", "MIT / Apache-2.0", "https://github.com/seanmonstar/reqwest"),
            Project("rustls", "rustls", "MIT / Apache-2.0 / ISC", "https://github.com/rustls/rustls"),
            Project("QuickJS-ng", "quickjs", "MIT", "https://github.com/quickjs-ng/quickjs"),
        ],
    ),
    (
        "material",
        &[
            Project("Source Han Serif", "serif", "OFL-1.1", "https://github.com/adobe-fonts/source-han-serif"),
            Project("Source Han Sans", "titleFonts", "OFL-1.1", "https://github.com/adobe-fonts/source-han-sans"),
            Project("ZCOOL KuaiLe", "titleFonts", "OFL-1.1", "https://github.com/google/fonts/tree/main/ofl/zcoolkuaile"),
            Project("ZCOOL QingKe HuangYou", "titleFonts", "OFL-1.1", "https://github.com/google/fonts/tree/main/ofl/zcoolqingkehuangyou"),
            Project("Smiley Sans", "titleFonts", "OFL-1.1", "https://github.com/atelier-anchor/smiley-sans"),
            Project("LXGW WenKai", "titleFonts", "OFL-1.1", "https://github.com/lxgw/LxgwWenKai"),
            Project("Ma Shan Zheng", "titleFonts", "OFL-1.1", "https://github.com/google/fonts/tree/main/ofl/mashanzheng"),
            Project("Zhi Mang Xing", "titleFonts", "OFL-1.1", "https://github.com/google/fonts/tree/main/ofl/zhimangxing"),
            Project("Long Cang", "titleFonts", "OFL-1.1", "https://github.com/google/fonts/tree/main/ofl/longcang"),
            Project("Douyin Sans", "titleFonts", "OFL-1.1", "https://github.com/bytedance/fonts"),
            Project("Tiejili", "titleFonts", "OFL-1.1", "https://github.com/Buernia/Tiejili"),
            Project("ChildFunSans", "titleFonts", "OFL-1.1", "https://github.com/Des-Magmeta/ChildFunSans"),
            Project("LXGW Marker Gothic", "titleFonts", "OFL-1.1", "https://github.com/lxgw/LxgwMarkerGothic"),
            Project("Zhuque Fangsong", "titleFonts", "OFL-1.1", "https://github.com/TrionesType/zhuque"),
            Project("Xiangcui Kesong", "titleFonts", "OFL-1.1", "https://github.com/Miiiller/Xiangcui-Kesong"),
            Project("Daoist Sigi Source", "titleFonts", "OFL-1.1", "https://github.com/Losketch/daoist-sigi-source"),
            Project("LXGW 975 Yuan", "titleFonts", "OFL-1.1", "https://github.com/lxgw/975Yuan"),
            Project("Xiaolai", "titleFonts", "OFL-1.1", "https://github.com/lxgw/kose-font"),
            Project("Fusion Pixel Font", "titleFonts", "OFL-1.1", "https://github.com/TakWolf/fusion-pixel-font"),
            Project("LibriVox", "recordings", "Public Domain", "https://librivox.org"),
            Project("Sou Jest", "photo", "Unsplash License", "https://unsplash.com/photos/2v921tlqdXE"),
        ],
    ),
];

pub(super) struct AboutPanel;

fn notice(path: &str) -> String {
    format!("https://github.com/{REPOSITORY}/blob/master/packaging/{path}/NOTICE.md")
}

fn row(project: &'static Project, p: Palette) -> impl IntoElement {
    let Project(name, usage, license, url) = project;

    div()
        .id(*name)
        .mx(px(-12.))
        .h(px(48.))
        .px(px(12.))
        .h_flex()
        .items_center()
        .gap(px(12.))
        .rounded(px(12.))
        .cursor_pointer()
        .wash(p.surface_hover)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(div().t_body_strong().truncate().child(*name))
                .child(div().t_caption().truncate().text_color(p.secondary).child(t(&format!("about.uses.{usage}")))),
        )
        .child(div().flex_none().t_caption().text_color(p.tertiary).child(*license))
        .child(icon("link-line", 16, p.tertiary))
        .on_click(move |_, _, cx| cx.open_url(url))
}

impl Render for AboutPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let link = |id: &'static str, label: &str, url: String| button::outline(id, t(label)).on_click(move |_, _, cx| cx.open_url(&url));

        panel("about")
            .child(section_title(t("account.tabs.about"), true, p))
            .child(
                div()
                    .mt(px(24.))
                    .h_flex()
                    .items_center()
                    .gap(px(12.))
                    .child(icon("logo", 48, p.primary))
                    .child(
                        div().flex_1().min_w_0().child(div().t_heading().child("ShotPoet")).child(
                            div()
                                .t_caption()
                                .text_color(p.secondary)
                                .child(t_with("about.version", &[("version", env!("CARGO_PKG_VERSION").to_owned())])),
                        ),
                    )
                    .child(link("about-releases", "whatsNew.title", format!("https://github.com/{REPOSITORY}/releases")))
                    .child(link("about-source", "about.source", format!("https://github.com/{REPOSITORY}"))),
            )
            .child(div().mt(px(16.)).t_caption().text_color(p.secondary).child(t("about.license")))
            .child(div().mt(px(40.)).child(section_title(t("about.thanks"), true, p)))
            .child(div().mt(px(16.)).t_body().text_color(p.secondary).child(t("about.thanksText")))
            .children(PROJECTS.iter().map(|(group, projects)| {
                div()
                    .mt(px(24.))
                    .child(div().mb(px(4.)).t_caption().text_color(p.tertiary).child(t(&format!("about.groups.{group}"))))
                    .children(projects.iter().map(|project| row(project, p)))
            }))
            .child(
                div()
                    .mt(px(24.))
                    .h_flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(link("about-notice", "about.notice", notice("engine")))
                    .child(link("about-ffmpeg", "about.ffmpeg", notice("ffmpeg"))),
            )
    }
}
