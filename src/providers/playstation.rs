//! DualShock 4 / DualSense over USB cable or Sony's wireless adapter - and the many
//! AliExpress controllers whose "PS4 mode" presents themselves as a DualShock 4.
//!
//! Source: HaloBattery providers/playstation.py (PlayStationProvider.cs): input report
//! 0x01, battery byte 30 (DS4) / 53 (DualSense); low nibble = level in tenths,
//! DS4 bit 4 = cable, DualSense high nibble 1 = charging, 2 = full. Only input reports
//! and a Get Feature (which switches the pad to its full report) are used.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use super::Ctx;
use crate::hid::HidDevice;
use crate::model::{Device, Kind};
use crate::protocol::playstation::*;

const SONY: u16 = 0x054c;

pub fn poll(ctx: &mut Ctx, owned: &mut HashSet<(u16, u16)>) -> Vec<Device> {
    let pads: Vec<_> = ctx
        .hid
        .iter()
        .filter(|d| d.vid == SONY && !d.bluetooth && d.usage_page == 1 && d.usage == 5)
        .filter(|d| matches!(d.pid, 0x05c4 | 0x09cc | 0x0ba0 | 0x0ce6 | 0x0df2))
        .cloned()
        .collect();
    let mut out = Vec::new();
    for info in pads {
        let dualsense = matches!(info.pid, 0x0ce6 | 0x0df2);
        let adapter = info.pid == 0x0ba0;
        let Some(dev) = HidDevice::open(&info) else { continue };
        let _ = dev.get_feature(if dualsense { 5 } else { 2 }, 64);
        let offset = if dualsense { 53 } else { 30 };
        let end = Instant::now() + Duration::from_millis(1500);
        let mut reading = None;
        while Instant::now() < end {
            let r = dev.read(200);
            if r.len() < 64 || r[0] != 1 {
                continue;
            }
            if adapter && r[31] & 4 != 0 {
                break; // adapter without a paired controller
            }
            reading = if dualsense {
                parse_dualsense(r[offset])
            } else {
                parse_ds4(r[offset])
            };
            if reading.is_some() {
                break;
            }
        }
        ctx.note(format!("[PlayStation] {SONY:04x}:{:04x} -> {reading:?}", info.pid));
        if let Some((level, charging)) = reading {
            owned.insert((SONY, info.pid));
            let name = if dualsense { "DualSense" } else { "Controller (PS4 mode)" };
            out.push(Device::new(format!("ps:{:04x}", info.pid), name, Kind::Gamepad, Some(level), "PlayStation").charging(charging));
        }
    }
    out
}
