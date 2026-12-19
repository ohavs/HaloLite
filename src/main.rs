//! HaloLite - wireless device batteries in the Windows tray.
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod hid;
mod model;
mod protocol;
mod providers;
mod render;
mod scan;
mod settings;
mod update;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use model::{Device, Kind};
use render::{Fonts, Theme};
use settings::Settings;

const WM_POLL_DONE: u32 = WM_APP + 1;
const WM_TRAY: u32 = WM_APP + 2;
const WM_SCAN_DONE: u32 = WM_APP + 3;
const WM_UPDATE_FOUND: u32 = WM_APP + 4;
const WM_UPDATE_NONE: u32 = WM_APP + 5;
const WM_UPDATE_DONE: u32 = WM_APP + 6;

const ID_SHOW: usize = 1;
const ID_REFRESH: usize = 2;
const ID_PER_DEVICE: usize = 3;
const ID_SINGLE: usize = 4;
const ID_AUTOSTART: usize = 5;
const ID_SCAN: usize = 6;
const ID_EXIT: usize = 9;
const ID_CHECK_UPDATE: usize = 10;
const ID_INSTALL_UPDATE: usize = 11;
const NIN_BALLOONUSERCLICK_CODE: u32 = WM_USER + 5;
/// Automatic update check interval.
const UPDATE_EVERY: Duration = Duration::from_secs(24 * 3600);

const POLL_EVERY: Duration = Duration::from_secs(60);
/// A device that stops answering (mouse asleep) keeps its last value, greyed, this long.
const KEEP_ASLEEP: Duration = Duration::from_secs(10 * 60);
const SUMMARY_ID: u32 = 1;

enum Req {
    Poll,
    Scan,
}

enum UpdateReq {
    Check { manual: bool },
    Install(update::Release),
}

struct PollResult {
    devices: Vec<Device>,
}

struct Tracked {
    device: Device,
    seen: Instant,
}

impl Tracked {
    fn asleep(&self) -> bool {
        self.seen.elapsed() > POLL_EVERY + Duration::from_secs(30)
    }
}

struct App {
    hwnd: HWND,
    flyout: HWND,
    settings: Settings,
    fonts: Fonts,
    devices: Vec<Tracked>,
    icons: HashMap<String, (u32, HICON)>,
    next_id: u32,
    tx: Sender<Req>,
    taskbar_created: u32,
    updates: Sender<UpdateReq>,
    pending_update: Option<update::Release>,
    update_balloon_shown: bool,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

thread_local! {
    /// When the flyout last closed (kept outside App: it is set from inside window messages).
    static FLYOUT_HIDDEN_AT: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with the app state. Windows can call back into the window procedure while the
/// state is in use (menus, activation); then this returns None instead of aborting.
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.try_borrow_mut().ok()?.as_mut().map(f))
}

fn app_busy() -> bool {
    APP.with(|a| a.try_borrow_mut().is_err())
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn kind_rank(k: Kind) -> u8 {
    match k {
        Kind::Mouse => 0,
        Kind::Keyboard => 1,
        Kind::Gamepad => 2,
        Kind::Headset => 3,
        Kind::Phone => 4,
        Kind::Other => 5,
    }
}

// ---------------------------------------------------------------- icons

fn icon_size() -> u32 {
    unsafe { GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForSystem()).max(16) as u32 }
}

fn pixmap_to_icon(pm: &tiny_skia::Pixmap) -> Option<HICON> {
    let (w, h) = (pm.width() as i32, pm.height() as i32);
    // tiny-skia is premultiplied RGBA; icons want straight BGRA.
    let mut bgra = Vec::with_capacity(pm.data().len());
    for px in pm.data().chunks_exact(4) {
        let a = px[3] as u32;
        let un = |c: u8| if a == 0 { 0 } else { ((c as u32 * 255 + a / 2) / a).min(255) as u8 };
        bgra.extend_from_slice(&[un(px[2]), un(px[1]), un(px[0]), px[3]]);
    }
    unsafe {
        let color = CreateBitmap(w, h, 1, 32, Some(bgra.as_ptr() as *const _));
        let mask_bits = vec![0u8; ((w + 15) / 16 * 2 * h) as usize];
        let mask = CreateBitmap(w, h, 1, 1, Some(mask_bits.as_ptr() as *const _));
        let info = ICONINFO {
            fIcon: TRUE,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: color,
        };
        let icon = CreateIconIndirect(&info).ok();
        let _ = DeleteObject(color);
        let _ = DeleteObject(mask);
        icon
    }
}

