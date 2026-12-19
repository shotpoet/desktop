//! 深链接协议 `shotpoet://` 的登记。
//!
//! - macOS：`Info.plist` 的 `CFBundleURLTypes` 由打包脚本写入，开发时用 `cx.register_url_scheme`；
//! - Windows：安装程序写注册表（`HKCU\Software\Classes\shotpoet`）；
//! - Linux：deb 安装 `.desktop`（`MimeType=x-scheme-handler/shotpoet`）；AppImage 没有安装步骤，由本模块在启动时把一份指向 `$APPIMAGE` 的 `.desktop` 写入用户目录并登记为协议处理程序。

/// AppImage 的 `.desktop` 内容：`Exec` 指向 AppImage 文件
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn appimage_desktop_entry(appimage: &str) -> String {
    let exec = appimage.replace('\\', "\\\\").replace('"', "\\\"").replace('`', "\\`").replace('$', "\\$");

    format!(
        "[Desktop Entry]\nType=Application\nName=ShotPoet\nExec=\"{exec}\" %U\nIcon=shotpoet\nCategories=AudioVideo;Video;\nMimeType=x-scheme-handler/shotpoet;\nStartupWMClass=ShotPoet\nTerminal=false\n"
    )
}

/// 在 AppImage 里运行时，登记协议处理程序（内容未变时不重复写）；其他情况什么也不做。失败不影响运行
pub fn register() {
    #[cfg(target_os = "linux")]
    if let Some(appimage) = std::env::var("APPIMAGE").ok().filter(|value| !value.is_empty()) {
        let _ = std::thread::Builder::new().name("shotpoet-protocol".into()).spawn(move || linux::register_appimage(&appimage));
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::{fs, path::PathBuf, process::Command};

    const ENTRY: &str = "shotpoet-appimage.desktop";
    const ICON: &[u8] = include_bytes!("../../../../packaging/icons/png/256x256.png");

    fn data_home() -> Option<PathBuf> {
        std::env::var_os("XDG_DATA_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
    }

    pub fn register_appimage(appimage: &str) {
        let Some(data) = data_home() else { return };
        let applications = data.join("applications");
        let entry = applications.join(ENTRY);
        let content = super::appimage_desktop_entry(appimage);

        if fs::read_to_string(&entry).is_ok_and(|current| current == content) {
            return;
        }

        let icons = data.join("icons/hicolor/256x256/apps");

        if fs::create_dir_all(&applications).is_err() || fs::write(&entry, content).is_err() {
            return;
        }

        if fs::create_dir_all(&icons).is_ok() {
            let _ = fs::write(icons.join("shotpoet.png"), ICON);
        }

        let _ = Command::new("xdg-mime").args(["default", ENTRY, "x-scheme-handler/shotpoet"]).status();
        let _ = Command::new("update-desktop-database").arg(&applications).status();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_entry_quotes_the_path() {
        let entry = appimage_desktop_entry("/home/a b/Shot\"Poet$.AppImage");

        assert!(entry.contains("Exec=\"/home/a b/Shot\\\"Poet\\$.AppImage\" %U\n"));
        assert!(entry.contains("MimeType=x-scheme-handler/shotpoet;"));
    }
}
