//! Telink (VID 248A) "dms" status query, used by Darmoshark and several unbranded
//! 2.4 GHz mice built on Telink receivers.
//!
//! Source: HaloBattery providers/darmoshark_telink.py (DarmosharkTelinkProvider.cs),
//! citing ayasaki-exs/darmoshark-battery docs/PROTOCOL.md and qu1ncky/BatteryTray.
//! Collection 008C:0001, feature report 0x51: send [51 06 00..] (21 bytes), read
//! feature 0x51 until it echoes 51 06:
//!   51 06 01 00 VV VV PP PP .. .. [10] [11] [12]
//!   [10] bit 3 = mouse linked; [11] percent; [12] 1 charging, 2 full.
//! Generalised from three PIDs to every 248A device exposing that collection.

use std::collections::{HashMap, HashSet};

use super::{compx::product_of, instance_of, sleep_ms, Ctx};
use crate::hid::{HidDevice, HidInfo};
use crate::model::{friendly_name, Device, Kind};
use crate::protocol::telink::*;

fn query(info: &HidInfo) -> Option<Status> {
    let dev = HidDevice::open(info).or_else(|| HidDevice::open_query(info))?;
    let mut sizes = vec![LEN];
    if info.feature_len > LEN {
        sizes.push(info.feature_len);
    }
    for size in sizes {
        let mut req = vec![0u8; size as usize];
        req[0] = REPORT;
        req[1] = STATUS;
        if !dev.set_feature(&req, Some(size)) {
            continue;
        }
        for _ in 0..15 {
            sleep_ms(30);
            if let Some(r) = dev.get_feature(REPORT, size) {
                if r.len() > 1 && r[0] == REPORT && r[1] == STATUS {
                    return parse(&r);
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
        .filter(|d| d.vid == 0x248a && d.usage_page == 0x008c && d.usage == 0x0001)
    {
        groups.entry((d.pid, instance_of(&d.path))).or_insert_with(|| d.clone());
    }
    let mut out = Vec::new();
    for ((pid, _), info) in groups {
        if owned.contains(&(0x248a, pid)) {
            continue;
        }
        ctx.note(format!("[Telink] probing 248a:{pid:04x} '{}'", info.product));
        let Some(s) = query(&info) else {
            ctx.note("  no 51 06 echo");
            continue;
        };
        let wired_body = s.vid == 0x248a && s.pid == pid;
        ctx.note(format!(
            "  reply mouse={:04x}:{:04x} linked={} level={} power={}",
            s.vid, s.pid, s.linked, s.level, s.power
        ));
        if s.level > 100 || s.power > 2 || !(s.linked || wired_body) {
            continue;
        }
        owned.insert((0x248a, pid));
        let product = product_of(ctx, 0x248a, pid, &info.product);
        out.push(
            Device::new(
                format!("telink:{:04x}{:04x}", s.vid, s.pid),
                friendly_name(&product, Kind::Mouse),
                Kind::Mouse,
                Some(s.level),
                "Telink",
            )
            .charging(s.power != 0),
        );
    }
    out
}
