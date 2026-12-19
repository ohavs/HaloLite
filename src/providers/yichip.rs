//! YiChip (VID 3151) 0xF7 status query - the receiver chip of many AliExpress
//! keyboards (Royuan, Epomaker, MonsGeek, Attack Shark, AULA and unbranded boards).
//!
//! Source: HaloBattery providers/royuan.py and monsgeek.py (RoyuanProvider.cs,
//! MonsgeekProvider.cs). Request: feature report id 0, 64 bytes, [1]=0xF7 and
//! [8]=0x08 (Royuan/Epomaker/Attack Shark X820) or 0x00 (MonsGeek FUN60). The reply
//! is read back as feature report 0: frame[1]=percent (1..100), frame[3]==0 when the
//! keyboard is linked, frame[6] in {1,3}. Both request variants are documented ones.
//!
//! Generalised from exact PIDs to every 3151 receiver exposing collection FFFF:0002.

use std::collections::{HashMap, HashSet};

use super::{compx::product_of, instance_of, sleep_ms, Ctx};
use crate::hid::{HidDevice, HidInfo};
use crate::model::{friendly_name, Device, Kind};
use crate::protocol::yichip::*;

fn query(info: &HidInfo) -> Option<(u8, bool)> {
    let dev = HidDevice::open(info).or_else(|| HidDevice::open_query(info))?;
    for variant in [0x08u8, 0x00] {
        let mut req = [0u8; 65];
        req[1] = 0xF7;
        req[8] = variant;
        for _ in 0..3 {
            if !dev.set_feature(&req, Some(65)) {
                break;
            }
            sleep_ms(20);
            if let Some(reply) = dev.get_feature(0, 65) {
                if let Some(p) = parse(&reply) {
                    return Some(p);
                }
            }
        }
    }
    None
}

pub fn poll(ctx: &mut Ctx, owned: &mut HashSet<(u16, u16)>) -> Vec<Device> {
    let mut groups: HashMap<(u16, String), HidInfo> = HashMap::new();
    for d in ctx
        .hid
        .iter()
        .filter(|d| d.vid == 0x3151 && d.usage_page == 0xffff && d.usage == 0x0002)
    {
        groups.entry((d.pid, instance_of(&d.path))).or_insert_with(|| d.clone());
    }
    let mut out = Vec::new();
    for ((pid, _), info) in groups {
        if owned.contains(&(0x3151, pid)) {
            continue;
        }
        ctx.note(format!("[YiChip] probing 3151:{pid:04x} '{}'", info.product));
        match query(&info) {
            Some((level, online)) => {
                ctx.note(format!("  -> {level}% online={online}"));
                if !online {
                    continue;
                }
                owned.insert((0x3151, pid));
                let kind = if ctx.hid.iter().any(|d| d.vid == 0x3151 && d.pid == pid && d.is_keyboard()) {
                    Kind::Keyboard
                } else if ctx.hid.iter().any(|d| d.vid == 0x3151 && d.pid == pid && d.is_mouse()) {
                    Kind::Mouse
                } else {
                    Kind::Keyboard
                };
                let product = product_of(ctx, 0x3151, pid, &info.product);
                out.push(Device::new(
                    format!("yichip:{pid:04x}"),
                    friendly_name(&product, kind),
                    kind,
                    Some(level),
                    "YiChip",
                ));
            }
            None => ctx.note("  no 0xF7 answer"),
        }
    }
    out
}
