//! Standard HID battery fields, read through Windows' own HID parser.
//!
//! Port of HaloBattery halo/hidp.py (StandardHidBattery.cs): usage 06:20 (Battery Strength)
//! or 85:65 (Relative State of Charge) carries the level, 85:44/45/46/D0 the charge state.
//! Only Get Feature / Get Input Report are used - nothing is written.
//!
//! Wider than HaloBattery: it also looks inside mouse / keyboard / gamepad collections that
//! declare a battery field (many cheap receivers do), not only collections whose top-level
//! usage is the battery itself. Digitizers (page 0x0D) are never touched.

use std::collections::HashSet;

use windows::Win32::Devices::HumanInterfaceDevice::*;

use super::{compx::product_of, Ctx};
use crate::hid::{HidDevice, HidInfo, HIDP_STATUS_SUCCESS};
use crate::model::{friendly_name, Device, Kind};
use crate::protocol::standard::*;

fn is_level(page: u16, usage: u16) -> bool {
    (page, usage) == (0x06, 0x20) || (page, usage) == (0x85, 0x65)
}

struct Reading {
    level: u8,
    charging: bool,
}

unsafe fn read_type(
    dev: &HidDevice,
    pp: PHIDP_PREPARSED_DATA,
    kind: HIDP_REPORT_TYPE,
    len: u16,
    n_values: u16,
    n_buttons: u16,
    vid: u16,
) -> Option<Reading> {
    if len == 0 || n_values == 0 {
        return None;
    }
    let mut caps = vec![HIDP_VALUE_CAPS::default(); n_values as usize];
    let mut count = n_values;
    if HidP_GetValueCaps(kind, caps.as_mut_ptr(), &mut count, pp).0 != HIDP_STATUS_SUCCESS {
        return None;
    }
    caps.truncate(count as usize);
    for cap in &caps {
        let usage = cap.Anonymous.NotRange.Usage;
        if !is_level(cap.UsagePage, usage) {
            continue;
        }
        let mut report = if kind == HidP_Feature {
            dev.get_feature(cap.ReportID, len)?
        } else {
            dev.get_input_report(cap.ReportID, len)?
        };
        let mut value = 0u32;
        if HidP_GetUsageValue(kind, cap.UsagePage, cap.LinkCollection, usage, &mut value, pp, &mut report).0 != HIDP_STATUS_SUCCESS {
            continue;
        }
        let raw = signed(value, cap.BitSize, cap.LogicalMin);
        let Some(level) = scale(raw, cap.LogicalMin as i64, cap.LogicalMax as i64, vid) else {
            continue;
        };

        // Charge state from the same report: page-0x85 values and buttons.
        let mut flags: HashSet<u16> = HashSet::new();
        for c in caps.iter().filter(|c| c.UsagePage == 0x85 && c.ReportID == cap.ReportID) {
            let u = c.Anonymous.NotRange.Usage;
            if matches!(u, 0x44 | 0x45 | 0x46 | 0xD0) {
                let mut v = 0u32;
                if HidP_GetUsageValue(kind, 0x85, c.LinkCollection, u, &mut v, pp, &mut report).0 == HIDP_STATUS_SUCCESS && v != 0 {
                    flags.insert(u);
                }
            }
        }
        if n_buttons > 0 {
            let max = HidP_MaxUsageListLength(kind, 0x85, pp);
            if max > 0 {
                let mut list = vec![0u16; max as usize];
                let mut got = max;
                if HidP_GetUsages(kind, 0x85, 0, list.as_mut_ptr(), &mut got, pp, &mut report).0 == HIDP_STATUS_SUCCESS {
                    flags.extend(list.into_iter().take(got as usize));
                }
            }
        }
        let charging = flags.contains(&0x44) || flags.contains(&0x46) || (flags.contains(&0xD0) && !flags.contains(&0x45));
        return Some(Reading { level, charging });
    }
    None
}

fn read(info: &HidInfo) -> Option<Reading> {
    let dev = HidDevice::open_query(info)?;
    let pp = dev.preparsed()?;
    unsafe {
        let mut caps = HIDP_CAPS::default();
        if HidP_GetCaps(pp.0, &mut caps).0 != HIDP_STATUS_SUCCESS {
            return None;
        }
        read_type(
            &dev,
            pp.0,
            HidP_Feature,
            caps.FeatureReportByteLength,
            caps.NumberFeatureValueCaps,
            caps.NumberFeatureButtonCaps,
            info.vid,
        )
        .or_else(|| {
            read_type(
                &dev,
                pp.0,
                HidP_Input,
                caps.InputReportByteLength,
                caps.NumberInputValueCaps,
                caps.NumberInputButtonCaps,
                info.vid,
            )
        })
    }
}

pub fn poll(ctx: &mut Ctx, owned: &mut HashSet<(u16, u16)>) -> Vec<Device> {
    let mut out = Vec::new();
    let mut seen: HashSet<(u16, u16)> = HashSet::new();
    let candidates: Vec<HidInfo> = ctx
        .hid
        .iter()
        .filter(|d| d.vid != 0 && d.usage_page != 0x0d && !d.bluetooth)
        .filter(|d| d.feature_len > 0 || d.input_len > 0)
        .cloned()
        .collect();
    for info in candidates {
        if owned.contains(&(info.vid, info.pid)) || seen.contains(&(info.vid, info.pid)) {
            continue;
        }
        let Some(r) = read(&info) else { continue };
        if r.level == 0 && !is_level(info.usage_page, info.usage) {
            // A 0 % from a field nested in a mouse/keyboard collection is usually a
            // receiver with no device behind it, not an empty battery.
            continue;
        }
        seen.insert((info.vid, info.pid));
        let kind = kind_of(ctx, info.vid, info.pid);
        ctx.note(format!(
            "[HID] {:04x}:{:04x} '{}' {:04x}:{:04x} -> {}%{}",
            info.vid,
            info.pid,
            info.product,
            info.usage_page,
            info.usage,
            r.level,
            if r.charging { " charging" } else { "" }
        ));
        let product = product_of(ctx, info.vid, info.pid, &info.product);
        out.push(
            Device::new(
                format!("hid:{:04x}{:04x}", info.vid, info.pid),
                friendly_name(&product, kind),
                kind,
                Some(r.level),
                "HID battery",
            )
            .charging(r.charging),
        );
    }
    owned.extend(seen);
    out
}

pub fn kind_of(ctx: &Ctx, vid: u16, pid: u16) -> Kind {
    let sib = || ctx.hid.iter().filter(move |d| d.vid == vid && d.pid == pid);
    if sib().any(|d| d.usage_page == 1 && (d.usage == 4 || d.usage == 5)) {
        Kind::Gamepad
    } else if sib().any(|d| d.is_mouse()) {
        Kind::Mouse
    } else if sib().any(|d| d.is_keyboard()) {
        Kind::Keyboard
    } else if sib().any(|d| d.usage_page == 0x0c) {
        Kind::Headset
    } else {
        Kind::Other
    }
}
