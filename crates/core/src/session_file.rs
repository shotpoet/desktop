//! 登录会话令牌保存在用户数据目录的 `session` 文件里（权限 0600），启动时不访问系统钥匙串；
//! 渠道的 API Key 仍存钥匙串，只在保存或使用凭证时访问

use std::{
    fs, io,
    io::Write as _,
    path::{Path, PathBuf},
};

use sha2::{Digest, Sha256};
use url::Url;

use crate::config;

/// 默认站点使用数据目录下的 `session`，其他站点按协议、域名和端口隔离
fn path(site: &Url) -> PathBuf {
    let root = crate::paths::data_dir();
    let origin = site.origin().ascii_serialization();
    if origin == config::DEFAULT_SITE {
        root.join("session")
    } else {
        root.join("sites").join(format!("{:x}", Sha256::digest(origin))).join("session")
    }
}

/// 读取保存的令牌，没有或为空时返回 `None`；调试构建可用环境变量 `SHOTPOET_SESSION` 直接给出令牌，不经浏览器登录
pub fn get() -> Option<String> {
    load(&config::site()).0
}

/// 返回令牌与是否同步本机文件，调试令牌只在进程内使用
pub(crate) fn load(site: &Url) -> (Option<String>, bool) {
    #[cfg(debug_assertions)]
    if let Some(token) = std::env::var("SHOTPOET_SESSION").ok().filter(|token| !token.is_empty()) {
        return (Some(token), false);
    }

    let token = fs::read_to_string(path(site)).ok().map(|text| text.trim().to_owned()).filter(|s| !s.is_empty());
    (token, true)
}

/// 同一数据目录的多个客户端共用写锁，检查当前令牌与删除文件在同一把锁内完成
fn lock(file: &Path) -> io::Result<fs::File> {
    let handle = fs::File::options().write(true).create(true).truncate(false).open(file.with_extension("lock"))?;
    handle.lock()?;
    Ok(handle)
}

/// 保存令牌：先写临时文件再改名
pub fn set(token: &str) -> io::Result<()> {
    save(&config::site(), token)
}

pub(crate) fn save(site: &Url, token: &str) -> io::Result<()> {
    let file = path(site);
    fs::create_dir_all(file.parent().unwrap_or(&file))?;
    let _lock = lock(&file)?;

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
    remove_if(&config::site(), None)
}

pub(crate) fn remove_if(site: &Url, token: Option<&str>) -> io::Result<()> {
    let file = path(site);
    if !file.try_exists()? {
        return Ok(());
    }
    let _lock = lock(&file)?;
    if let Some(token) = token {
        match fs::read_to_string(&file) {
            Ok(value) if value.trim() == token => {}
            Ok(_) => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        }
    }
    match fs::remove_file(file) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}
