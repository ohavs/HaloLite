//! HaloLite - wireless device batteries in the Windows tray.
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod hid;
mod model;
mod protocol;
mod providers;
mod render;
mod scan;
mod settings;
mod ui;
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

use model::{Device, Kind, Unread};
use slint::ComponentHandle;
use render::{Fonts, Theme};
use settings::Settings;

const WM_POLL_DONE: u32 = WM_APP + 1;
const WM_TRAY: u32 = WM_APP + 2;
const WM_SCAN_DONE: u32 = WM_APP + 3;
const WM_UPDATE_FOUND: u32 = WM_APP + 4;
const WM_UPDATE_NONE: u32 = WM_APP + 5;
const WM_UPDATE_DONE: u32 = WM_APP + 6;
/// Sent by a second launch: open the window.
const WM_SHOW_APP: u32 = WM_APP + 7;
const WM_UPDATE_FAILED: u32 = WM_APP + 8;

const ID_SHOW: usize = 1;
const ID_REFRESH: usize = 2;
const ID_EXIT: usize = 9;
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
    unread: Vec<Unread>,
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
    flyout: ui::Flyout,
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
    /// Devices already notified for being low (cleared once above the threshold or charging).
    alerted: std::collections::HashSet<String>,
    // ---- app window
    ui: ui::AppWindow,
    unread: Vec<Unread>,
    upd: ui::UpdState,
    report: ui::ReportState,
    refreshing: bool,
    autostart: bool,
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

    /// One tray icon: the device lowest on battery; the tooltip and the flyout list all of them.
    fn refresh_icons(&mut self, force_add: bool) {
        let theme = self.taskbar_theme();
        let size = icon_size();
        let wanted: Vec<(String, Option<usize>)> = vec![("__summary".into(), None)];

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

    /// Notify once when a device drops to its alert threshold.
    fn check_alerts(&mut self) {
        let mut low = Vec::new();
        for t in &self.devices {
            let d = &t.device;
            let rule = self.settings.alert(&d.key);
            match d.level {
                Some(l) if rule.on && !d.charging && !t.asleep() && l <= rule.below => {
                    if self.alerted.insert(d.key.clone()) {
                        low.push(format!("{} is at {l}%", d.name));
                    }
                }
                Some(_) if !t.asleep() => {
                    self.alerted.remove(&d.key);
                }
                _ => {}
            }
        }
        if !low.is_empty() {
            self.balloon("Low battery", &low.join("\n"));
        }
    }

    fn set_alert(&mut self, key: &str, on: bool, below: i32) {
        let alert = settings::Alert { on, below: below.clamp(1, 99) as u8 };
        self.settings.alerts.insert(key.to_string(), alert);
        self.settings.save();
        // A new threshold may apply right away.
        self.alerted.remove(key);
        self.check_alerts();
        self.redraw();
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
        if matches!(self.upd, ui::UpdState::Downloading(_)) {
            return;
        }
        if let Some(r) = self.pending_update.clone() {
            if !self.window_visible() {
                self.balloon("HaloLite", &format!("Downloading version {}...", r.version));
            }
            self.upd = ui::UpdState::Downloading(r.version.clone());
            self.redraw();
            let _ = self.updates.send(UpdateReq::Install(r));
        }
    }

    fn window_visible(&self) -> bool {
        let w = self.ui.window();
        w.is_visible() && !w.is_minimized()
    }

    /// Push the whole state into the window (cheap: a few small models).
    fn redraw(&self) {
        let rows: Vec<(&Device, bool)> = self.devices.iter().map(|t| (&t.device, t.asleep())).collect();
        let items = ui::device_items(&rows);
        self.ui.set_devices(items.clone());
        self.flyout.set_devices(items);
        self.flyout.set_refreshing(self.refreshing);
        self.ui.set_unread(ui::unread_items(&self.unread));
        self.ui.set_refreshing(self.refreshing);
        self.ui.set_autostart(self.autostart);
        let alerts: Vec<(&Device, settings::Alert)> = self
            .devices
            .iter()
            .filter(|t| t.device.level.is_some())
            .map(|t| (&t.device, self.settings.alert(&t.device.key)))
            .collect();
        self.ui.set_alerts(ui::alert_items(&alerts));
        ui::set_update(&self.ui, &self.upd);
        ui::set_report(&self.ui, self.report);
    }

    fn refresh_now(&mut self) {
        if !self.refreshing {
            self.refreshing = true;
            let _ = self.tx.send(Req::Poll);
            self.redraw();
        }
    }

    fn set_autostart(&mut self, on: bool) {
        settings::set_autostart(on);
        self.autostart = settings::autostart_enabled();
        self.redraw();
    }


    fn check_update(&mut self) {
        if !matches!(self.upd, ui::UpdState::Checking | ui::UpdState::Downloading(_)) {
            self.upd = ui::UpdState::Checking;
            let _ = self.updates.send(UpdateReq::Check { manual: true });
            self.redraw();
        }
    }

    fn copy_report(&mut self) {
        if self.report != ui::ReportState::Collecting {
            self.report = ui::ReportState::Collecting;
            let _ = self.tx.send(Req::Scan);
            self.redraw();
        }
    }

    /// Build the context menu. It is shown by `open_menu`, outside the state borrow.
    fn build_menu(&mut self) -> Option<HMENU> {
        unsafe {
            let Ok(menu) = CreatePopupMenu() else { return None };
            let _ = AppendMenuW(menu, MF_STRING, ID_SHOW, w!("Open HaloLite"));
            let _ = SetMenuDefaultItem(menu, ID_SHOW as u32, 0);
            let _ = AppendMenuW(menu, MF_STRING, ID_REFRESH, w!("Refresh now"));
            if let Some(r) = &self.pending_update {
                let label = wide(&format!("Install update {}", r.version));
                let _ = AppendMenuW(menu, MF_STRING, ID_INSTALL_UPDATE, PCWSTR(label.as_ptr()));
            }
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, ID_EXIT, w!("Exit"));
            Some(menu)
        }
    }

}

