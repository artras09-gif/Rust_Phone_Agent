//! Запуск вместе с Windows.
//!
//! Запись в автозагрузке текущего пользователя: есть запись — программа
//! запускается сама после входа в Windows, нет записи — не запускается.
//! Отдельной настройки нет, чтобы они не разошлись. Запись видна в
//! «Диспетчере задач → Автозагрузка», там же её можно выключить.
//! Работает только у собранной программы: у тестового запуска имя файла другое.

use std::path::{Path, PathBuf};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ,
};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE_NAME: &str = "PhoneHub";

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn program_from(path: PathBuf) -> Result<PathBuf, String> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_owned();
    if !name.eq_ignore_ascii_case("PhoneHubUsb.exe") {
        return Err(
            "Запуск вместе с Windows работает только у собранной программы PhoneHubUsb.exe"
                .into(),
        );
    }
    Ok(path)
}

fn program() -> Result<PathBuf, String> {
    let path = std::env::current_exe()
        .map_err(|error| format!("Не удалось узнать путь к программе • {error}"))?;
    program_from(path)
}

fn command_line(path: &Path) -> String {
    format!("\"{}\"", path.display())
}

fn open(access: u32) -> Result<HKEY, String> {
    let subkey = wide(RUN_KEY);
    let mut key: HKEY = std::ptr::null_mut();
    let status =
        unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, access, &mut key) };
    if status != 0 {
        return Err(format!(
            "Не удалось открыть автозагрузку Windows • {status:#X}"
        ));
    }
    Ok(key)
}

/// Включён ли запуск вместе с Windows прямо сейчас.
pub fn is_on() -> bool {
    let Ok(key) = open(KEY_QUERY_VALUE) else {
        return false;
    };
    let name = wide(VALUE_NAME);
    let mut size = 0_u32;
    let status = unsafe {
        RegQueryValueExW(
            key,
            name.as_ptr(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut size,
        )
    };
    unsafe { RegCloseKey(key) };
    status == 0
}

/// Включить или выключить запуск вместе с Windows.
pub fn set(on: bool) -> Result<String, String> {
    if !on {
        if !is_on() {
            return Ok("Запуск вместе с Windows уже выключен".into());
        }
        let key = open(KEY_SET_VALUE)?;
        let name = wide(VALUE_NAME);
        let status = unsafe { RegDeleteValueW(key, name.as_ptr()) };
        unsafe { RegCloseKey(key) };
        return if status == 0 {
            Ok("Запуск вместе с Windows выключен".into())
        } else {
            Err(format!(
                "Не удалось убрать программу из автозагрузки • {status:#X}"
            ))
        };
    }
    let path = program()?;
    let key = open(KEY_SET_VALUE)?;
    let name = wide(VALUE_NAME);
    let data = wide(&command_line(&path));
    let status = unsafe {
        RegSetValueExW(
            key,
            name.as_ptr(),
            0,
            REG_SZ,
            data.as_ptr() as *const u8,
            (data.len() * std::mem::size_of::<u16>()) as u32,
        )
    };
    unsafe { RegCloseKey(key) };
    if status == 0 {
        Ok("Запуск вместе с Windows включён: программа запустится сама после входа".into())
    } else {
        Err(format!(
            "Не удалось записать программу в автозагрузку • {status:#X}"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_keeps_cyrillic_and_ends_with_zero() {
        let units = wide("Пуск");
        assert_eq!(units.len(), 5);
        assert_eq!(units[4], 0);
        assert_eq!(String::from_utf16(&units[..4]).unwrap(), "Пуск");
    }

    #[test]
    fn only_the_built_program_may_start_with_windows() {
        assert!(program_from(PathBuf::from(r"C:\Program Files\PhoneHub\PhoneHubUsb.exe")).is_ok());
        assert!(program_from(PathBuf::from(r"C:\temp\PhoneHubUsb-1a2b3c4d.exe")).is_err());
        assert!(program_from(PathBuf::from(r"C:\temp\phonehubusb.exe")).is_ok());
    }

    #[test]
    fn command_line_quotes_a_path_with_spaces() {
        assert_eq!(
            command_line(Path::new(r"C:\Program Files\PhoneHub\PhoneHubUsb.exe")),
            "\"C:\\Program Files\\PhoneHub\\PhoneHubUsb.exe\""
        );
    }
}
