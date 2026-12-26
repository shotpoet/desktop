//! 按 SMB 服务端和共享路径匹配已挂载的目录，不依赖本机卷名

use std::path::{Path, PathBuf};

pub(super) struct Share {
    host: String,
    parts: Vec<String>,
}

struct Mount {
    share: Share,
    root: PathBuf,
}

// URL 中的加号是文件名的一部分。挂载表中的空格和反斜杠可写为八进制转义
fn decode(value: &str, marker: u8) -> Option<String> {
    let mut text = Vec::with_capacity(value.len());
    let mut bytes = value.bytes();
    let (radix, digits) = if marker == b'%' { (16, 2) } else { (8, 3) };
    while let Some(mut ch) = bytes.next() {
        if ch == marker {
            ch = 0;
            for _ in 0..digits {
                let n = char::from(bytes.next()?).to_digit(radix)?;
                ch = ch.checked_mul(radix as u8)?.checked_add(n as u8)?;
            }
        }
        text.push(ch);
    }
    String::from_utf8(text).ok().filter(|s| !s.chars().any(char::is_control))
}

fn parts(path: &str, encoded: bool) -> Option<Vec<String>> {
    let path = path.trim_end_matches('/');
    if path.is_empty() {
        return Some(vec![]);
    }
    path.split('/')
        .map(|s| {
            let part = if encoded { decode(s, b'%')? } else { s.to_owned() };
            (!matches!(part.as_str(), "" | "." | "..") && !part.contains(['/', '\\'])).then_some(part)
        })
        .collect()
}

impl Share {
    // 从原始 URL 检查路径中的点段
    pub(super) fn parse(input: &str) -> Option<Self> {
        let (_, address) = input.split_once("://")?;
        let (host, path) = address.split_once('/').unwrap_or((address, ""));
        if host.is_empty() || host.contains(['@', '%', '\\']) || input.chars().any(char::is_control) {
            return None;
        }
        Some(Self { host: host.to_owned(), parts: parts(path, true)? })
    }

    fn mounted(source: &str, encoded: bool) -> Option<Self> {
        let (authority, path) = source.strip_prefix("//")?.split_once('/')?;
        let host = authority.rsplit('@').next()?.to_owned();
        let parts = parts(path, encoded)?;
        (!host.is_empty() && !parts.is_empty()).then_some(Self { host, parts })
    }

    fn resolve(&self, mounts: impl Iterator<Item = Mount>) -> Option<(PathBuf, PathBuf)> {
        let share = self.parts.first()?;
        let server = |s: &str| s.strip_suffix(":445").unwrap_or(s).to_ascii_lowercase();
        let host = server(&self.host);
        let mut matches = mounts.filter_map(|m| {
            let prefix = &m.share.parts;
            if server(&m.share.host) != host
                || !share.eq_ignore_ascii_case(prefix.first()?)
                || !self.parts[1..].starts_with(&prefix[1..])
                || !m.root.is_absolute()
            {
                return None;
            }
            let mut target = m.root.clone();
            target.extend(&self.parts[prefix.len()..]);
            Some((m.root, target))
        });
        let one = matches.next()?;
        matches.next().is_none().then_some(one)
    }

    pub(super) fn directory(&self) -> Result<Option<PathBuf>, ()> {
        if self.parts.is_empty() {
            return Ok(None);
        }
        let Some((mount, target)) = self.resolve(mounts().into_iter()) else { return Ok(None) };
        let path = checked_directory(&mount, &target)?;
        // 解析子目录期间卸载的共享可能留下同名的本地目录
        if self.resolve(mounts().into_iter()) != Some((mount, target)) {
            return Err(());
        }
        Ok(Some(path))
    }
}

// 路径内的符号链接不能把资源库指到共享目录之外，子挂载也不当作同一共享
fn checked_directory(mount: &Path, target: &Path) -> Result<PathBuf, ()> {
    use std::os::unix::fs::MetadataExt;
    let root = mount.canonicalize().map_err(|_| ())?;
    let path = target.canonicalize().map_err(|_| ())?;
    if !path.starts_with(&root) {
        return Err(());
    }
    let dir = path.metadata().map_err(|_| ())?;
    if !dir.is_dir() || dir.dev() != root.metadata().map_err(|_| ())?.dev() {
        return Err(());
    }
    Ok(path)
}

#[cfg(target_os = "macos")]
fn mac_volume(line: &str) -> Option<Mount> {
    let (entry, options) = line.rsplit_once(" (smbfs")?;
    if options != ")" && !options.starts_with(',') {
        return None;
    }
    let (source, path) = entry.split_once(" on /")?;
    if path.contains(" on /") {
        return None;
    }
    let share = Share::mounted(&decode(source, b'\\')?, true)?;
    let root = PathBuf::from(decode(&format!("/{path}"), b'\\')?);
    Some(Mount { share, root })
}

#[cfg(target_os = "macos")]
fn mounts() -> Vec<Mount> {
    let Ok(result) = std::process::Command::new("/sbin/mount").args(["-t", "smbfs"]).output() else { return vec![] };
    if !result.status.success() {
        return vec![];
    }
    result.stdout.split(|&c| c == b'\n').filter_map(|line| mac_volume(std::str::from_utf8(line).ok()?)).collect()
}

#[cfg(target_os = "linux")]
fn linux_volume(line: &str) -> Option<Mount> {
    let (before, after) = line.split_once(" - ")?;
    let mut fields = before.split_ascii_whitespace().skip(3);
    let sub = decode(fields.next()?, b'\\')?;
    let root = PathBuf::from(decode(fields.next()?, b'\\')?);
    let mut fields = after.split_ascii_whitespace();
    if !matches!(fields.next()?, "cifs" | "smb3" | "smbfs") {
        return None;
    }
    let mut share = Share::mounted(&decode(fields.next()?, b'\\')?, false)?;
    share.parts.extend(parts(sub.strip_prefix('/')?, false)?);
    Some(Mount { share, root })
}

#[cfg(target_os = "linux")]
fn mounts() -> Vec<Mount> {
    let Ok(table) = std::fs::read("/proc/self/mountinfo") else { return vec![] };
    table.split(|&c| c == b'\n').filter_map(|line| linux_volume(std::str::from_utf8(line).ok()?)).collect()
}
