//! Bluetooth devices whose battery Windows already knows (headphones, phones, BLE mice and
//! keyboards, controllers over Bluetooth). Port of HaloBattery providers/bluetooth_pnp:
//! the PnP property {104EA319-6EE2-4701-BD47-8DDBF425BBE5} 2 holds the percentage,
//! {83DA6326-97A6-4088-9453-A1923F573B29} 15 whether the device is connected.

use std::collections::{HashMap, HashSet};

use windows::core::{GUID, PCWSTR};
use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::Win32::Devices::Properties::{DEVPROPKEY, DEVPROPTYPE};
use windows::Win32::Foundation::HWND;

use super::Ctx;
use crate::model::{Device, Kind};

const BATTERY: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0x104ea319_6ee2_4701_bd47_8ddbf425bbe5),
    pid: 2,
};
const CONNECTED: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0x83da6326_97a6_4088_9453_a1923f573b29),
    pid: 15,
};
const CONTAINER: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0x8c7ed206_3f8a_4827_b3ab_ae9e1faefc6c),
    pid: 2,
};
const FRIENDLY: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
    pid: 14,
};
const DESC: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
    pid: 2,
};

#[derive(Default)]
struct Node {
    id: String,
    battery: Option<u8>,
    connected: Option<bool>,
    container: Option<GUID>,
    name: String,
}

unsafe fn prop(set: HDEVINFO, info: &SP_DEVINFO_DATA, key: &DEVPROPKEY) -> Option<Vec<u8>> {
    let mut ty = DEVPROPTYPE::default();
    let mut buf = vec![0u8; 512];
    let mut size = 0u32;
    SetupDiGetDevicePropertyW(set, info, key, &mut ty, Some(&mut buf), Some(&mut size), 0).ok()?;
    buf.truncate(size as usize);
    Some(buf)
}

fn utf16(buf: &[u8]) -> String {
    let w: Vec<u16> = buf
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .take_while(|&c| c != 0)
        .collect();
    String::from_utf16_lossy(&w)
}

fn nodes(enumerator: &str) -> Vec<Node> {
    let mut out = Vec::new();
    let e: Vec<u16> = enumerator.encode_utf16().chain(Some(0)).collect();
    unsafe {
        let Ok(set) = SetupDiGetClassDevsW(None, PCWSTR(e.as_ptr()), HWND::default(), DIGCF_ALLCLASSES | DIGCF_PRESENT) else {
            return out;
        };
        let mut i = 0;
        loop {
            let mut info = SP_DEVINFO_DATA {
                cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
                ..Default::default()
            };
            if SetupDiEnumDeviceInfo(set, i, &mut info).is_err() {
                break;
            }
            i += 1;
            let mut id = vec![0u16; 512];
            let mut n = 0u32;
            let _ = SetupDiGetDeviceInstanceIdW(set, &info, Some(&mut id), Some(&mut n));
            let id = String::from_utf16_lossy(&id[..id.iter().position(|&c| c == 0).unwrap_or(0)]);
            let battery = prop(set, &info, &BATTERY).and_then(|b| b.first().copied()).filter(|&b| b <= 100);
            let connected = prop(set, &info, &CONNECTED).and_then(|b| b.first().map(|&v| v != 0));
            let container = prop(set, &info, &CONTAINER).filter(|b| b.len() >= 16).map(|b| {
                GUID::from_values(
                    u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
                    u16::from_le_bytes([b[4], b[5]]),
                    u16::from_le_bytes([b[6], b[7]]),
                    [b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]],
                )
            });
            let name = prop(set, &info, &FRIENDLY)
                .or_else(|| prop(set, &info, &DESC))
                .map(|b| utf16(&b))
                .unwrap_or_default();
            out.push(Node {
                id,
                battery,
                connected,
                container,
                name,
            });
        }
        let _ = SetupDiDestroyDeviceInfoList(set);
    }
    out
}

fn guess_kind(name: &str) -> Kind {
    let n = name.to_ascii_lowercase();
    let has = |w: &[&str]| w.iter().any(|x| n.contains(x));
    if has(&[
        "phone", "galaxy s", "galaxy a", "galaxy z", "pixel", "redmi", "xiaomi", "oneplus", "huawei", "moto",
    ]) {
        Kind::Phone
    } else if has(&["mouse", "mx master", "mx anywhere"]) {
        Kind::Mouse
    } else if has(&["keyboard", "keys"]) {
        Kind::Keyboard
    } else if has(&["controller", "gamepad", "xbox", "dualsense", "pro controller", "8bitdo"]) {
        Kind::Gamepad
    } else if has(&[
        "bud",
        "pod",
        "head",
        "ear",
        "wh-",
        "wf-",
        "jbl",
        "sony",
        "bose",
        "soundcore",
        "qcy",
        "tws",
        "audio",
        "hands-free",
    ]) {
        Kind::Headset
    } else {
        Kind::Other
    }
}

pub fn poll(ctx: &mut Ctx, _owned: &mut HashSet<(u16, u16)>) -> Vec<Device> {
    let all: Vec<Node> = ["BTHENUM", "BTHLE", "BTHLEDEVICE"].iter().flat_map(|e| nodes(e)).collect();
    // Per container: a readable name (from the DEV_ node) and whether anything is connected.
    let mut names: HashMap<GUID, String> = HashMap::new();
    let mut connected: HashMap<GUID, bool> = HashMap::new();
    for n in &all {
        let Some(c) = n.container else { continue };
        let upper = n.id.to_ascii_uppercase();
        if (upper.starts_with("BTHENUM\\DEV_") || upper.starts_with("BTHLE\\DEV_")) && !n.name.is_empty() {
            names.insert(c, n.name.clone());
        }
        if let Some(v) = n.connected {
            *connected.entry(c).or_insert(false) |= v;
        }
    }
    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for n in all.iter().filter(|n| n.battery.is_some()) {
        let key = n.container.map(|c| format!("{c:?}")).unwrap_or_else(|| n.id.clone());
        if !seen.insert(key.clone()) {
            continue;
        }
        let is_connected = n.container.and_then(|c| connected.get(&c).copied()).or(n.connected).unwrap_or(true);
        let name = n.container.and_then(|c| names.get(&c).cloned()).unwrap_or_else(|| n.name.clone());
        ctx.note(format!("[Bluetooth] '{name}' {}% connected={is_connected}", n.battery.unwrap()));
        if !is_connected {
            continue;
        }
        let kind = guess_kind(&name);
        out.push(Device::new(format!("bt:{key}"), name, kind, n.battery, "Bluetooth"));
    }
    out
}
