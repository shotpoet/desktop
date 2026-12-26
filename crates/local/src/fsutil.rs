//! 文件操作的公共部分：先写临时文件再改名、独占创建、路径的词法归一

use std::{
    io::ErrorKind,
    path::{Component, Path, PathBuf},
};

use serde::{Serialize, de::DeserializeOwned};
use tokio::{
    fs,
    io::{AsyncReadExt as _, AsyncWriteExt as _},
};

use crate::error::Result;

/// 随机字节转小写十六进制
pub fn random_hex(bytes: usize) -> String {
    (0..bytes).map(|_| format!("{:02x}", rand::random::<u8>())).collect()
}

/// 读取 JSON 文件，文件不存在时返回 `fallback`，其他读取或解析错误向上报告
pub async fn read_json<T: DeserializeOwned>(file: &Path, fallback: T) -> Result<T> {
    match fs::read(file).await {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(fallback),
        Err(error) => Err(error.into()),
    }
}

/// 先写临时文件再改名，写入中途退出不会留下半个文件
pub async fn write_text(file: &Path, text: &str) -> Result<()> {
    let mut name = file.as_os_str().to_owned();
    name.push(format!(".{}.tmp", random_hex(4)));
    let temporary = PathBuf::from(name);

    if !create_file(&temporary, text).await? {
        return Err(std::io::Error::from(ErrorKind::AlreadyExists).into());
    }

    if let Err(error) = fs::rename(&temporary, file).await {
        let _ = fs::remove_file(&temporary).await;
        return Err(error.into());
    }

    Ok(())
}

/// 发布写完的原件，保留已有的同名文件
pub async fn publish_file(temporary: &Path, target: &Path) -> std::io::Result<()> {
    match fs::symlink_metadata(target).await {
        Err(error) if error.kind() == ErrorKind::NotFound => fs::rename(temporary, target).await,
        Err(error) => Err(error),
        Ok(meta) if meta.is_file() && meta.len() == fs::metadata(temporary).await?.len() && same_contents(target, temporary).await? => {
            fs::remove_file(temporary).await
        }
        Ok(_) => Err(ErrorKind::AlreadyExists.into()),
    }
}

/// 另一台设备可能已写入同名文件，内容一致时才复用并补登记
pub(crate) async fn same_contents(target: &Path, temporary: &Path) -> std::io::Result<bool> {
    let mut existing = fs::File::open(target).await?;
    let mut downloaded = fs::File::open(temporary).await?;
    let mut left = vec![0; 64 * 1024];
    let mut right = vec![0; left.len()];
    loop {
        let n = existing.read(&mut left).await?;
        if n == 0 {
            return Ok(downloaded.read(&mut right).await? == 0);
        }
        downloaded.read_exact(&mut right[..n]).await?;
        if left[..n] != right[..n] {
            return Ok(false);
        }
    }
}

/// 按 `write_text` 写入缩进两格的 JSON
pub async fn write_json<T: Serialize>(file: &Path, value: &T) -> Result<()> {
    write_text(file, &serde_json::to_string_pretty(value)?).await
}

/// 独占创建文件并写入 `text`，文件已存在时返回 `false`；写入失败时删掉刚创建的文件
pub async fn create_file(file: &Path, text: &str) -> Result<bool> {
    let mut handle = match fs::OpenOptions::new().write(true).create_new(true).open(file).await {
        Ok(handle) => handle,
        Err(error) if error.kind() == ErrorKind::AlreadyExists => return Ok(false),
        Err(error) => return Err(error.into()),
    };

    let written = async {
        handle.write_all(text.as_bytes()).await?;
        handle.flush().await
    }
    .await;

    if let Err(error) = written {
        drop(handle);
        let _ = fs::remove_file(file).await;
        return Err(error.into());
    }

    Ok(true)
}

/// 词法归一：补成绝对路径，去掉 `.` 并折叠 `..`，不访问磁盘，与 Node 的 `path.resolve` 一致
pub fn normalize(path: &Path) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut result = PathBuf::new();

    for component in absolute.components() {
        match component {
            Component::ParentDir => {
                result.pop();
            }
            Component::CurDir => {}
            other => result.push(other.as_os_str()),
        }
    }

    result
}

/// `file` 在 `directory` 之内时返回相对路径；等于 `directory` 本身或越出时返回 `None`
pub fn inside(directory: &Path, file: &Path) -> Option<PathBuf> {
    let relative = normalize(file).strip_prefix(normalize(directory)).ok()?.to_path_buf();

    (!relative.as_os_str().is_empty()).then_some(relative)
}
