//! 系统的「减弱动态效果」设置：启动时与窗口重新激活时读取

use gpui_kit::App;
#[cfg(target_os = "linux")]
use gpui_kit::AppContext as _;

use crate::ui::motion::set_still;

/// 按系统设置开关动效
#[cfg(not(target_os = "linux"))]
pub fn follow(cx: &mut App) {
    set_still(reduced(), cx);
}

/// 按系统设置开关动效，由 `gsettings` 读取，没有这项设置时保持动效
#[cfg(target_os = "linux")]
pub fn follow(cx: &mut App) {
    let read = cx.background_spawn(async {
        std::process::Command::new("gsettings")
            .args(["get", "org.gnome.desktop.interface", "enable-animations"])
            .output()
            .is_ok_and(|output| output.stdout.starts_with(b"false"))
    });

    cx.spawn(async move |cx| {
        let still = read.await;
        cx.update(|cx| set_still(still, cx));
    })
    .detach();
}

#[cfg(target_os = "macos")]
fn reduced() -> bool {
    objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

#[cfg(windows)]
fn reduced() -> bool {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn SystemParametersInfoW(action: u32, param: u32, value: *mut std::ffi::c_void, flags: u32) -> i32;
    }

    const SPI_GETCLIENTAREAANIMATION: u32 = 0x1042;
    let mut enabled: i32 = 1;
    // SAFETY: `SPI_GETCLIENTAREAANIMATION` 向 `value` 写入一个 `BOOL`
    let read = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut enabled).cast(), 0) };

    read != 0 && enabled == 0
}