/// Where the flyout goes: next to the taskbar, by the tray, inside the work area.
fn flyout_position(anchor: POINT, w: i32, h: i32) -> (i32, i32) {
    unsafe {
        let monitor = MonitorFromPoint(anchor, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let _ = GetMonitorInfoW(monitor, &mut mi);
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let scale = dx as f32 / 96.0;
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
        (x, y)
    }
}

/// Open or close the flyout. Window calls run with the state released: showing and
/// activating a window makes Windows call back into window procedures at once.
fn toggle_flyout(anchor: POINT) {
    let Some(fly) = with_app(|app| app.flyout.clone_strong()) else {
        return;
    };
    if fly.window().is_visible() {
        let _ = fly.hide();
        return;
    }
    // A click on the icon first takes focus from (and hides) the flyout; don't reopen it at once.
    if FLYOUT_HIDDEN_AT.get().map_or(false, |t| t.elapsed() < Duration::from_millis(300)) {
        return;
    }
    // Show it off-screen first so it has its real size, then put it by the tray.
    fly.window().set_position(slint::PhysicalPosition::new(-32000, -32000));
    let _ = fly.show();
    let size = fly.window().size();
    let (w, h) = if size.width > 0 { (size.width as i32, size.height as i32) } else { (340, 240) };
    let (x, y) = flyout_position(anchor, w, h);
    fly.window().set_position(slint::PhysicalPosition::new(x, y));
    bring_to_front(fly.window());
}

fn hide_flyout() {
    if let Some(fly) = with_app(|app| app.flyout.clone_strong()) {
        let _ = fly.hide();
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

// ---------------------------------------------------------------- app window

/// Bring the app window up (restored, in front). Runs with the state released:
/// showing and activating a window makes Windows call back into window procedures.
fn show_app_window() {
    hide_flyout();
    let Some((ui, first)) = with_app(|app| (app.ui.clone_strong(), !app.ui.window().is_visible())) else {
        return;
    };
    let _ = ui.show();
    ui.window().set_minimized(false);
    bring_to_front(ui.window());
    if first {
        with_app(|app| app.refresh_now());
    }
}

fn bring_to_front(window: &slint::Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = window.window_handle();
    if let Ok(h) = handle.window_handle() {
        if let RawWindowHandle::Win32(w) = h.as_raw() {
            unsafe {
                let _ = SetForegroundWindow(HWND(w.hwnd.get() as *mut _));
            }
        }
    }
}

fn copy_to_clipboard(hwnd: HWND, text: &str) -> bool {
    use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    const CF_UNICODETEXT: u32 = 13;
    let data: Vec<u16> = text.replace('\n', "\r\n").encode_utf16().chain(Some(0)).collect();
    unsafe {
        let Ok(mem) = GlobalAlloc(GMEM_MOVEABLE, data.len() * 2) else { return false };
        let ptr = GlobalLock(mem) as *mut u16;
        if ptr.is_null() {
            let _ = GlobalFree(mem);
            return false;
        }
        std::ptr::copy_nonoverlapping(data.as_ptr(), ptr, data.len());
        let _ = GlobalUnlock(mem);
        let mut opened = false;
        for _ in 0..10 {
            if OpenClipboard(hwnd).is_ok() {
                opened = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        if !opened {
            let _ = GlobalFree(mem);
            return false;
        }
        let _ = EmptyClipboard();
        let ok = SetClipboardData(CF_UNICODETEXT, HANDLE(mem.0)).is_ok();
        if !ok {
            let _ = GlobalFree(mem);
        }
        let _ = CloseClipboard();
        ok
    }
}

fn wire_flyout(fly: &ui::Flyout) {
    use slint::winit_030::{winit, EventResult, WinitWindowAccessor};
    fly.on_open_app(show_app_window);
    fly.on_dismiss(hide_flyout);
    // Close when it loses focus, like the system flyouts.
    fly.window().on_winit_window_event(|_, event| {
        if let winit::event::WindowEvent::Focused(false) = event {
            FLYOUT_HIDDEN_AT.set(Some(Instant::now()));
            slint::Timer::single_shot(Duration::ZERO, hide_flyout);
        }
        EventResult::Propagate
    });
}

/// Connect the window's buttons and switches to the app state.
fn wire_ui(ui: &ui::AppWindow) {
    ui.set_version(env!("CARGO_PKG_VERSION").into());
    ui.on_refresh(|| {
        with_app(|app| app.refresh_now());
    });
    ui.on_autostart_toggled(|on| {
        with_app(|app| app.set_autostart(on));
    });
    ui.on_alert_changed(|key, on, below| {
        with_app(|app| app.set_alert(&key, on, below));
    });
    ui.on_check_update(|| {
        with_app(|app| app.check_update());
    });
    ui.on_install_update(|| {
        with_app(|app| app.install_update());
    });
    ui.on_copy_report(|| {
        with_app(|app| app.copy_report());
    });
    ui.on_quit(|| {
        if let Some(main) = with_app(|app| app.hwnd) {
            unsafe {
                let _ = DestroyWindow(main);
            }
        }
    });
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
                let PollResult { devices, unread } = *result;
                with_app(|app| {
                    app.merge(devices);
                    app.unread = unread;
                    app.refreshing = false;
                    app.check_alerts();
                    app.refresh_icons(false);
                    app.redraw();
                });
                LRESULT(0)
            }
            WM_SCAN_DONE if app_busy() => {
                let _ = PostMessageW(hwnd, msg, wparam, lparam);
                LRESULT(0)
            }
            WM_SCAN_DONE => {
                let report = *Box::from_raw(lparam.0 as *mut String);
                // A copy on disk as well, in case the clipboard gets overwritten.
                let _ = std::fs::write(std::env::temp_dir().join("HaloLite-report.txt"), &report);
                let ok = copy_to_clipboard(hwnd, &report);
                with_app(|app| {
                    app.report = if ok { ui::ReportState::Copied } else { ui::ReportState::Failed };
                    app.redraw();
                });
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
                    if matches!(app.upd, ui::UpdState::Downloading(_)) {
                        return;
                    }
                    app.upd = ui::UpdState::Available(release.version.clone());
                    app.redraw();
                    let first = !app.update_balloon_shown || app.pending_update.as_ref().map(|r| &r.version) != Some(&release.version);
                    if first && !app.window_visible() {
                        app.balloon(
                            &format!("HaloLite {} is available", release.version),
                            "Click here to install it.",
                        );
                        app.update_balloon_shown = true;
                    }
                    app.pending_update = Some(release);
                });
                LRESULT(0)
            }
            WM_UPDATE_NONE => {
                with_app(|app| {
                    if !matches!(app.upd, ui::UpdState::Downloading(_) | ui::UpdState::Available(_)) {
                        app.upd = ui::UpdState::UpToDate;
                        app.redraw();
                    }
                });
                LRESULT(0)
            }
            WM_UPDATE_FAILED => {
                let err = *Box::from_raw(lparam.0 as *mut String);
                with_app(|app| {
                    app.upd = ui::UpdState::Failed(err);
                    app.redraw();
                });
                LRESULT(0)
            }
            WM_SHOW_APP => {
                show_app_window();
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
                        let visible = with_app(|app| app.window_visible()).unwrap_or(false);
                        let mut cmd = std::process::Command::new(&exe);
                        cmd.arg("--updated");
                        if !visible {
                            cmd.arg("--background");
                        }
                        if cmd.spawn().is_ok() {
                            let _ = DestroyWindow(hwnd);
                        }
                    }
                    Err(e) => {
                        with_app(|app| {
                            app.upd = ui::UpdState::Failed(e);
                            app.redraw();
                        });
                        show_app_window();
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
                    WM_LBUTTONDBLCLK => {
                        show_app_window();
                    }
                    NIN_BALLOONUSERCLICK_CODE => {
                        show_app_window();
                        with_app(|app| app.install_update());
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_COMMAND => {
                let id = wparam.0 & 0xffff;
                match id {
                    ID_SHOW => show_app_window(),
                    ID_REFRESH => {
                        with_app(|app| app.refresh_now());
                    }
                    ID_INSTALL_UPDATE => {
                        show_app_window();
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
                let _ = slint::quit_event_loop();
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
            let (devices, unread, log) = providers::poll_all();
            if let Req::Scan = req {
                let text = scan::text(&devices, &unread, &log);
                post(WM_SCAN_DONE, Box::into_raw(Box::new(text)) as isize);
            }
            post(WM_POLL_DONE, Box::into_raw(Box::new(PollResult { devices, unread })) as isize);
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
                        Ok(Some(r)) => post(WM_UPDATE_FOUND, Box::into_raw(Box::new(r)) as isize),
                        Ok(None) => post(WM_UPDATE_NONE, 0),
                        Err(e) if manual => post(WM_UPDATE_FAILED, Box::into_raw(Box::new(e)) as isize),
                        Err(_) => {}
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
        let background = std::env::args().any(|a| a == "--background");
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
                // Already running: a launch from the Start menu opens the running app's window.
                if !background {
                    let running = FindWindowW(w!("HaloLiteMain"), PCWSTR::null()).unwrap_or_default();
                    if !running.is_invalid() {
                        let _ = AllowSetForegroundWindow(ASFW_ANY);
                        let _ = PostMessageW(running, WM_SHOW_APP, WPARAM(0), LPARAM(0));
                    }
                }
                return;
            }
            std::thread::sleep(Duration::from_millis(250));
        };
        if updated {
            update::cleanup_old();
        }
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        // The flyout is a tool window: no taskbar button, rounded corners, a shadow.
        let _ = slint::BackendSelector::new()
            .backend_name("winit".into())
            .with_winit_window_attributes_hook(|attrs| {
                use slint::winit_030::winit::platform::windows::{CornerPreference, WindowAttributesExtWindows};
                if attrs.title == "HaloLite flyout" {
                    attrs
                        .with_skip_taskbar(true)
                        .with_corner_preference(CornerPreference::Round)
                        .with_undecorated_shadow(true)
                } else {
                    attrs
                }
            })
            .select();

        let Some(fonts) = Fonts::load() else {
            MessageBoxW(HWND::default(), w!("Could not load Windows fonts."), w!("HaloLite"), MB_ICONERROR);
            return;
        };

        let instance = HINSTANCE(GetModuleHandleW(None).unwrap_or_default().0);
        let main_class = w!("HaloLiteMain");
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            lpszClassName: main_class,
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
        let flyout = match ui::Flyout::new() {
            Ok(f) => f,
            Err(e) => {
                let text = wide(&format!("Could not create the HaloLite flyout:\n{e}"));
                MessageBoxW(HWND::default(), PCWSTR(text.as_ptr()), w!("HaloLite"), MB_ICONERROR);
                return;
            }
        };
        wire_flyout(&flyout);
        let window = match ui::AppWindow::new() {
            Ok(w) => w,
            Err(e) => {
                let text = wide(&format!("Could not open the HaloLite window:\n{e}"));
                MessageBoxW(HWND::default(), PCWSTR(text.as_ptr()), w!("HaloLite"), MB_ICONERROR);
                return;
            }
        };
        wire_ui(&window);

        // Older versions wrote the autostart entry without --background.
        if settings::autostart_enabled() {
            settings::set_autostart(true);
        }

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
            alerted: Default::default(),
            ui: window.clone_strong(),
            unread: Vec::new(),
            upd: ui::UpdState::Idle,
            report: ui::ReportState::Idle,
            refreshing: true,
            autostart: settings::autostart_enabled(),
        };
        APP.with(|a| *a.borrow_mut() = Some(app));
        with_app(|app| {
            app.refresh_icons(true);
            app.redraw();
        });
        if !background {
            let _ = window.show();
            bring_to_front(window.window());
        }

        // Slint's event loop also dispatches the messages of the tray and flyout windows.
        let _ = slint::run_event_loop_until_quit();
    }
}
