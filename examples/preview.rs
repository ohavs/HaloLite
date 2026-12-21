//! Renders the tray icons and flyout to PNG for a design check (no Windows needed).
#[path = "../src/model.rs"]
mod model;
#[path = "../src/render.rs"]
mod render;

use model::{Device, Kind};
use render::{Fonts, Theme};

fn main() {
    let fonts = Fonts::load().expect("fonts (set WINDIR to a folder with Fonts/)");
    let devices = vec![
        Device::new("a", "Mouse (2.4G Receiver)", Kind::Mouse, Some(78), "CompX"),
        Device::new("b", "Keyboard (Wireless Dongle)", Kind::Keyboard, Some(24), "YiChip"),
        Device::new("c", "Controller", Kind::Gamepad, Some(55), "XInput").approximate(true),
        Device::new("d", "Galaxy S24", Kind::Phone, Some(91), "Phone Link").charging(true),
        Device::new("e", "Soundcore Life Q30", Kind::Headset, Some(12), "Bluetooth"),
    ];
    for (light, tag) in [(false, "dark"), (true, "light")] {
        let theme = Theme::new(light);
        // Strip of tray icons at 150 % (24 px) and 200 % (32 px) on a taskbar-coloured band.
        for size in [24u32, 32] {
            let gap = size / 2;
            let n = devices.len() as u32 + 1;
            let mut strip = tiny_skia::Pixmap::new(n * (size + gap) + gap, size + 2 * gap).unwrap();
            let bg = if light {
                tiny_skia::Color::from_rgba8(0xee, 0xee, 0xee, 255)
            } else {
                tiny_skia::Color::from_rgba8(0x1c, 0x1c, 0x1c, 255)
            };
            strip.fill(bg);
            for (i, d) in devices.iter().map(Some).chain(std::iter::once(None)).enumerate() {
                let icon = render::tray_icon(size, d, false, &theme, &fonts);
                strip.draw_pixmap(
                    (gap + i as u32 * (size + gap)) as i32,
                    gap as i32,
                    icon.as_ref(),
                    &tiny_skia::PixmapPaint::default(),
                    tiny_skia::Transform::identity(),
                    None,
                );
            }
            strip.save_png(format!("preview-tray-{tag}-{size}.png")).unwrap();
        }

    }
}
