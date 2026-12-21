//! Diagnostic report: what each reader saw, every HID collection on the machine, and the
//! feature reports the unread input devices answer to. It is what to send when a device
//! shows up without a battery level.

use std::collections::HashSet;
use std::fmt::Write;
use std::time::{Duration, Instant};

use crate::hid::{self, HidDevice};
use crate::model::Device;
use crate::providers::Unread;

/// Feature report ids worth asking an unknown device for (the low range plus ids that
/// known battery protocols use).
const PROBE_IDS: &[u8] = &[
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 0x10, 0x11, 0x13, 0x20, 0x51, 0x55, 0x5a, 0xa0, 0xb0, 0xba, 0xf0, 0xf7,
    0xfa, 0xfd, 0xfe, 0xff,
];

pub fn text(devices: &[Device], unread: &[Unread], log: &[String]) -> String {
    let mut s = String::new();
    let _ = writeln!(s, "HaloLite {} diagnostic report", env!("CARGO_PKG_VERSION"));
    let _ = writeln!(s, "\n== Devices read ({}) ==", devices.len());
    for d in devices {
        let _ = writeln!(
            s,
            "  {:<34} {:>5}  {}{}  via {}",
            d.name,
            d.level.map(|l| format!("{l}%")).unwrap_or("-".into()),
            d.kind.label(),
            if d.charging { " charging" } else { "" },
            d.source
        );
    }
    let _ = writeln!(s, "\n== Input devices without a battery level ({}) ==", unread.len());
    for u in unread {
        let _ = writeln!(
            s,
            "  {:04x}:{:04x}  {:<10} {}{}",
            u.vid,
            u.pid,
            u.kind.label(),
            u.name,
            if u.bluetooth { "  (bluetooth)" } else { "" }
        );
    }
    let _ = writeln!(s, "\n== Reader log ==");
    for l in log {
        let _ = writeln!(s, "  {l}");
    }

    let mut all = hid::enumerate();
    all.sort_by_key(|d| (d.vid, d.pid, d.interface, d.usage_page, d.usage));
    let _ = writeln!(s, "\n== HID collections ==");
    let _ = writeln!(s, "  VID:PID    page:usage  in/out/feat  if  bt  product");
    for d in &all {
        let _ = writeln!(
            s,
            "  {:04x}:{:04x}  {:04x}:{:04x}  {:>3}/{:>3}/{:>4}  {:>2}  {:<3} {}",
            d.vid,
            d.pid,
            d.usage_page,
            d.usage,
            d.input_len,
            d.output_len,
            d.feature_len,
            d.interface.map(|i| i.to_string()).unwrap_or("-".into()),
            if d.bluetooth { "yes" } else { "" },
            d.product
        );
    }

    // Feature reports of the unread devices: read-only GET_REPORT requests.
    let wanted: HashSet<(u16, u16)> = unread.iter().filter(|u| !u.wired).map(|u| (u.vid, u.pid)).collect();
    let _ = writeln!(s, "\n== Feature reports of devices without a level ==");
    let started = Instant::now();
    for info in all.iter().filter(|d| wanted.contains(&(d.vid, d.pid)) && d.feature_len > 0) {
        if started.elapsed() > Duration::from_secs(20) {
            let _ = writeln!(s, "  (stopped: time limit)");
            break;
        }
        let _ = writeln!(
            s,
            "  {:04x}:{:04x} {:04x}:{:04x} feat={} if={}",
            info.vid,
            info.pid,
            info.usage_page,
            info.usage,
            info.feature_len,
            info.interface.map(|i| i.to_string()).unwrap_or("-".into())
        );
        let Some(dev) = HidDevice::open_query(info) else {
            let _ = writeln!(s, "    cannot open");
            continue;
        };
        let mut slow = 0;
        for &id in PROBE_IDS {
            let t = Instant::now();
            if let Some(buf) = dev.get_feature(id, info.feature_len) {
                let _ = writeln!(s, "    id {id:02x}: {}", hid::hex(&buf, 64));
            }
            if t.elapsed() > Duration::from_millis(400) {
                slow += 1;
                if slow >= 3 {
                    let _ = writeln!(s, "    (device is slow to answer; stopped)");
                    break;
                }
            }
        }
    }

    // Reports the vendor collections push by themselves (read-only listening).
    let _ = writeln!(s, "\n== Reports pushed by devices without a level (move or type on them now) ==");
    let started = Instant::now();
    for info in all.iter().filter(|d| wanted.contains(&(d.vid, d.pid)) && d.usage_page >= 0xff00 && d.input_len > 0) {
        if started.elapsed() > Duration::from_secs(20) {
            let _ = writeln!(s, "  (stopped: time limit)");
            break;
        }
        let _ = writeln!(
            s,
            "  {:04x}:{:04x} {:04x}:{:04x} in={} if={}",
            info.vid,
            info.pid,
            info.usage_page,
            info.usage,
            info.input_len,
            info.interface.map(|i| i.to_string()).unwrap_or("-".into())
        );
        let Some(dev) = HidDevice::open_read(info) else {
            let _ = writeln!(s, "    cannot open");
            continue;
        };
        let t = Instant::now();
        let mut n = 0;
        while t.elapsed() < Duration::from_millis(2500) && n < 6 {
            let r = dev.read(250);
            if !r.is_empty() {
                let _ = writeln!(s, "    {}", hid::hex(&r, 40));
                n += 1;
            }
        }
        if n == 0 {
            let _ = writeln!(s, "    (nothing in 2.5 s)");
        }
    }
    s
}
