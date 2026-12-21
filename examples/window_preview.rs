//! Renders the app window (Slint) to PNG with the software renderer, for a design check.
#[path = "../src/model.rs"]
#[allow(dead_code)]
mod model;
#[path = "../src/ui.rs"]
#[allow(dead_code)]
mod ui;

use std::rc::Rc;

use model::{Device, Kind, Unread};
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType, Rgb565Pixel, PremultipliedRgbaColor};
use slint::platform::{Platform, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, PhysicalSize};

struct P(Rc<MinimalSoftwareWindow>);
impl Platform for P {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
}

#[derive(Clone, Copy, Default)]
#[repr(C)]
struct Px(u8, u8, u8, u8);
impl slint::platform::software_renderer::TargetPixel for Px {
    fn blend(&mut self, c: PremultipliedRgbaColor) {
        let a = 255 - c.alpha as u16;
        self.0 = (c.red as u16 + self.0 as u16 * a / 255) as u8;
        self.1 = (c.green as u16 + self.1 as u16 * a / 255) as u8;
        self.2 = (c.blue as u16 + self.2 as u16 * a / 255) as u8;
        self.3 = 255;
    }
    fn from_rgb(r: u8, g: u8, b: u8) -> Self {
        Px(r, g, b, 255)
    }
}

fn main() {
    let _ = Rgb565Pixel::default();
    let win = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(P(win.clone()))).unwrap();
    let devices = vec![
        Device::new("a", "Mouse (2.4G Receiver)", Kind::Mouse, Some(78), "CompX"),
        Device::new("b", "Keyboard (Wireless Dongle)", Kind::Keyboard, Some(24), "YiChip"),
        Device::new("c", "Controller", Kind::Gamepad, Some(55), "XInput").approximate(true),
        Device::new("d", "Galaxy S24", Kind::Phone, Some(91), "Phone Link").charging(true),
        Device::new("e", "Soundcore Life Q30", Kind::Headset, Some(12), "Bluetooth"),
    ];
    let unread = vec![
        Unread { name: "2.4G Wireless Receiver".into(), kind: Kind::Mouse, vid: 0x25a7, pid: 0xfa61, bluetooth: false, wired: false },
        Unread { name: "USB Gamepad".into(), kind: Kind::Gamepad, vid: 0x2563, pid: 0x0575, bluetooth: false, wired: true },
    ];
    let scale = 1.5f32;
    for dark in [true, false] {
        let w = ui::AppWindow::new().unwrap();
        w.global::<ui::Palette>().set_color_scheme(if dark { slint::language::ColorScheme::Dark } else { slint::language::ColorScheme::Light });
        let rows: Vec<(&Device, bool)> = devices.iter().enumerate().map(|(i, d)| (d, i == 1)).collect();
        w.set_devices(ui::device_items(&rows));
        if dark {
            w.set_unread(ui::unread_items(&unread));
            ui::set_update(&w, &ui::UpdState::Available("0.2.1".into()));
            ui::set_report(&w, ui::ReportState::Copied);
        } else {
            ui::set_update(&w, &ui::UpdState::UpToDate);
        }
        w.set_version("0.2.0".into());
        w.set_autostart(true);
        let alerts: Vec<(&Device, model::Alert)> = devices.iter().take(3).map(|d| (d, model::DEFAULT_ALERT)).collect();
        w.set_alerts(ui::alert_items(&alerts));
        win.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: scale });
        let (pw, ph) = ((480.0 * scale) as u32, ((if dark { 1240.0 } else { 930.0 }) * scale) as u32);
        win.set_size(PhysicalSize::new(pw, ph));
        w.show().unwrap();
        let mut buf = vec![Px::default(); (pw * ph) as usize];
        slint::platform::update_timers_and_animations();
        win.request_redraw();
        win.draw_if_needed(|r| {
            r.render(&mut buf, pw as usize);
        });
        let bytes: Vec<u8> = buf.iter().flat_map(|p| [p.0, p.1, p.2, p.3]).collect();
        let pm = tiny_skia::Pixmap::from_vec(bytes, tiny_skia::IntSize::from_wh(pw, ph).unwrap()).unwrap();
        pm.save_png(format!("window-{}.png", if dark { "dark" } else { "light" })).unwrap();
        w.hide().unwrap();

        // Flyout.
        let f = ui::Flyout::new().unwrap();
        f.set_devices(ui::device_items(&rows));
        let (fw, fh) = ((340.0 * scale) as u32, (f.window().size().height.max(1) as f32) as u32);
        let fh = if fh > 10 { fh } else { (380.0 * scale) as u32 };
        win.set_size(PhysicalSize::new(fw, fh));
        f.show().unwrap();
        let mut buf = vec![Px::default(); (fw * fh) as usize];
        win.request_redraw();
        win.draw_if_needed(|r| {
            r.render(&mut buf, fw as usize);
        });
        let bytes: Vec<u8> = buf.iter().flat_map(|p| [p.0, p.1, p.2, p.3]).collect();
        let pm = tiny_skia::Pixmap::from_vec(bytes, tiny_skia::IntSize::from_wh(fw, fh).unwrap()).unwrap();
        pm.save_png(format!("flyout-{}.png", if dark { "dark" } else { "light" })).unwrap();
        f.hide().unwrap();
    }
}
