//! Settings file, autostart and the Windows theme.

use std::collections::HashMap;
use std::path::PathBuf;

use windows::core::{w, PCWSTR};
use windows::Win32::System::Registry::*;

pub use crate::model::{Alert, DEFAULT_ALERT};

#[derive(Clone, Default)]
pub struct Settings {
    /// Per device key; devices not listed use DEFAULT_ALERT.
    pub alerts: HashMap<String, Alert>,
}

fn path() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("APPDATA")?).join("HaloLite");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join("settings.json"))
}

impl Settings {
    pub fn load() -> Settings {
        let v = path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
        let mut alerts = HashMap::new();
        if let Some(map) = v.as_ref().and_then(|v| v.get("alerts")).and_then(|a| a.as_object()) {
            for (key, a) in map {
                let on = a.get("on").and_then(|b| b.as_bool()).unwrap_or(DEFAULT_ALERT.on);
                let below = a.get("below").and_then(|n| n.as_u64()).unwrap_or(DEFAULT_ALERT.below as u64).min(100) as u8;
                alerts.insert(key.clone(), Alert { on, below });
            }
        }
        Settings { alerts }
    }

    pub fn alert(&self, key: &str) -> Alert {
        self.alerts.get(key).copied().unwrap_or(DEFAULT_ALERT)
    }

    pub fn save(&self) {
        if let Some(p) = path() {
            let alerts: serde_json::Map<String, serde_json::Value> = self
                .alerts
                .iter()
                .map(|(k, a)| (k.clone(), serde_json::json!({ "on": a.on, "below": a.below })))
                .collect();
            let _ = std::fs::write(p, serde_json::json!({ "alerts": alerts }).to_string());
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const NAME: PCWSTR = w!("HaloLite");

pub fn autostart_enabled() -> bool {
    let mut size = 0u32;
    unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN, NAME, RRF_RT_REG_SZ, None, None, Some(&mut size)).is_ok() }
}

pub fn set_autostart(on: bool) {
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, RUN, 0, KEY_SET_VALUE, &mut key).is_err() {
            return;
        }
        if on {
            if let Ok(exe) = std::env::current_exe() {
                let value = wide(&format!("\"{}\" --background", exe.display()));
                let bytes = std::slice::from_raw_parts(value.as_ptr() as *const u8, value.len() * 2);
                let _ = RegSetValueExW(key, NAME, 0, REG_SZ, Some(bytes));
            }
        } else {
            let _ = RegDeleteValueW(key, NAME);
        }
        let _ = RegCloseKey(key);
    }
}

fn dword(name: PCWSTR) -> Option<u32> {
    let mut v = 0u32;
    let mut size = 4u32;
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            name,
            RRF_RT_REG_DWORD,
            None,
            Some(&mut v as *mut u32 as *mut _),
            Some(&mut size),
        )
        .ok()
        .ok()?;
    }
    Some(v)
}

/// (taskbar is light, apps are light)
pub fn theme() -> (bool, bool) {
    (
        dword(w!("SystemUsesLightTheme")).unwrap_or(0) != 0,
        dword(w!("AppsUseLightTheme")).unwrap_or(1) != 0,
    )
}
