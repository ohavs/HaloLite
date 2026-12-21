//! Battery readers. Each one looks at the shared HID enumeration (or a Windows API)
//! and returns the devices it can read. All requests are read-only queries taken from
//! documented / open-source protocols (see the comment at the top of each module).

pub mod bluetooth;
pub mod compx;
pub mod flydigi;
pub mod logitech;
pub mod phonelink;
pub mod playstation;
pub mod rapoo;
pub mod semico;
pub mod standard;
pub mod telink;
pub mod xinput;
pub mod yichip;

use std::collections::HashSet;

use crate::hid::{self, HidInfo};
pub use crate::model::Unread;
use crate::model::{Device, Kind};


pub struct Ctx {
    pub hid: Vec<HidInfo>,
    pub log: Vec<String>,
    /// Devices identified as wired (they have no battery to report).
    pub wired: HashSet<(u16, u16)>,
}

impl Ctx {
    pub fn note(&mut self, line: impl Into<String>) {
        self.log.push(line.into());
    }
}

/// Run every reader once. Vendor readers go first; the standard-HID fallback
/// skips any (vid, pid) a vendor reader already reported.
pub fn poll_all() -> (Vec<Device>, Vec<Unread>, Vec<String>) {
    let mut ctx = Ctx {
        hid: hid::enumerate(),
        log: Vec::new(),
        wired: HashSet::new(),
    };
    let mut out: Vec<Device> = Vec::new();
    let mut owned: HashSet<(u16, u16)> = HashSet::new();

    type Reader = fn(&mut Ctx, &mut HashSet<(u16, u16)>) -> Vec<Device>;
    let readers: [(&str, Reader); 12] = [
        ("logitech", logitech::poll),
        ("compx", compx::poll),
        ("yichip", yichip::poll),
        ("telink", telink::poll),
        ("rapoo", rapoo::poll),
        ("semico", semico::poll),
        ("flydigi", flydigi::poll),
        ("playstation", playstation::poll),
        ("xinput", xinput::poll),
        ("standard-hid", standard::poll),
        ("bluetooth", bluetooth::poll),
        ("phone-link", phonelink::poll),
    ];
    for (name, reader) in readers {
        let found = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| reader(&mut ctx, &mut owned)));
        match found {
            Ok(devices) => {
                for d in devices {
                    // The phone can come through both Bluetooth and Phone Link: keep one.
                    let same_phone = d.kind == crate::model::Kind::Phone
                        && out
                            .iter()
                            .any(|o| o.kind == crate::model::Kind::Phone || o.name.eq_ignore_ascii_case(&d.name));
                    if !same_phone && !out.iter().any(|o| o.key == d.key) {
                        out.push(d);
                    }
                }
            }
            Err(_) => ctx.note(format!("[{name}] reader crashed; skipped")),
        }
    }
    let unread = unread(&ctx.hid, &owned, &ctx.wired, &out);
    (out, unread, ctx.log)
}

/// Input devices (one entry per VID:PID) that no reader claimed or named.
fn unread(hid: &[HidInfo], owned: &HashSet<(u16, u16)>, wired: &HashSet<(u16, u16)>, read: &[Device]) -> Vec<Unread> {
    let mut list: Vec<Unread> = Vec::new();
    for info in hid {
        // Only real USB / Bluetooth devices; built-in I2C touchpads and the like have no "vid_".
        let lower = info.path.to_ascii_lowercase();
        if info.vid == 0 || !(lower.contains("vid_") || lower.contains("_vid&")) || owned.contains(&(info.vid, info.pid)) {
            continue;
        }
        let kind = match (info.usage_page, info.usage) {
            (1, 2) => Kind::Mouse,
            (1, 6) => Kind::Keyboard,
            (1, 4) | (1, 5) => Kind::Gamepad,
            _ => continue,
        };
        let product = info.product.trim();
        if !product.is_empty()
            && read.iter().any(|d| {
                let (a, b) = (d.name.to_lowercase(), product.to_lowercase());
                a.contains(&b) || b.contains(&a)
            })
        {
            continue;
        }
        match list.iter_mut().find(|u| u.vid == info.vid && u.pid == info.pid) {
            Some(u) => {
                // A receiver exposes mouse and keyboard collections: name it by the rarer one.
                if kind == Kind::Gamepad || (kind == Kind::Mouse && u.kind == Kind::Keyboard) {
                    u.kind = kind;
                }
            }
            None => list.push(Unread {
                name: product.to_string(),
                kind,
                vid: info.vid,
                pid: info.pid,
                bluetooth: info.bluetooth,
                wired: wired.contains(&(info.vid, info.pid)),
            }),
        }
    }
    for u in &mut list {
        if u.name.is_empty() {
            u.name = format!("{} {:04X}:{:04X}", u.kind.label(), u.vid, u.pid);
        }
    }
    list.sort_by(|a, b| a.name.cmp(&b.name));
    list
}

/// Group collections of one physical device: same vid/pid and same instance part of the path.
pub fn instance_of(path: &str) -> String {
    let lower = path.to_ascii_lowercase();
    let parts: Vec<&str> = lower.split('#').collect();
    let inst = parts.get(2).copied().unwrap_or("");
    match inst.rfind('&') {
        Some(i) => inst[..i].to_string(),
        None => inst.to_string(),
    }
}

pub fn sleep_ms(ms: u64) {
    std::thread::sleep(std::time::Duration::from_millis(ms));
}
