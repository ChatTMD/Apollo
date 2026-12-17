//! 在当前用户的注册表中管理开机启动、显示偏好和各显示器的亮度记录。
use std::{os::windows::ffi::OsStrExt, ptr::null_mut};
use windows_sys::{
    core::{w, PCWSTR},
    Win32::{Foundation::*, System::Registry::*},
};

const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const LEVELS: PCWSTR = w!("Software\\Apollo\\Brightness");
const PREFERENCES: PCWSTR = w!("Software\\Apollo");

fn command() -> Option<Vec<u16>> {
    let path = std::env::current_exe().ok()?;
    let mut text = vec![b'"' as u16];
    text.extend(path.as_os_str().encode_wide());
    text.extend("\" --startup\0".encode_utf16());
    (text.len() <= 260).then_some(text)
}

fn registered(name: PCWSTR) -> Result<Option<Vec<u16>>, ()> {
    let mut buf = vec![0u16; 512];
    let mut size = (buf.len() * 2) as u32;
    match unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN,
            name,
            RRF_RT_REG_SZ,
            null_mut(),
            buf.as_mut_ptr().cast(),
            &mut size,
        )
    } {
        ERROR_SUCCESS => {
            buf.truncate(size as usize / 2);
            Ok(Some(buf))
        }
        ERROR_FILE_NOT_FOUND => Ok(None),
        _ => Err(()),
    }
}

// Only migrate a startup entry produced by the previous release.
pub fn migrate_startup() {
    let old = w!("Barrox");
    if !matches!(registered(w!("Apollo")), Ok(None)) {
        return;
    }
    let Ok(Some(value)) = registered(old) else {
        return;
    };
    let command_line = String::from_utf16_lossy(&value);
    if !command_line.starts_with('"') || !command_line.ends_with("\\Barrox.exe\" --startup\0") {
        return;
    }
    if matches!(toggle_startup(), Ok(true)) && registered(old).ok().flatten() == Some(value) {
        unsafe {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, old);
        }
    }
}

pub fn startup_enabled() -> bool {
    matches!((registered(w!("Apollo")),command()),(Ok(Some(existing)),Some(expected)) if existing==expected)
}

pub fn toggle_startup() -> Result<bool, &'static str> {
    let expected = command().ok_or("程序路径过长")?;
    let result = match registered(w!("Apollo")).map_err(|_| "无法读取启动项")? {
        None => unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN,
                w!("Apollo"),
                REG_SZ,
                expected.as_ptr().cast(),
                (expected.len() * 2) as u32,
            )
        },
        Some(existing) if existing == expected => unsafe {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, w!("Apollo"))
        },
        Some(_) => return Err("其他版本已设置自启"),
    };
    if result != ERROR_SUCCESS {
        return Err("无法更新启动项");
    }
    Ok(startup_enabled())
}

// Only durable, unambiguous Windows monitor paths may carry a level across logins.
pub fn level(path: &str) -> Option<i32> {
    if path.is_empty() {
        return None;
    }
    let key: Vec<_> = path.encode_utf16().chain([0]).collect();
    dword(LEVELS, key.as_ptr())
        .or_else(|| dword(w!("Software\\Barrox\\Brightness"), key.as_ptr()))
        .filter(|v| *v <= 100)
        .map(|v| v as i32)
}

pub fn remember(path: &str, value: i32) -> bool {
    if path.is_empty() {
        return true;
    }
    let key: Vec<_> = path.encode_utf16().chain([0]).collect();
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            LEVELS,
            key.as_ptr(),
            REG_DWORD,
            (&raw const value).cast(),
            4,
        ) == ERROR_SUCCESS
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
#[repr(u32)]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

fn dword(key: PCWSTR, name: PCWSTR) -> Option<u32> {
    let mut value = 0u32;
    let mut size = 4;
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            name,
            RRF_RT_REG_DWORD,
            null_mut(),
            (&raw mut value).cast(),
            &mut size,
        )
    };
    (result == ERROR_SUCCESS).then_some(value)
}

const PERSONALIZE: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
pub fn light_taskbar() -> bool {
    dword(PERSONALIZE, w!("SystemUsesLightTheme")) == Some(1)
}

fn save_preference(name: PCWSTR, value: u32) -> bool {
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            PREFERENCES,
            name,
            REG_DWORD,
            (&raw const value).cast(),
            4,
        ) == ERROR_SUCCESS
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
#[repr(u32)]
pub enum TrayDisplay {
    #[default]
    Icon,
    Number,
}

impl TrayDisplay {
    pub const OPTIONS: [Self; 2] = [Self::Icon, Self::Number];

    pub fn load() -> Self {
        dword(PREFERENCES, w!("TrayDisplay"))
            .and_then(|n| Self::OPTIONS.get(n as usize).copied())
            .unwrap_or_default()
    }

    pub fn save(self) -> bool {
        save_preference(w!("TrayDisplay"), self as u32)
    }
}

impl Theme {
    pub const OPTIONS: [Self; 3] = [Self::System, Self::Light, Self::Dark];
    pub fn load() -> Self {
        dword(PREFERENCES, w!("Theme"))
            .or_else(|| dword(w!("Software\\Barrox"), w!("Theme")))
            .and_then(|n| Self::OPTIONS.get(n as usize).copied())
            .unwrap_or_default()
    }
    pub fn save(self) -> bool {
        save_preference(w!("Theme"), self as u32)
    }
    pub fn light(self) -> bool {
        match self {
            Self::System => {
                dword(PERSONALIZE, w!("AppsUseLightTheme")).map_or_else(light_taskbar, |v| v != 0)
            }
            Self::Light => true,
            Self::Dark => false,
        }
    }
}
