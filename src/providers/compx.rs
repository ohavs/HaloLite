//! CompX "report 8" power query - the chip family inside a large share of 2.4 GHz gaming
//! mice sold on AliExpress (VXE, ATK, Attack Shark, Pulsar, MCHOSE, Redragon, no-name...).
//!
//! Source: HaloBattery providers/compx.py / Shared/CompXProtocol.cs, which cites
//! python-pulsar-mouse-tool, OpenMouse drivers/atk and mouse.xyz get_Crc().
//! Frame: 17 bytes, [0]=0x08 (report id), [1]=0x04 (GetPower), [16]=checksum
//! where checksum = (0x55 - sum(bytes 0..16)) & 0xff. Reply: same header,
//! [6]=percent, [7]=charging, checksum-validated.
//!
//! HaloBattery only reads exact VID/PID pairs. Here the family is recognised by its
//! HID signature instead: a vendor collection FF02:0002 whose output report is exactly
//! 17 bytes. The reply must echo the command and carry a valid checksum, so a device of
//! another family can never produce a false reading.

use std::collections::{HashMap, HashSet};

use super::{instance_of, sleep_ms, Ctx};
use crate::hid::{HidDevice, HidInfo};
use crate::model::{friendly_name, Device, Kind};
use crate::protocol::compx::*;

fn is_signature(d: &HidInfo) -> bool {
    d.usage_page == 0xff02 && d.usage == 0x0002 && d.output_len as usize == LEN
}

fn query(info: &HidInfo, ctx: &mut Ctx) -> Option<(u8, bool)> {
    let dev = HidDevice::open(info)?;
    dev.drain();
    if dev.write(&request()) {
        for _ in 0..4 {
            let r = dev.read(250);
            if r.is_empty() {
                break;
            }
            if let Some(p) = parse(&r) {
                return Some(p);
            }
            sleep_ms(20);
        }
    }
    // Some dongles refuse the interrupt-OUT write; the same frame goes as SET_REPORT.
    if dev.set_output_report(&request()) {
        for i in 0..12 {
            let r = dev.read(if i == 0 { 700 } else { 60 });
            if let Some(p) = parse(&r) {
                return Some(p);
            }
        }
    }
    ctx.note(format!(
        "  [CompX] {:04x}:{:04x} no power reply (mouse asleep or not this family)",
        info.vid, info.pid
    ));
    None
}

pub fn poll(ctx: &mut Ctx, owned: &mut HashSet<(u16, u16)>) -> Vec<Device> {
    let mut groups: HashMap<(u16, u16, String), HidInfo> = HashMap::new();
    for d in ctx.hid.iter().filter(|d| is_signature(d)) {
        groups.entry((d.vid, d.pid, instance_of(&d.path))).or_insert_with(|| d.clone());
    }
    let mut out = Vec::new();
    for ((vid, pid, _), info) in groups {
        if owned.contains(&(vid, pid)) {
            continue;
        }
        ctx.note(format!("[CompX] probing {vid:04x}:{pid:04x} '{}'", info.product));
        if let Some((level, charging)) = query(&info, ctx) {
            ctx.note(format!("  -> {level}%{}", if charging { " charging" } else { "" }));
            owned.insert((vid, pid));
            let product = product_of(ctx, vid, pid, &info.product);
            out.push(
                Device::new(
                    format!("compx:{vid:04x}{pid:04x}"),
                    friendly_name(&product, Kind::Mouse),
                    Kind::Mouse,
                    Some(level),
                    "CompX",
                )
                .charging(charging),
            );
        }
    }
    out
}

/// The vendor collection often has no product string; borrow it from a sibling collection.
pub fn product_of(ctx: &Ctx, vid: u16, pid: u16, own: &str) -> String {
    if !own.trim().is_empty() {
        return own.to_string();
    }
    ctx.hid
        .iter()
        .find(|d| d.vid == vid && d.pid == pid && !d.product.trim().is_empty())
        .map(|d| d.product.clone())
        .unwrap_or_default()
}
