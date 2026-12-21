//! Flydigi Vader 4 (Pro) family: the Flydigi Space Station service pipe (any pad mode), else
//! the dongle's vendor collection in DInput mode (04B4:2412). Read-only queries.
//! Protocol and sources: see crate::protocol::flydigi.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE};
use windows::Win32::Storage::FileSystem::{CreateFileW, ReadFile, WriteFile, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_MODE, OPEN_EXISTING};
use windows::Win32::System::Pipes::PeekNamedPipe;

use super::Ctx;
use crate::hid::HidDevice;
use crate::model::{Device, Kind};
use crate::protocol::flydigi::*;

const VID: u16 = 0x04b4;
const PID: u16 = 0x2412;
/// The same pad in Xbox 360 mode.
const XINPUT: (u16, u16) = (0x045e, 0x028e);

/// (level 0..6, connection) from the Space Station service, if it runs.
fn from_service() -> Option<(u8, u8)> {
    unsafe {
        let h = CreateFileW(
            w!("\\\\.\\pipe\\fcs.sock"),
            (GENERIC_READ | GENERIC_WRITE).0,
            FILE_SHARE_MODE(0),
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
        .ok()?;
        let req = pipe_request();
        let mut result = None;
        if WriteFile(h, Some(&req), None, None).is_ok() {
            let mut buf: Vec<u8> = Vec::new();
            let start = Instant::now();
            while start.elapsed() < Duration::from_millis(800) {
                let mut avail = 0u32;
                if PeekNamedPipe(h, None, 0, None, Some(&mut avail), None).is_err() {
                    break;
                }
                if avail == 0 {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                }
                let old = buf.len();
                buf.resize(old + avail as usize, 0);
                let mut got = 0u32;
                if ReadFile(h, Some(&mut buf[old..]), Some(&mut got), None).is_err() {
                    break;
                }
                buf.truncate(old + got as usize);
                if buf.len() >= PIPE_HEAD.len() && &buf[..PIPE_HEAD.len()] != PIPE_HEAD {
                    break;
                }
                if let Some(payload) = pipe_payload(&buf) {
                    result = parse_pipe(payload);
                    break;
                }
            }
        }
        let _ = CloseHandle(h);
        result
    }
}

pub fn poll(ctx: &mut Ctx, owned: &mut HashSet<(u16, u16)>) -> Vec<Device> {
    let present = ctx.hid.iter().any(|d| (d.vid, d.pid) == (VID, PID) || (d.vid, d.pid) == XINPUT);
    if !present || owned.contains(&(VID, PID)) {
        return Vec::new();
    }
    let name = ctx
        .hid
        .iter()
        .filter(|d| (d.vid, d.pid) == XINPUT || (d.vid, d.pid) == (VID, PID))
        .find_map(|d| {
            let p = d.product.to_ascii_lowercase();
            p.contains("flydigi").then(|| {
                let inner = d.product.trim().trim_start_matches("Controller").trim().trim_matches(['(', ')']);
                if inner.is_empty() { "Flydigi controller".to_string() } else { inner.to_string() }
            })
        });

    if let Some((level, conn)) = from_service() {
        ctx.note(format!("[Flydigi] Space Station service: level {level}/6, connection {conn}"));
        owned.insert((VID, PID));
        owned.insert(XINPUT);
        let pct = (level as u32 * 100 / 6) as u8;
        return vec![Device::new("flydigi:pad", name.unwrap_or("Flydigi controller".into()), Kind::Gamepad, Some(pct), "Flydigi")
            .approximate(true)];
    }
    if name.is_some() {
        ctx.note("[Flydigi] Space Station service not running");
    }

    let infos: Vec<_> = ctx.hid.iter().filter(|d| (d.vid, d.pid) == (VID, PID) && d.usage_page == 0xffa0).cloned().collect();
    for info in infos {
        let Some(dev) = HidDevice::open(&info) else { continue };
        dev.drain();
        if !dev.write(&dinput_request()) {
            ctx.note("[Flydigi] DInput query refused");
            continue;
        }
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(1000) {
            let r = dev.read(200);
            let Some(level) = parse_dinput(&r) else { continue };
            ctx.note(format!("[Flydigi] DInput mode: level {level}"));
            owned.insert((VID, PID));
            owned.insert(XINPUT);
            let label = name.clone().unwrap_or("Flydigi controller".into());
            let d = if level == 6 {
                Device::new("flydigi:pad", label, Kind::Gamepad, None, "Flydigi").charging(true)
            } else {
                Device::new("flydigi:pad", label, Kind::Gamepad, Some((level as u32 * 20) as u8), "Flydigi").approximate(true)
            };
            return vec![d];
        }
    }
    Vec::new()
}
