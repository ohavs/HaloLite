//! SEMICO keyboard receivers (VID 1A2C, any PID): the status query [AA 55 CC 33 0E] on the
//! 65-byte vendor collection. Only that query is written; the reply must echo it.
//!
//! Source: HaloBattery SemicoProvider.cs (providers/semico.py, #576), citing BatteryHub
//! drivers/semico.cpp and openajazz PROTOCOL.md. The known dongle (8FFF) answers on
//! interface 0, FF02:0002; other receivers of the family put the same 65-byte channel on
//! another vendor page (for example FF01:0001 on interface 2), so every vendor collection
//! with 65-byte input and output reports is tried, the known one first.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use super::Ctx;
use crate::hid::{self, HidDevice, HidInfo};
use crate::model::{friendly_name, Device, Kind};
use crate::protocol::semico::{parse, request};

const VID: u16 = 0x1a2c;

fn query(info: &HidInfo, ctx: &mut Ctx) -> Option<(bool, u8)> {
    let dev = HidDevice::open(info)?;
    dev.drain();
    if !dev.write(&request()) && !dev.set_output_report(&request()) {
        ctx.note("    write refused");
        return None;
    }
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(600) {
        let r = dev.read(100);
        if r.is_empty() {
            continue;
        }
        if let Some(v) = parse(&r) {
            return Some(v);
        }
        ctx.note(format!("    reply: {}", hid::hex(&r, 10)));
    }
    ctx.note("    no status reply");
    None
}

pub fn poll(ctx: &mut Ctx, owned: &mut HashSet<(u16, u16)>) -> Vec<Device> {
    let mut candidates: Vec<HidInfo> = ctx
        .hid
        .iter()
        .filter(|d| d.vid == VID && d.usage_page >= 0xff00 && d.input_len >= 7 && d.output_len >= 6)
        .filter(|d| (d.usage_page == 0xff02 && d.usage == 2) || (d.input_len >= 65 && d.output_len >= 65))
        .cloned()
        .collect();
    candidates.sort_by_key(|d| (d.usage_page != 0xff02, d.pid != 0x8fff));
    let mut out = Vec::new();
    for info in candidates {
        if owned.contains(&(VID, info.pid)) {
            continue;
        }
        ctx.note(format!(
            "[Semico] {VID:04x}:{:04x} {:04x}:{:04x} if={}",
            info.pid,
            info.usage_page,
            info.usage,
            info.interface.map(|i| i.to_string()).unwrap_or("-".into())
        ));
        let Some((online, level)) = query(&info, ctx) else { continue };
        owned.insert((VID, info.pid));
        if !online {
            ctx.note("    keyboard is off or out of range");
            continue;
        }
        let product = ctx
            .hid
            .iter()
            .filter(|d| d.vid == VID && d.pid == info.pid)
            .map(|d| d.product.trim().to_string())
            .find(|p| !p.is_empty())
            .unwrap_or_default();
        let name = match info.pid {
            0xa034 => "Attack Shark X98".to_string(),
            0xa036 => "AJAZZ AK820 Max Plus".to_string(),
            _ => friendly_name(&product, Kind::Keyboard),
        };
        // The cable PIDs are present only while the keyboard is cabled (charging).
        let charging = matches!(info.pid, 0xa034 | 0xa036);
        out.push(Device::new(format!("semico:{:04x}", info.pid), name, Kind::Keyboard, Some(level), "SEMICO").charging(charging));
    }
    out
}
