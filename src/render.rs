//! CPU drawing of the tray icons, with Windows' own fonts.

use fontdue::{Font, FontSettings};
use tiny_skia::{Color, LineCap, Paint, PathBuilder, Pixmap, Stroke, Transform};

use crate::model::Device;

pub struct Fonts {
    pub bold: Font,
}

fn load(names: &[&str]) -> Option<Font> {
    let dir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into());
    names.iter().find_map(|n| {
        let bytes = std::fs::read(std::path::Path::new(&dir).join("Fonts").join(n)).ok()?;
        Font::from_bytes(bytes, FontSettings::default()).ok()
    })
}

impl Fonts {
    pub fn load() -> Option<Fonts> {
        Some(Fonts {
            bold: load(&["segoeuib.ttf", "seguisb.ttf", "arialbd.ttf", "segoeui.ttf"])?,
        })
    }
}

#[derive(Clone, Copy)]
pub struct Theme {
    pub fg: [u8; 3],
    pub track: [u8; 4],
}

impl Theme {
    pub fn new(light: bool) -> Theme {
        if light {
            Theme {
                fg: [0x1b, 0x1b, 0x1b],
                track: [0, 0, 0, 0x22],
            }
        } else {
            Theme {
                fg: [0xff, 0xff, 0xff],
                track: [0xff, 0xff, 0xff, 0x2e],
            }
        }
    }
}

pub const GREEN: [u8; 3] = [0x3c, 0xc8, 0x5a];
pub const AMBER: [u8; 3] = [0xf5, 0xa6, 0x23];
pub const RED: [u8; 3] = [0xe8, 0x45, 0x45];

/// Accent for a level: green while charging, amber at 30 % or less, red at 20 % or less.
pub fn level_color(d: Option<&Device>, theme: &Theme) -> [u8; 3] {
    match d {
        Some(d) if d.charging => GREEN,
        Some(Device { level: Some(l), .. }) if *l <= 20 => RED,
        Some(Device { level: Some(l), .. }) if *l <= 30 => AMBER,
        _ => theme.fg,
    }
}

pub fn paint(c: [u8; 3], a: u8) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(Color::from_rgba8(c[0], c[1], c[2], a));
    p.anti_alias = true;
    p
}

/// Blend a glyph run into the pixmap. `x`,`baseline` in pixels; returns the advance.
pub fn text(pm: &mut Pixmap, font: &Font, size: f32, x: f32, baseline: f32, color: [u8; 3], alpha: u8, s: &str) -> f32 {
    let mut pen = x;
    let w = pm.width() as i32;
    let h = pm.height() as i32;
    let data = pm.data_mut();
    for ch in s.chars() {
        let (m, bitmap) = font.rasterize(ch, size);
        let gx = (pen + m.xmin as f32).round() as i32;
        let gy = (baseline - m.height as f32 - m.ymin as f32).round() as i32;
        for row in 0..m.height as i32 {
            for col in 0..m.width as i32 {
                let (px, py) = (gx + col, gy + row);
                if px < 0 || py < 0 || px >= w || py >= h {
                    continue;
                }
                let cov = bitmap[(row * m.width as i32 + col) as usize] as u32 * alpha as u32 / 255;
                if cov == 0 {
                    continue;
                }
                let i = ((py * w + px) * 4) as usize;
                let inv = 255 - cov;
                for k in 0..3 {
                    data[i + k] = ((color[k] as u32 * cov + data[i + k] as u32 * inv) / 255) as u8;
                }
                data[i + 3] = (cov + data[i + 3] as u32 * inv / 255) as u8;
            }
        }
        pen += m.advance_width;
    }
    pen - x
}

pub fn text_width(font: &Font, size: f32, s: &str) -> f32 {
    s.chars().map(|c| font.metrics(c, size).advance_width).sum()
}

/// Tight vertical extent of digits, to centre numbers optically.
pub fn digit_height(font: &Font, size: f32) -> f32 {
    font.metrics('0', size).height as f32
}

/// Tray icon: a thin ring that fills with the level, the number inside.
/// `asleep` greys it out (last known value of a device that stopped answering).
pub fn tray_icon(size: u32, d: Option<&Device>, asleep: bool, theme: &Theme, fonts: &Fonts) -> Pixmap {
    let mut pm = Pixmap::new(size, size).unwrap();
    let s = size as f32;
    let stroke_w = (s * 0.11).max(1.6);
    let r = s / 2.0 - stroke_w / 2.0 - 0.25;
    let c = s / 2.0;
    let accent = level_color(d, theme);
    let alpha = if asleep { 0x80 } else { 0xff };

    let track = {
        let mut pb = PathBuilder::new();
        pb.push_circle(c, c, r);
        pb.finish().unwrap()
    };
    let mut tp = Paint::default();
    tp.set_color(Color::from_rgba8(theme.track[0], theme.track[1], theme.track[2], theme.track[3]));
    tp.anti_alias = true;
    let stroke = Stroke {
        width: stroke_w,
        line_cap: LineCap::Round,
        ..Default::default()
    };
    pm.stroke_path(&track, &tp, &stroke, Transform::identity(), None);

    if let Some(level) = d.and_then(|d| d.level) {
        if level > 0 {
            let sweep = 360.0 * level.min(100) as f32 / 100.0;
            if let Some(arc) = arc(c, c, r, -90.0, sweep) {
                pm.stroke_path(&arc, &paint(accent, alpha), &stroke, Transform::identity(), None);
            }
        }
    }

    let label = match d {
        Some(Device { level: Some(l), .. }) => l.to_string(),
        Some(_) => "\u{2022}".to_string(),
        None => "\u{2013}".to_string(),
    };
    let inner = 2.0 * (r - stroke_w / 2.0);
    let mut fs = s * if label.len() >= 3 { 0.44 } else { 0.62 };
    while fs > 6.0 && text_width(&fonts.bold, fs, &label) > inner * 0.92 {
        fs -= 0.5;
    }
    let w = text_width(&fonts.bold, fs, &label);
    let dh = digit_height(&fonts.bold, fs);
    let color = if d.map_or(false, |d| d.charging) { GREEN } else { theme.fg };
    text(&mut pm, &fonts.bold, fs, c - w / 2.0, c + dh / 2.0, color, alpha, &label);
    pm
}

fn arc(cx: f32, cy: f32, r: f32, start_deg: f32, sweep_deg: f32) -> Option<tiny_skia::Path> {
    let mut pb = PathBuilder::new();
    let steps = ((sweep_deg / 4.0).ceil() as usize).max(2);
    for i in 0..=steps {
        let a = (start_deg + sweep_deg * i as f32 / steps as f32).to_radians();
        let (x, y) = (cx + r * a.cos(), cy + r * a.sin());
        if i == 0 {
            pb.move_to(x, y);
        } else {
            pb.line_to(x, y);
        }
    }
    pb.finish()
}
