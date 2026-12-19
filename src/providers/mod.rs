//! Battery readers. Each one looks at the shared HID enumeration (or a Windows API)
//! and returns the devices it can read. All requests are read-only queries taken from
//! documented / open-source protocols (see the comment at the top of each module).

pub mod bluetooth;
pub mod compx;
pub mod logitech;
pub mod phonelink;
pub mod playstation;
pub mod standard;
pub mod telink;
pub mod xinput;
pub mod yichip;

use std::collections::HashSet;

use crate::hid::{self, HidInfo};
use crate::model::Device;

pub struct Ctx {
    pub hid: Vec<HidInfo>,
    pub log: Vec<String>,
}

impl Ctx {
    pub fn note(&mut self, line: impl Into<String>) {
        self.log.push(line.into());
    }
}

/// Run every reader once. Vendor readers go first; the standard-HID fallback
/// skips any (vid, pid) a vendor reader already reported.
pub fn poll_all() -> (Vec<Device>, Vec<String>) {
    let mut ctx = Ctx {
        hid: hid::enumerate(),
        log: Vec::new(),
    };
    let mut out: Vec<Device> = Vec::new();
    let mut owned: HashSet<(u16, u16)> = HashSet::new();

    type Reader = fn(&mut Ctx, &mut HashSet<(u16, u16)>) -> Vec<Device>;
    let readers: [(&str, Reader); 9] = [
        ("logitech", logitech::poll),
        ("compx", compx::poll),
        ("yichip", yichip::poll),
        ("telink", telink::poll),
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
    (out, ctx.log)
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
