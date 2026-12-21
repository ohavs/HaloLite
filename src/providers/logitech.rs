//! Logitech HID++ over Unifying / Bolt / LIGHTSPEED receivers and cables.
//!
//! Source: HaloBattery providers/logitech.py (LogitechProvider.cs, LogitechHidppChannel.cs),
//! which follows Solaar lib/logitech_receiver/hidpp20_constants.py and hidpp10_constants.py.
//! Read-only requests only: root ping, feature lookup, device name / type, and the battery
//! features 0x1004 (Unified Battery), 0x1000 (Battery Status), 0x1001 (Battery Voltage),
//! 0x1F20 (ADC), with the HID++ 1.0 registers 0x0D / 0x07 as fallback.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use super::{instance_of, Ctx};
use crate::hid::{HidDevice, HidInfo};
use crate::model::{Device, Kind};
use crate::protocol::logitech::*;

const VID: u16 = 0x046d;
const RECEIVERS: [u16; 24] = [
    0xc548, 0xc52b, 0xc532, 0xc52f, 0xc518, 0xc51a, 0xc51b, 0xc521, 0xc525, 0xc526, 0xc52e, 0xc531, 0xc534, 0xc535, 0xc537, 0xc539, 0xc53a,
    0xc53d, 0xc53f, 0xc541, 0xc545, 0xc547, 0xc54d, 0xc54f,
];

struct Channel {
    long: HidDevice,
    short: Option<HidDevice>,
    sw_id: u8,
    error: Option<u8>,
}

impl Channel {
    fn read_any(&self) -> Option<Vec<u8>> {
        for d in std::iter::once(&self.long).chain(self.short.iter()) {
            let r = d.read(5);
            if !r.is_empty() {
                return Some(r);
            }
        }
        None
    }

    fn request(&mut self, index: u8, feature: u8, function: u8, params: &[u8], timeout: Duration) -> Option<Vec<u8>> {
        self.error = None;
        self.sw_id = (self.sw_id + 1) % 6;
        let func = (function << 4) | (0x0a + self.sw_id);
        let mut req = [0u8; 20];
        req[0] = 0x11;
        req[1] = index;
        req[2] = feature;
        req[3] = func;
        req[4..4 + params.len().min(16)].copy_from_slice(&params[..params.len().min(16)]);
        if !self.long.write(&req) {
            return None;
        }
        let end = Instant::now() + timeout;
        while Instant::now() < end {
            let Some(r) = self.read_any() else { continue };
            if r.len() < 4 || r[1] != index {
                continue;
            }
            if (r[2] == 0x8f || r[2] == 0xff) && r.len() >= 6 && r[3] == feature && r[4] == func {
                self.error = Some(r[5]);
                return None;
            }
            if r[2] == feature && r[3] == func && r.len() >= 7 {
                return Some(r[4..].to_vec());
            }
        }
        None
    }

    fn read_register(&mut self, index: u8, register: u8) -> Option<Vec<u8>> {
        let short = self.short.as_ref()?;
        if !short.write(&[0x10, index, 0x81, register, 0, 0, 0]) {
            return None;
        }
        let end = Instant::now() + Duration::from_millis(600);
        while Instant::now() < end {
            let Some(r) = self.read_any() else { continue };
            if r.len() < 4 || r[1] != index {
                continue;
            }
            if (r[2] == 0x8f || r[2] == 0xff) && r.len() >= 6 && r[3] == 0x81 && r[4] == register {
                return None;
            }
            if r[2] == 0x81 && r[3] == register && r.len() >= 7 {
                return Some(r[4..].to_vec());
            }
        }
        None
    }

    fn feature_index(&mut self, index: u8, feature: u16) -> u8 {
        match self.request(index, 0, 0, &[(feature >> 8) as u8, feature as u8], Duration::from_millis(600)) {
            Some(r) if r.len() >= 3 => r[0],
            _ => 0,
        }
    }

    fn identity(&mut self, index: u8) -> (String, Kind) {
        let mut name = String::new();
        let mut kind = Kind::Other;
        let fi = self.feature_index(index, 0x0005);
        if fi != 0 {
            let len = self
                .request(index, fi, 0, &[], Duration::from_millis(600))
                .map(|r| r[0] as usize)
                .unwrap_or(0);
            let mut raw = Vec::new();
            while raw.len() < len {
                match self.request(index, fi, 1, &[raw.len() as u8], Duration::from_millis(600)) {
                    Some(r) if r.len() >= 3 => raw.extend(r.iter().take(16.min(len - raw.len()))),
                    _ => break,
                }
            }
            if raw.len() == len {
                name = String::from_utf8_lossy(&raw).trim().to_string();
            }
            if let Some(r) = self.request(index, fi, 2, &[], Duration::from_millis(600)) {
                kind = match r[0] {
                    0 | 2 => Kind::Keyboard,
                    3..=5 => Kind::Mouse,
                    8 => Kind::Headset,
                    _ => Kind::Other,
                };
            }
        }
        (name, kind)
    }
}

