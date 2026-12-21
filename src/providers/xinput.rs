//! Controllers in Xbox (XInput) mode - the default mode of most AliExpress 2.4 GHz pads.
//!
//! Two Windows sources, as in HaloBattery providers/xinput.py and wgi.py:
//! * Windows.Gaming.Input RawGameController.TryGetBatteryReport() - a real percentage when
//!   the pad's driver reports one. A remain=full=1000 report without a charge rate is
//!   Windows' placeholder, not a measurement, and is ignored.
//! * XInputGetBatteryInformation - only a grade (empty/low/medium/full). Many clones answer
//!   "wired" or nothing here; then the pad is shown as connected without a level.

use std::collections::HashSet;

use windows::Gaming::Input::RawGameController;
use windows::System::Power::BatteryStatus;
use windows::Win32::UI::Input::XboxController::{
    XInputGetBatteryInformation, XInputGetState, BATTERY_DEVTYPE_GAMEPAD, XINPUT_BATTERY_INFORMATION, XINPUT_STATE,
};

use super::Ctx;
use crate::model::{Device, Kind};

struct Wgi {
    vid: u16,
    pid: u16,
    name: String,
    level: u8,
    charging: bool,
}

fn wgi_reports(ctx: &mut Ctx) -> Vec<Wgi> {
    let mut out = Vec::new();
    let Ok(list) = RawGameController::RawGameControllers() else {
        return out;
    };
    let n = list.Size().unwrap_or(0);
    for i in 0..n {
        let Ok(c) = list.GetAt(i) else { continue };
        let vid = c.HardwareVendorId().unwrap_or(0);
        let pid = c.HardwareProductId().unwrap_or(0);
        let name = c.DisplayName().map(|s| s.to_string()).unwrap_or_default();
        let Ok(report) = c.TryGetBatteryReport() else { continue };
        let status = report.Status().unwrap_or(BatteryStatus::NotPresent);
        let remain = report.RemainingCapacityInMilliwattHours().and_then(|r| r.Value()).ok();
        let full = report.FullChargeCapacityInMilliwattHours().and_then(|r| r.Value()).ok();
        let rate = report.ChargeRateInMilliwatts().and_then(|r| r.Value()).ok();
        ctx.note(format!(
            "[WGI] {vid:04x}:{pid:04x} '{name}' status={} remain={remain:?} full={full:?} rate={rate:?}",
            status.0
        ));
        if status == BatteryStatus::NotPresent {
            continue;
        }
        let (Some(r), Some(f)) = (remain, full) else { continue };
        if f <= 0 || r < 0 || r > f {
            continue;
        }
        if r == 1000 && f == 1000 && rate.is_none() {
            continue; // placeholder
        }
        out.push(Wgi {
            vid,
            pid,
            name,
            level: ((r as f64) * 100.0 / f as f64).round() as u8,
            charging: status == BatteryStatus::Charging,
        });
    }
    out
}

pub fn poll(ctx: &mut Ctx, owned: &mut HashSet<(u16, u16)>) -> Vec<Device> {
    let mut slots = Vec::new();
    for slot in 0..4u32 {
        let mut state = XINPUT_STATE::default();
        if unsafe { XInputGetState(slot, &mut state) } != 0 {
            continue;
        }
        let mut bat = XINPUT_BATTERY_INFORMATION::default();
        let ok = unsafe { XInputGetBatteryInformation(slot, BATTERY_DEVTYPE_GAMEPAD, &mut bat) } == 0;
        ctx.note(format!(
            "[XInput] slot {slot}: ok={ok} type={} level={}",
            bat.BatteryType.0, bat.BatteryLevel.0
        ));
        slots.push((slot, ok, bat.BatteryType.0, bat.BatteryLevel.0));
    }

    let wgi: Vec<Wgi> = wgi_reports(ctx)
        .into_iter()
        .filter(|w| w.vid != 0x054c && !owned.contains(&(w.vid, w.pid)))
        .collect();
    let mut out = Vec::new();

    // A real WGI percentage wins. With several pads, list order is not slot order, so
    // each report becomes its own entry keyed by its hardware id.
    if !wgi.is_empty() && (slots.len() <= 1 || wgi.len() == slots.len()) {
        for (i, w) in wgi.iter().enumerate() {
            owned.insert((w.vid, w.pid));
            let name = if w.name.trim().is_empty() || w.name.to_ascii_lowercase().contains("hid") {
                "Controller".to_string()
            } else {
                w.name.clone()
            };
            out.push(
                Device::new(
                    format!("pad:{:04x}{:04x}:{i}", w.vid, w.pid),
                    name,
                    Kind::Gamepad,
                    Some(w.level),
                    "Windows.Gaming.Input",
                )
                .charging(w.charging),
            );
        }
        return out;
    }

    let multi = slots.len() > 1;
    for (n, (slot, ok, kind, grade)) in slots.into_iter().enumerate() {
        let name = if multi {
            format!("Controller {}", n + 1)
        } else {
            "Controller".to_string()
        };
        let key = format!("xinput:{slot}");
        // type 0 disconnected, 1 wired, 2 alkaline, 3 NiMH, 0xFF unknown
        let dev = match (ok, kind) {
            (true, 2 | 3) if grade <= 3 => {
                let level = [5u8, 20, 55, 100][grade as usize];
                Device::new(key, name, Kind::Gamepad, Some(level), "XInput").approximate(true)
            }
            // "Wired" is also what 2.4 GHz dongles in Xbox 360 mode report: there is no level
            // and no charging state to show. Left out, the pad is listed as found without a level.
            (true, 1) => {
                ctx.note("  slot reports a wired pad: no battery data (dongles in Xbox 360 mode do this)");
                continue;
            }
            _ => Device::new(key, name, Kind::Gamepad, None, "XInput"),
        };
        out.push(dev);
    }
    out
}
