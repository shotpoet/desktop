//! 登录会话令牌保存在用户数据目录的 `session` 文件里（权限 0600），启动时不访问系统钥匙串；
//! 渠道的 API Key 仍存钥匙串，只在保存或使用凭证时访问

use std::{fs, io, io::Write as _, path::PathBuf};

use directories::ProjectDirs;

fn path() -> Option<PathBuf> {
    Some(ProjectDirs::from("ai", "shotpoet", "ShotPoet")?.data_dir().join("session"))
}

/// 读取保存的令牌，没有或为空时返回 `None`；调试构建可用环境变量 `SHOTPOET_SESSION` 直接给出令牌，不经浏览器登录
pub fn get() -> Option<String> {
    #[cfg(debug_assertions)]
    if let Some(token) = std::env::var("SHOTPOET_SESSION").ok().filter(|token| !token.is_empty()) {
        return Some(token);
    }

    let token = fs::read_to_string(path()?).ok()?;
    let token = token.trim();

    (!token.is_empty()).then(|| token.to_owned())
}

/// 保存令牌：先写临时文件再改名
pub fn set(token: &str) -> io::Result<()> {
    let file = path().ok_or_else(|| io::Error::other("no data directory"))?;
    fs::create_dir_all(file.parent().unwrap_or(&file))?;

    let temporary = file.with_extension("tmp");
    let mut handle = fs::File::create(&temporary)?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        handle.set_permissions(fs::Permissions::from_mode(0o600))?;
    }

    handle.write_all(token.as_bytes())?;
    handle.sync_all()?;
    fs::rename(&temporary, &file)
}

/// 删除保存的令牌，不存在时视为成功
pub fn remove() -> io::Result<()> {
    match path().map(fs::remove_file) {
        Some(Err(error)) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}
