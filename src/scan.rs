//! "Scan report": every HID collection on the machine plus what each reader saw.
//! It is what to send when a device is not detected.

use std::fmt::Write;
use std::path::PathBuf;

use crate::hid;
use crate::model::Device;

pub fn report(devices: &[Device], log: &[String]) -> Option<PathBuf> {
    let mut s = String::new();
    let _ = writeln!(s, "HaloLite {} scan report", env!("CARGO_PKG_VERSION"));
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
    let _ = writeln!(s, "\n== Reader log ==");
    for l in log {
        let _ = writeln!(s, "  {l}");
    }
    let _ = writeln!(s, "\n== HID collections ==");
    let _ = writeln!(s, "  VID:PID    page:usage  in/out/feat  if  bt  product");
    let mut all = hid::enumerate();
    all.sort_by_key(|d| (d.vid, d.pid, d.interface, d.usage_page, d.usage));
    for d in all {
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
    let path = std::env::temp_dir().join("HaloLite-scan.txt");
    std::fs::write(&path, s).ok()?;
    Some(path)
}
