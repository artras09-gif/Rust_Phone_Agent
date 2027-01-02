use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub aliases: BTreeMap<String, String>,
    pub groups: BTreeMap<String, String>,
    pub reconnect: bool,
    pub network_enabled: bool,
    pub queue_paused: bool,
    pub watch: BTreeMap<String, WatchRule>,
    pub paused_phones: std::collections::BTreeSet<String>,
    pub routes: BTreeMap<crate::posting::Platform, String>,
    pub interests: BTreeMap<String, crate::feed::Interests>,
    pub feed: FeedOptions,
}

/// Параметры сессии ленты, заданные в окне: сохраняются между запусками.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FeedOptions {
    pub platform: crate::feed::Platform,
    pub minutes: u32,
    pub open_app: bool,
    pub recover: bool,
    pub vision: bool,
    pub background: bool,
}

impl Default for FeedOptions {
    fn default() -> Self {
        Self {
            platform: crate::feed::Platform::TikTok,
            minutes: 10,
            open_app: true,
            recover: true,
            vision: false,
            background: false,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WatchRule {
    pub folder: String,
    pub model: String,
    pub enabled: bool,
    pub publish: bool,
    pub targets: std::collections::BTreeSet<crate::posting::Platform>,
    pub audience: Option<bool>,
}

pub const DEFAULT_PROFILE: &str = "default";
const PROFILE_SETTING: &str = "active-profile.json";
static PROFILE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

pub fn app_root() -> io::Result<PathBuf> {
    let dir = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LOCALAPPDATA недоступен"))?
        .join("PhoneHub USB");
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

pub fn data_path(name: &str) -> io::Result<PathBuf> {
    let root = match PROFILE.get() {
        Some(path) => path.clone(),
        None => app_root()?,
    };
    Ok(root.join(name))
}

pub fn is_restored_profile(id: &str) -> bool {
    id.strip_prefix("restored-").is_some_and(|stamp| {
        !stamp.is_empty() && stamp.len() <= 39 && stamp.bytes().all(|byte| byte.is_ascii_digit())
    })
}

pub fn profile_path(root: &std::path::Path, id: &str) -> io::Result<PathBuf> {
    if id == DEFAULT_PROFILE {
        return Ok(root.to_path_buf());
    }
    if !is_restored_profile(id) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Некорректный профиль",
        ));
    }
    let profiles = root.join("profiles");
    let path = profiles.join(id);
    for dir in [&profiles, &path] {
        let metadata = std::fs::symlink_metadata(dir)?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() || is_reparse(&metadata) {
            return Err(io::Error::other("Каталог профиля перенаправлен"));
        }
    }
    Ok(path)
}

#[cfg(windows)]
fn is_reparse(metadata: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    metadata.file_attributes() & 0x400 != 0
}

#[cfg(not(windows))]
fn is_reparse(_: &std::fs::Metadata) -> bool {
    false
}

pub fn next_profile(root: &std::path::Path) -> io::Result<String> {
    match std::fs::read(root.join(PROFILE_SETTING)) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(DEFAULT_PROFILE.to_owned()),
        Err(error) => Err(error),
    }
}

pub fn choose_profile(root: &std::path::Path, id: &str) -> io::Result<()> {
    profile_path(root, id)?;
    write_at(&root.join(PROFILE_SETTING), &id)
}

pub fn open_profile() -> io::Result<String> {
    let root = app_root()?;
    let id = next_profile(&root)?;
    let path = profile_path(&root, &id)?;
    let _ = PROFILE.set(path);
    Ok(id)
}

pub fn read<T: serde::de::DeserializeOwned + Default>(name: &str) -> io::Result<T> {
    match std::fs::read(data_path(name)?) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(T::default()),
        Err(error) => Err(error),
    }
}

pub fn write<T: Serialize>(name: &str, value: &T) -> io::Result<()> {
    write_at(&data_path(name)?, value)
}

pub fn write_at<T: Serialize>(path: &std::path::Path, value: &T) -> io::Result<()> {
    let temp = path.with_extension("tmp");
    {
        use io::Write;
        let mut file = std::fs::File::create(&temp)?;
        serde_json::to_writer_pretty(&mut file, value)?;
        file.flush()?;
        file.sync_all()?;
    }
    std::fs::rename(temp, path)
}

use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    },
};

pub(crate) fn protect(data: &[u8], protect: bool) -> io::Result<Vec<u8>> {
    let source = CRYPT_INTEGER_BLOB {
        cbData: data.len().try_into().map_err(io::Error::other)?,
        pbData: data.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let result = unsafe {
        if protect {
            CryptProtectData(
                &source,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &source,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
    };
    if result == 0 {
        return Err(io::Error::last_os_error());
    }
    if output.pbData.is_null() {
        return Err(io::Error::other("Windows не вернул защищённые данные"));
    }
    unsafe {
        let buffer = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let copied = buffer.to_vec();
        if !protect {
            for byte in buffer {
                std::ptr::write_volatile(byte, 0);
            }
        }
        LocalFree(output.pbData.cast());
        Ok(copied)
    }
}