fn set_tip(nid: &mut NOTIFYICONDATAW, tip: &str) {
    let w: Vec<u16> = tip.encode_utf16().take(nid.szTip.len() - 1).collect();
    nid.szTip = [0; 128];
    nid.szTip[..w.len()].copy_from_slice(&w);
}

fn notify(hwnd: HWND, id: u32, icon: HICON, tip: &str, add: bool) {
    unsafe {
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: id,
            uFlags: NIF_ICON | NIF_TIP | NIF_MESSAGE | NIF_SHOWTIP,
            uCallbackMessage: WM_TRAY,
            hIcon: icon,
            ..Default::default()
        };
        set_tip(&mut nid, tip);
        if add {
            let _ = Shell_NotifyIconW(NIM_ADD, &nid);
            nid.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &nid);
        } else if !Shell_NotifyIconW(NIM_MODIFY, &nid).as_bool() {
            let _ = Shell_NotifyIconW(NIM_ADD, &nid);
            nid.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &nid);
        }
    }
}

fn remove_icon(hwnd: HWND, id: u32) {
    unsafe {
        let nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: id,
            ..Default::default()
        };
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

fn summary_tip(devices: &[Tracked]) -> String {
    if devices.is_empty() {
        return "HaloLite - no devices yet".into();
    }
    let mut tip = String::new();
    for t in devices {
        let d = &t.device;
        let lvl = match d.level {
            Some(l) if d.approximate => format!("~{l}%"),
            Some(l) => format!("{l}%"),
            None => "-".into(),
        };
        let mark = if d.charging {
            " \u{26A1}"
        } else if t.asleep() {
            " (asleep)"
        } else {
            ""
        };
        let mut name: String = d.name.chars().take(22).collect();
        if d.name.chars().count() > 22 {
            name.push('\u{2026}');
        }
        let line = format!("{name}  {lvl}{mark}\n");
        if tip.encode_utf16().count() + line.encode_utf16().count() > 127 {
            break;
        }
        tip.push_str(&line);
    }
    tip.trim_end().to_string()
}

impl App {
    fn taskbar_theme(&self) -> Theme {
        Theme::new(settings::theme().0)
    }

    /// Bring tray icons in line with the device list and the display mode.
    fn refresh_icons(&mut self, force_add: bool) {
        let theme = self.taskbar_theme();
        let size = icon_size();
        let mut wanted: Vec<(String, Option<usize>)> = Vec::new();
        if self.settings.per_device && !self.devices.is_empty() {
            for (i, t) in self.devices.iter().enumerate() {
                wanted.push((t.device.key.clone(), Some(i)));
            }
        } else {
            wanted.push(("__summary".into(), None));
        }

        // Remove icons no longer wanted.
        let keep: Vec<&String> = wanted.iter().map(|(k, _)| k).collect();
        let stale: Vec<String> = self.icons.keys().filter(|k| !keep.contains(k)).cloned().collect();
        for k in stale {
            if let Some((id, icon)) = self.icons.remove(&k) {
                remove_icon(self.hwnd, id);
                unsafe {
                    let _ = DestroyIcon(icon);
                }
            }
        }

        for (key, idx) in wanted {
            let (pm, tip) = match idx {
                Some(i) => {
                    let t = &self.devices[i];
                    (render::tray_icon(size, Some(&t.device), t.asleep(), &theme, &self.fonts), {
                        let mut tip = t.device.tooltip();
                        if t.asleep() {
                            tip.push_str(" (asleep)");
                        }
                        tip
                    })
                }
                None => {
                    // The summary icon shows the device that most needs attention.
                    let low = self
                        .devices
                        .iter()
                        .filter(|t| t.device.level.is_some())
                        .min_by_key(|t| t.device.level.unwrap());
                    (
                        render::tray_icon(size, low.map(|t| &t.device), false, &theme, &self.fonts),
                        summary_tip(&self.devices),
                    )
                }
            };
            let Some(icon) = pixmap_to_icon(&pm) else { continue };
            let (id, add) = match self.icons.get(&key) {
                Some(&(id, old)) => {
                    unsafe {
                        let _ = DestroyIcon(old);
                    }
                    (id, force_add)
                }
                None => {
                    let id = if key == "__summary" {
                        SUMMARY_ID
                    } else {
                        self.next_id += 1;
                        self.next_id
                    };
                    (id, true)
                }
            };
            notify(self.hwnd, id, icon, &tip, add);
            self.icons.insert(key, (id, icon));
        }
    }

    fn merge(&mut self, fresh: Vec<Device>) {
        let now = Instant::now();
        for d in fresh {
            match self.devices.iter_mut().find(|t| t.device.key == d.key) {
                Some(t) => {
                    t.device = d;
                    t.seen = now;
                }
                None => self.devices.push(Tracked { device: d, seen: now }),
            }
        }
        // Devices without a level (e.g. an XInput pad) are not worth keeping once gone.
        self.devices
            .retain(|t| t.seen == now || (t.device.level.is_some() && t.seen.elapsed() < KEEP_ASLEEP));
        self.devices
            .sort_by(|a, b| (kind_rank(a.device.kind), &a.device.name).cmp(&(kind_rank(b.device.kind), &b.device.name)));
    }

    /// A notification balloon on the first tray icon.
    fn balloon(&self, title: &str, body: &str) {
        let Some(&(id, _)) = self.icons.values().min_by_key(|(id, _)| *id) else {
            return;
        };
        unsafe {
            let mut nid = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: self.hwnd,
                uID: id,
                uFlags: NIF_INFO,
                dwInfoFlags: NIIF_INFO,
                ..Default::default()
            };
            let t: Vec<u16> = title.encode_utf16().take(63).collect();
            nid.szInfoTitle[..t.len()].copy_from_slice(&t);
            let b: Vec<u16> = body.encode_utf16().take(255).collect();
            nid.szInfo[..b.len()].copy_from_slice(&b);
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    fn install_update(&mut self) {
        if let Some(r) = self.pending_update.clone() {
            self.balloon("HaloLite", &format!("Downloading version {}...", r.version));
            let _ = self.updates.send(UpdateReq::Install(r));
        }
    }

    /// Build the context menu. It is shown by `open_menu`, outside the state borrow.
    fn build_menu(&mut self) -> Option<HMENU> {
        unsafe {
            let Ok(menu) = CreatePopupMenu() else { return None };
            let check = |on: bool| if on { MF_CHECKED } else { MF_UNCHECKED };
            if let Some(r) = &self.pending_update {
                let label = wide(&format!("Install update {}", r.version));
                let _ = AppendMenuW(menu, MF_STRING, ID_INSTALL_UPDATE, PCWSTR(label.as_ptr()));
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            }
            let _ = AppendMenuW(menu, MF_STRING, ID_SHOW, w!("Show devices"));
            let _ = SetMenuDefaultItem(menu, ID_SHOW as u32, 0);
            let _ = AppendMenuW(menu, MF_STRING, ID_REFRESH, w!("Refresh now"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(
                menu,
                MF_STRING | check(self.settings.per_device),
                ID_PER_DEVICE,
                w!("One icon per device"),
            );
            let _ = AppendMenuW(
                menu,
                MF_STRING | check(!self.settings.per_device),
                ID_SINGLE,
                w!("Single summary icon"),
            );
            let _ = AppendMenuW(
                menu,
                MF_STRING | check(settings::autostart_enabled()),
                ID_AUTOSTART,
                w!("Start with Windows"),
            );
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, ID_SCAN, w!("Scan report (for undetected devices)..."));
            let check_label = wide(&format!("Check for updates (v{})", env!("CARGO_PKG_VERSION")));
            let _ = AppendMenuW(menu, MF_STRING, ID_CHECK_UPDATE, PCWSTR(check_label.as_ptr()));
            let _ = AppendMenuW(menu, MF_STRING, ID_EXIT, w!("Exit"));
            Some(menu)
        }
    }

    /// Decide what a click on the icon does; the window calls happen in `toggle_flyout`.
    fn plan_flyout(&mut self, anchor: POINT) -> FlyoutPlan {
        unsafe {
            if IsWindowVisible(self.flyout).as_bool() {
                return FlyoutPlan::Hide(self.flyout);
            }
            // A click on the icon first deactivates (hides) the flyout; don't reopen it at once.
            if FLYOUT_HIDDEN_AT.get().map_or(false, |t| t.elapsed() < Duration::from_millis(300)) {
                return FlyoutPlan::Nothing;
            }
            let monitor = MonitorFromPoint(anchor, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let _ = GetMonitorInfoW(monitor, &mut mi);
            let (mut dx, mut dy) = (96u32, 96u32);
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            let scale = dx as f32 / 96.0;

            let theme = Theme::new(settings::theme().1);
            let rows: Vec<render::FlyoutRow> = self
                .devices
                .iter()
                .map(|t| render::FlyoutRow {
                    device: &t.device,
                    asleep: t.asleep(),
                })
                .collect();
            let pm = render::flyout(scale, &rows, &theme, &self.fonts);
            let (w, h) = (pm.width() as i32, pm.height() as i32);

            // Sit next to the taskbar, by the tray, inside the work area.
            let work = mi.rcWork;
            let gap = (12.0 * scale) as i32;
            let mut x = anchor.x - w / 2;
            let mut y = if work.bottom < mi.rcMonitor.bottom {
                work.bottom - h - gap
            } else if work.top > mi.rcMonitor.top {
                work.top + gap
            } else {
                anchor.y - h - gap
            };
            if work.right < mi.rcMonitor.right {
                x = work.right - w - gap;
                y = anchor.y - h / 2;
            } else if work.left > mi.rcMonitor.left {
                x = work.left + gap;
                y = anchor.y - h / 2;
            }
            // max/min instead of clamp: clamp panics when the work area is smaller than the card.
            x = x.min(work.right - w - gap).max(work.left + gap);
            y = y.min(work.bottom - h - gap).max(work.top + gap);
            FlyoutPlan::Show(self.flyout, pm, x, y)
        }
    }
}

enum FlyoutPlan {
    Nothing,
    Hide(HWND),
    Show(HWND, tiny_skia::Pixmap, i32, i32),
}

/// Open or close the flyout. Window calls run with the state released: showing and
/// activating the flyout makes Windows call back into the window procedures at once.
fn toggle_flyout(anchor: POINT) {
    let Some(plan) = with_app(|app| app.plan_flyout(anchor)) else {
        return;
    };
    unsafe {
        match plan {
            FlyoutPlan::Nothing => {}
            FlyoutPlan::Hide(flyout) => {
                let _ = ShowWindow(flyout, SW_HIDE);
            }
            FlyoutPlan::Show(flyout, pm, x, y) => {
                present_layered(flyout, &pm, x, y);
                let _ = ShowWindow(flyout, SW_SHOW);
                let _ = SetForegroundWindow(flyout);
            }
        }
    }
}

/// Show the context menu. TrackPopupMenu runs its own message loop, so the state must be free.
fn open_menu(hwnd: HWND) {
    let Some(Some(menu)) = with_app(|app| app.build_menu()) else {
        return;
    };
    unsafe {
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let _ = TrackPopupMenu(menu, TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, pt.x, pt.y, 0, hwnd, None);
        let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
    }
}

/// Paint a premultiplied pixmap into a layered window.
unsafe fn present_layered(hwnd: HWND, pm: &tiny_skia::Pixmap, x: i32, y: i32) {
    let (w, h) = (pm.width() as i32, pm.height() as i32);
    let screen = GetDC(HWND::default());
    let mem = CreateCompatibleDC(screen);
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
    if let Ok(dib) = CreateDIBSection(screen, &bmi, DIB_RGB_COLORS, &mut bits, HANDLE::default(), 0) {
        let dst = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);
        for (d, s) in dst.chunks_exact_mut(4).zip(pm.data().chunks_exact(4)) {
            d.copy_from_slice(&[s[2], s[1], s[0], s[3]]);
        }
        let old = SelectObject(mem, dib);
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let pos = POINT { x, y };
        let size = SIZE { cx: w, cy: h };
        let src = POINT::default();
        let _ = UpdateLayeredWindow(
            hwnd,
            screen,
            Some(&pos),
            Some(&size),
            mem,
            Some(&src),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        );
        SelectObject(mem, old);
        let _ = DeleteObject(dib);
    }
    let _ = DeleteDC(mem);
    ReleaseDC(HWND::default(), screen);
}

// ---------------------------------------------------------------- window procs

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_POLL_DONE if app_busy() => {
                // Re-deliver after the menu / flyout call that holds the state returns.
                let _ = PostMessageW(hwnd, msg, wparam, lparam);
                LRESULT(0)
            }
            WM_POLL_DONE => {
                let result = Box::from_raw(lparam.0 as *mut PollResult);
                with_app(|app| {
                    app.merge(result.devices);
                    app.refresh_icons(false);
                });
                LRESULT(0)
            }
            WM_SCAN_DONE => {
                let path = Box::from_raw(lparam.0 as *mut Option<PathBuf>);
                if let Some(p) = *path {
                    let file = wide(&p.display().to_string());
                    ShellExecuteW(
                        hwnd,
                        w!("open"),
                        w!("notepad.exe"),
                        PCWSTR(file.as_ptr()),
                        PCWSTR::null(),
                        SW_SHOWNORMAL,
                    );
                }
                LRESULT(0)
            }
            WM_UPDATE_FOUND if app_busy() => {
                // Re-deliver after the menu / flyout call that holds the state returns.
                let _ = PostMessageW(hwnd, msg, wparam, lparam);
                LRESULT(0)
            }
            WM_UPDATE_FOUND => {
                let release = *Box::from_raw(lparam.0 as *mut update::Release);
                with_app(|app| {
                    let first = !app.update_balloon_shown || app.pending_update.as_ref().map(|r| &r.version) != Some(&release.version);
                    if first {
                        app.balloon(
                            &format!("HaloLite {} is available", release.version),
                            "Click here, or right-click the icon > Install update.",
                        );
                        app.update_balloon_shown = true;
                    }
                    app.pending_update = Some(release);
                });
                LRESULT(0)
            }
            WM_UPDATE_NONE => {
                with_app(|app| app.balloon("HaloLite", &format!("You have the latest version ({}).", env!("CARGO_PKG_VERSION"))));
                LRESULT(0)
            }
            WM_UPDATE_DONE if app_busy() => {
                // Re-deliver after the menu / flyout call that holds the state returns.
                let _ = PostMessageW(hwnd, msg, wparam, lparam);
                LRESULT(0)
            }
            WM_UPDATE_DONE => {
                let result = *Box::from_raw(lparam.0 as *mut Result<PathBuf, String>);
                match result {
                    Ok(exe) => {
                        if std::process::Command::new(&exe).arg("--updated").spawn().is_ok() {
                            let _ = DestroyWindow(hwnd);
                        }
                    }
                    Err(e) => {
                        let text = wide(&format!("The update could not be installed:\n{e}"));
                        MessageBoxW(hwnd, PCWSTR(text.as_ptr()), w!("HaloLite"), MB_ICONWARNING);
                    }
                }
                LRESULT(0)
            }
            WM_TRAY => {
                let event = (lparam.0 & 0xffff) as u32;
                let anchor = POINT {
                    x: (wparam.0 & 0xffff) as i16 as i32,
                    y: ((wparam.0 >> 16) & 0xffff) as i16 as i32,
                };
                match event {
                    WM_CONTEXTMENU => {
                        open_menu(hwnd);
                    }
                    NIN_SELECT_CODE | NIN_KEYSELECT_CODE => {
                        toggle_flyout(anchor);
                    }
                    NIN_BALLOONUSERCLICK_CODE => {
                        with_app(|app| app.install_update());
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_COMMAND => {
                let id = wparam.0 & 0xffff;
                match id {
                    ID_SHOW => {
                        let mut pt = POINT::default();
                        let _ = GetCursorPos(&mut pt);
                        toggle_flyout(pt);
                    }
                    ID_REFRESH => {
                        with_app(|app| {
                            let _ = app.tx.send(Req::Poll);
                        });
                    }
                    ID_PER_DEVICE | ID_SINGLE => {
                        with_app(|app| {
                            app.settings.per_device = id == ID_PER_DEVICE;
                            app.settings.save();
                            app.refresh_icons(false);
                        });
                    }
                    ID_AUTOSTART => settings::set_autostart(!settings::autostart_enabled()),
                    ID_SCAN => {
                        with_app(|app| {
                            let _ = app.tx.send(Req::Scan);
                        });
                    }
                    ID_CHECK_UPDATE => {
                        with_app(|app| {
                            let _ = app.updates.send(UpdateReq::Check { manual: true });
                        });
                    }
                    ID_INSTALL_UPDATE => {
                        with_app(|app| app.install_update());
                    }
                    ID_EXIT => {
                        let _ = DestroyWindow(hwnd);
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_SETTINGCHANGE | WM_DISPLAYCHANGE | WM_DPICHANGED => {
                with_app(|app| app.refresh_icons(false));
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_DESTROY => {
                with_app(|app| {
                    for (_, (id, icon)) in app.icons.drain() {
                        remove_icon(app.hwnd, id);
                        let _ = DestroyIcon(icon);
                    }
                });
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => {
                let recreate = with_app(|app| app.taskbar_created == msg && msg != 0).unwrap_or(false);
                if recreate {
                    // Explorer restarted: every icon must be added again.
                    with_app(|app| app.refresh_icons(true));
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
        }
    }
}

extern "system" fn flyout_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_ACTIVATE if (wparam.0 & 0xffff) as u32 == WA_INACTIVE => {
                let _ = ShowWindow(hwnd, SW_HIDE);
                FLYOUT_HIDDEN_AT.set(Some(Instant::now()));
                LRESULT(0)
            }
            WM_KEYDOWN if wparam.0 as u16 == VK_ESCAPE_CODE => {
                let _ = ShowWindow(hwnd, SW_HIDE);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}
const VK_ESCAPE_CODE: u16 = 0x1B;
const NIN_SELECT_CODE: u32 = WM_USER;
const NIN_KEYSELECT_CODE: u32 = WM_USER + 1;

// ---------------------------------------------------------------- worker

fn spawn_worker(hwnd: HWND) -> Sender<Req> {
    let (tx, rx) = channel::<Req>();
    let target = hwnd.0 as isize;
    std::thread::spawn(move || {
        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
        }
        let post = |msg: u32, ptr: isize| unsafe {
            let _ = PostMessageW(HWND(target as *mut _), msg, WPARAM(0), LPARAM(ptr));
        };
        // Windows.Gaming.Input fills its controller list a moment after first use,
        // so the second poll comes quickly.
        let mut wait = Duration::from_secs(4);
        let mut first = true;
        loop {
            let req = if first {
                first = false;
                Req::Poll
            } else {
                match rx.recv_timeout(wait) {
                    Ok(r) => r,
                    Err(RecvTimeoutError::Timeout) => Req::Poll,
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            };
            let (devices, log) = providers::poll_all();
            if let Req::Scan = req {
                let path = scan::report(&devices, &log);
                post(WM_SCAN_DONE, Box::into_raw(Box::new(path)) as isize);
            }
            post(WM_POLL_DONE, Box::into_raw(Box::new(PollResult { devices })) as isize);
            wait = POLL_EVERY;
        }
    });
    tx
}

fn spawn_updater(hwnd: HWND) -> Sender<UpdateReq> {
    let (tx, rx) = channel::<UpdateReq>();
    let target = hwnd.0 as isize;
    std::thread::spawn(move || {
        let post = |msg: u32, ptr: isize| unsafe {
            let _ = PostMessageW(HWND(target as *mut _), msg, WPARAM(0), LPARAM(ptr));
        };
        // First automatic check shortly after start, then once a day.
        let mut wait = Duration::from_secs(30);
        loop {
            let req = match rx.recv_timeout(wait) {
                Ok(r) => r,
                Err(RecvTimeoutError::Timeout) => UpdateReq::Check { manual: false },
                Err(RecvTimeoutError::Disconnected) => break,
            };
            match req {
                UpdateReq::Check { manual } => {
                    match update::check() {
                        Some(r) => post(WM_UPDATE_FOUND, Box::into_raw(Box::new(r)) as isize),
                        None if manual => post(WM_UPDATE_NONE, 0),
                        None => {}
                    }
                    wait = UPDATE_EVERY;
                }
                UpdateReq::Install(r) => {
                    let result = update::install(&r);
                    post(WM_UPDATE_DONE, Box::into_raw(Box::new(result)) as isize);
                }
            }
        }
    });
    tx
}

// ---------------------------------------------------------------- main

/// Record crashes in %APPDATA%\HaloLite\crash.log (the app has no console).
fn install_crash_log() {
    std::panic::set_hook(Box::new(|info| {
        if let Some(dir) = std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("HaloLite")) {
            let _ = std::fs::create_dir_all(&dir);
            let line = format!(
                "{:?} HaloLite {}: {info}\n",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0),
                env!("CARGO_PKG_VERSION")
            );
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("crash.log")) {
                let _ = f.write_all(line.as_bytes());
            }
        }
    }));
}

fn main() {
    install_crash_log();
    unsafe {
        // After an update the previous instance may still be closing: wait for it.
        let updated = std::env::args().any(|a| a == "--updated");
        let mut tries = if updated { 40 } else { 1 };
        let _mutex = loop {
            match CreateMutexW(None, true, w!("Local\\HaloLite.SingleInstance")) {
                Ok(m) if GetLastError() != ERROR_ALREADY_EXISTS => break m,
                Ok(m) => {
                    let _ = CloseHandle(m);
                }
                Err(_) => {}
            }
            tries -= 1;
            if tries == 0 {
                return;
            }
            std::thread::sleep(Duration::from_millis(250));
        };
        if updated {
            update::cleanup_old();
        }
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        let Some(fonts) = Fonts::load() else {
            MessageBoxW(HWND::default(), w!("Could not load Windows fonts."), w!("HaloLite"), MB_ICONERROR);
            return;
        };

        let instance = HINSTANCE(GetModuleHandleW(None).unwrap_or_default().0);
        let main_class = w!("HaloLiteMain");
        let flyout_class = w!("HaloLiteFlyout");
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            lpszClassName: main_class,
            ..Default::default()
        });
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(flyout_proc),
            hInstance: instance,
            lpszClassName: flyout_class,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        });

        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            main_class,
            w!("HaloLite"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            HWND::default(),
            HMENU::default(),
            instance,
            None,
        ) else {
            return;
        };
        let Ok(flyout) = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            flyout_class,
            w!("HaloLite"),
            WS_POPUP,
            0,
            0,
            10,
            10,
            HWND::default(),
            HMENU::default(),
            instance,
            None,
        ) else {
            return;
        };

        let tx = spawn_worker(hwnd);
        let app = App {
            hwnd,
            flyout,
            settings: Settings::load(),
            fonts,
            devices: Vec::new(),
            icons: HashMap::new(),
            next_id: SUMMARY_ID,
            tx,
            taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
            updates: spawn_updater(hwnd),
            pending_update: None,
            update_balloon_shown: false,
        };
        APP.with(|a| *a.borrow_mut() = Some(app));
        with_app(|app| app.refresh_icons(true));

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
