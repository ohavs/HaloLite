//! Rapoo receivers (VID 24AE, any PID): listen to the vendor collections for the battery
//! frames the receiver pushes by itself. Read-only: nothing is written to the device.
//!
//! Source: HaloBattery RapooProvider.cs (providers/rapoo.py, #109 / #215). The collection
//! layout (interface 1, FF00:0002 and FF00:000E) is the one of the VT9 Pro family; it is
//! generalised here from the known PIDs to every 24AE receiver that exposes it.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::Ctx;
use crate::hid::{self, HidDevice, HidInfo};
use crate::model::{friendly_name, Device, Kind};
use crate::protocol::rapoo::parse;
use crate::protocol::rapoo_query::{self, Reply};

const VID: u16 = 0x24ae;

/// The collection that answered last time, per PID: later polls listen there first.
static CHOSEN: Mutex<Option<HashMap<u16, String>>> = Mutex::new(None);

fn known_name(pid: u16) -> Option<(&'static str, Kind)> {
    Some(match pid {
        0x1413 | 0x4613 => ("Rapoo VT7", Kind::Mouse),
        0x1924 | 0x4824 => ("Rapoo V700DIY-98", Kind::Keyboard),
        0x14a9 => ("Rapoo VT9 Pro V2", Kind::Mouse),
        0x185a | 0x418a => ("Rapoo VT9 Pro", Kind::Mouse),
        0x1870 => ("Rapoo MT760", Kind::Mouse),
        _ => return None,
    })
}

fn listen(info: &HidInfo, budget: Duration, ctx: &mut Ctx) -> Option<(u8, bool)> {
    let dev = HidDevice::open_read(info).or_else(|| HidDevice::open(info))?;
    let start = Instant::now();
    let mut heard = 0;
    while start.elapsed() < budget {
        let r = dev.read(250);
        if r.is_empty() {
            continue;
        }
        if let Some(v) = parse(&r) {
            return Some(v);
        }
        if heard < 4 {
            ctx.note(format!("    report: {}", hid::hex(&r, 12)));
        }
        heard += 1;
    }
    ctx.note(format!("    nothing usable in {:.1} s ({heard} other reports)", budget.as_secs_f32()));
    None
}

/// MT760 battery request on FF00:000E (only on PIDs whose protocol is known).
fn query(info: &HidInfo, ctx: &mut Ctx) -> Option<Option<(u8, bool)>> {
    let dev = HidDevice::open(info)?;
    let req = rapoo_query::request();
    if !dev.write(&req) && !dev.set_output_report(&req) {
        ctx.note("    request refused");
        return None;
    }
    let len = (info.input_len as usize).max(rapoo_query::LEN) as u16;
    for _ in 0..12 {
        std::thread::sleep(Duration::from_millis(60));
        let Some(r) = dev.get_input_report(rapoo_query::REPORT, len) else { continue };
        match rapoo_query::parse(&r) {
            Some(Reply::Level(l, c)) => return Some(Some((l, c))),
            Some(Reply::Offline) => {
                ctx.note("    receiver answered: mouse asleep or off");
                return Some(None);
            }
            Some(Reply::Busy) => continue,
            None => ctx.note(format!("    reply: {}", hid::hex(&r, 8))),
        }
    }
    ctx.note("    no reply");
    None
}

pub fn poll(ctx: &mut Ctx, owned: &mut HashSet<(u16, u16)>) -> Vec<Device> {
    let mut pids: Vec<u16> = ctx.hid.iter().filter(|d| d.vid == VID).map(|d| d.pid).collect();
    pids.sort_unstable();
    pids.dedup();
    let mut out = Vec::new();
    for pid in pids {
        if owned.contains(&(VID, pid)) {
            continue;
        }
        let mine: Vec<HidInfo> = ctx.hid.iter().filter(|d| d.vid == VID && d.pid == pid).cloned().collect();
        let mut candidates: Vec<HidInfo> = mine
            .iter()
            .filter(|d| d.usage_page == 0xff00 && (d.usage == 0x02 || d.usage == 0x0e) && d.input_len >= 7)
            .cloned()
            .collect();
        if candidates.is_empty() {
            continue;
        }
        let chosen = CHOSEN.lock().ok().and_then(|c| c.as_ref().and_then(|m| m.get(&pid).cloned()));
        candidates.sort_by_key(|d| (Some(&d.path) != chosen.as_ref(), d.usage != 0x02));
        candidates.dedup_by(|a, b| a.path == b.path);

        let product = mine.iter().map(|d| d.product.trim()).find(|p| !p.is_empty()).unwrap_or("");
        let has_mouse = mine.iter().any(|d| d.is_mouse());
        let (name, kind) = match known_name(pid) {
            Some((n, k)) => (n.to_string(), k),
            None => {
                let kind = if has_mouse { Kind::Mouse } else { Kind::Keyboard };
                (friendly_name(product, kind), kind)
            }
        };
        ctx.note(format!("[Rapoo] {VID:04x}:{pid:04x} '{product}', {} collection(s)", candidates.len()));
        if pid == 0x1870 {
            if let Some(info) = mine.iter().find(|d| d.usage_page == 0xff00 && d.usage == 0x0e) {
                ctx.note("  battery request on ff00:000e");
                match query(info, ctx) {
                    Some(Some((level, charging))) => {
                        ctx.note(format!("  -> {level}%{}", if charging { " charging" } else { "" }));
                        owned.insert((VID, pid));
                        out.push(Device::new(format!("rapoo:{pid:04x}"), name.clone(), kind, Some(level), "Rapoo").charging(charging));
                        continue;
                    }
                    // Receiver present, mouse asleep: keep the last level (greyed) instead of listening.
                    Some(None) => {
                        owned.insert((VID, pid));
                        continue;
                    }
                    None => {}
                }
            }
        }
        // One collection after a success; otherwise up to three (~5 s at most).
        let take = if chosen.is_some() { 1 } else { 3 };
        for (i, info) in candidates.iter().take(take).enumerate() {
            ctx.note(format!("  listening on {:04x}:{:04x}", info.usage_page, info.usage));
            let budget = Duration::from_millis(if i == 0 { 3000 } else { 1000 });
            if let Some((level, charging)) = listen(info, budget, ctx) {
                ctx.note(format!("  -> {level}%{}", if charging { " charging" } else { "" }));
                if let Ok(mut c) = CHOSEN.lock() {
                    c.get_or_insert_with(HashMap::new).insert(pid, info.path.clone());
                }
                owned.insert((VID, pid));
                let key = format!("rapoo:{pid:04x}");
                out.push(Device::new(key, name.clone(), kind, Some(level), "Rapoo").charging(charging));
                break;
            }
        }
        if !owned.contains(&(VID, pid)) {
            if let Ok(mut c) = CHOSEN.lock() {
                if let Some(m) = c.as_mut() {
                    m.remove(&pid);
                }
            }
        }
    }
    out
}