fn register_battery(ch: &mut Channel, index: u8) -> Option<(u8, bool, bool)> {
    if let Some(p) = ch.read_register(index, 0x0d) {
        if p.len() >= 3 && (1..=100).contains(&p[0]) {
            return Some((p[0], matches!(p[2] & 0xf0, 0x50 | 0x90), false));
        }
    }
    if let Some(p) = ch.read_register(index, 0x07) {
        if p.len() >= 2 {
            let grade = match p[0] {
                7 => 90,
                5 => 50,
                3 => 20,
                1 => 5,
                _ => return None,
            };
            return Some((grade, (p[1] & 0x21) == 0x21 || (p[1] & 0x22) == 0x22, true));
        }
    }
    None
}

fn read_slot(ch: &mut Channel, index: u8, ctx: &mut Ctx) -> Option<(String, Kind, u8, bool, bool)> {
    // Root ping (feature 0, function 1). An asleep or empty slot errors or stays silent.
    if ch.request(index, 0, 1, &[], Duration::from_millis(900)).is_none() {
        if ch.error == Some(1) {
            // HID++ 1.0 device.
            return register_battery(ch, index).map(|(l, c, a)| ("Logitech device".to_string(), Kind::Other, l, c, a));
        }
        return None;
    }
    let (mut name, kind) = ch.identity(index);
    if name.is_empty() {
        name = "Logitech device".into();
    }
    for feature in [0x1004u16, 0x1000, 0x1001, 0x1f20] {
        let fi = ch.feature_index(index, feature);
        if fi == 0 {
            continue;
        }
        let func = if feature == 0x1004 { 1 } else { 0 };
        if let Some(p) = ch.request(index, fi, func, &[], Duration::from_millis(600)) {
            ctx.note(format!("  slot {index} '{name}' feature {feature:04x}: {}", crate::hid::hex(&p, 4)));
            if let Some((l, c, a)) = parse_battery(feature, &p) {
                return Some((name, kind, l, c, a));
            }
        }
    }
    register_battery(ch, index).map(|(l, c, a)| (name, kind, l, c, a))
}

pub fn poll(ctx: &mut Ctx, owned: &mut HashSet<(u16, u16)>) -> Vec<Device> {
    // (pid, instance) -> (short FF00:0001, long FF00:0002)
    let mut groups: HashMap<(u16, String), (Option<HidInfo>, Option<HidInfo>)> = HashMap::new();
    for d in ctx
        .hid
        .iter()
        .filter(|d| d.vid == VID && d.usage_page == 0xff00 && (d.usage == 1 || d.usage == 2))
    {
        let g = groups.entry((d.pid, instance_of(&d.path))).or_default();
        if d.usage == 1 {
            g.0 = Some(d.clone());
        } else {
            g.1 = Some(d.clone());
        }
    }
    let mut out = Vec::new();
    for ((pid, _), (short, long)) in groups {
        let Some(long) = long else { continue };
        let Some(long_dev) = HidDevice::open(&long) else { continue };
        let short_dev = short.as_ref().and_then(HidDevice::open);
        let mut ch = Channel {
            long: long_dev,
            short: short_dev,
            sw_id: 0,
            error: None,
        };
        let receiver = RECEIVERS.contains(&pid) || long.product.to_ascii_lowercase().contains("receiver");
        ctx.note(format!("[Logitech] {VID:04x}:{pid:04x} '{}' receiver={receiver}", long.product));
        let slots: Vec<u8> = if receiver { (1..=6).collect() } else { vec![0xff] };
        let before = out.len();
        for slot in slots.iter().copied() {
            if let Some((name, kind, level, charging, approx)) = read_slot(&mut ch, slot, ctx) {
                owned.insert((VID, pid));
                let key = format!("logi:{}", name.to_ascii_lowercase());
                out.push(
                    Device::new(key, name, kind, Some(level), "Logitech HID++")
                        .charging(charging)
                        .approximate(approx),
                );
            }
        }
        // A corded mouse or keyboard answers HID++ but has no battery feature.
        if !receiver && out.len() == before {
            ctx.note("  no battery feature: wired device");
            ctx.wired.insert((VID, pid));
        }
    }
    out
}
