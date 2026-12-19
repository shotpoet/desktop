use keyring::Entry;

const SERVICE: &str = "ai.shotpoet.desktop";

fn entry(name: &str) -> Result<Entry, keyring::Error> {
    Entry::new(SERVICE, name)
}

/// 读取系统钥匙串中保存的值，没有时返回 `None`
pub fn get(name: &str) -> Result<Option<String>, keyring::Error> {
    match entry(name)?.get_password() {
        Ok(value) => Ok(Some(value)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(error),
    }
}

/// 写入系统钥匙串
pub fn set(name: &str, value: &str) -> Result<(), keyring::Error> {
    entry(name)?.set_password(value)
}

/// 删除系统钥匙串中的值，不存在时视为成功
pub fn remove(name: &str) -> Result<(), keyring::Error> {
    match entry(name)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(error) => Err(error),
    }
}
