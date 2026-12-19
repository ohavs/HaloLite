//! CPU drawing of tray icons and the flyout, with Windows' own fonts.

use fontdue::{Font, FontSettings};
use tiny_skia::{Color, FillRule, LineCap, Paint, PathBuilder, Pixmap, Rect, Stroke, Transform};

use crate::model::{Device, Kind};

pub struct Fonts {
    pub text: Font,
    pub bold: Font,
    pub icons: Option<Font>,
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
            text: load(&["segoeui.ttf", "arial.ttf", "tahoma.ttf"])?,
            bold: load(&["segoeuib.ttf", "seguisb.ttf", "arialbd.ttf", "segoeui.ttf"])?,
            icons: load(&["SegoeIcons.ttf", "segmdl2.ttf"]),
        })
    }
}

#[derive(Clone, Copy)]
pub struct Theme {
    pub fg: [u8; 3],
    pub bg: [u8; 3],
    pub sub: [u8; 3],
    pub track: [u8; 4],
    pub light: bool,
}

impl Theme {
    pub fn new(light: bool) -> Theme {
        if light {
            Theme {
                fg: [0x1b, 0x1b, 0x1b],
                bg: [0xf3, 0xf3, 0xf3],
                sub: [0x5f, 0x5f, 0x5f],
                track: [0, 0, 0, 0x22],
                light,
            }
        } else {
            Theme {
                fg: [0xff, 0xff, 0xff],
                bg: [0x2b, 0x2b, 0x2b],
                sub: [0xb5, 0xb5, 0xb5],
                track: [0xff, 0xff, 0xff, 0x2e],
                light,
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

fn paint(c: [u8; 3], a: u8) -> Paint<'static> {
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
fn digit_height(font: &Font, size: f32) -> f32 {
    font.metrics('0', size).height as f32
}

pub fn kind_glyph(kind: Kind) -> char {
    match kind {
        Kind::Mouse => '\u{E962}',
        Kind::Keyboard => '\u{E765}',
        Kind::Gamepad => '\u{E7FC}',
        Kind::Headset => '\u{E7F6}',
        Kind::Phone => '\u{E8EA}',
        Kind::Other => '\u{E772}',
    }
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

fn rounded(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let mut pb = PathBuilder::new();
    let r = r.min(w / 2.0).min(h / 2.0);
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.quad_to(x + w, y, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.quad_to(x, y + h, x, y + h - r);
    pb.line_to(x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
    pb.finish()
}

pub struct FlyoutRow<'a> {
    pub device: &'a Device,
    pub asleep: bool,
}

pub const FLYOUT_W: f32 = 300.0;
const ROW_H: f32 = 56.0;
const PAD: f32 = 12.0;
const HEADER_H: f32 = 40.0;

pub fn flyout_height(rows: usize) -> f32 {
    HEADER_H + rows.max(1) as f32 * ROW_H + PAD
}

/// The flyout: a rounded card listing every device with its level and a slim bar.
pub fn flyout(scale: f32, rows: &[FlyoutRow], theme: &Theme, fonts: &Fonts) -> Pixmap {
    let w = (FLYOUT_W * scale).round() as u32;
    let h = (flyout_height(rows.len()) * scale).round() as u32;
    let mut pm = Pixmap::new(w, h).unwrap();
    let k = |v: f32| v * scale;

    // Card with a hairline border.
    let card = rounded(0.5, 0.5, w as f32 - 1.0, h as f32 - 1.0, k(8.0)).unwrap();
    pm.fill_path(&card, &paint(theme.bg, 0xf8), FillRule::Winding, Transform::identity(), None);
    let border = if theme.light { [0, 0, 0] } else { [0xff, 0xff, 0xff] };
    pm.stroke_path(
        &card,
        &paint(border, 0x1c),
        &Stroke {
            width: 1.0,
            ..Default::default()
        },
        Transform::identity(),
        None,
    );

    text(&mut pm, &fonts.bold, k(14.0), k(PAD + 4.0), k(26.0), theme.fg, 0xff, "Battery");
    if !rows.is_empty() {
        let count = format!("{} device{}", rows.len(), if rows.len() == 1 { "" } else { "s" });
        let cw = text_width(&fonts.text, k(12.0), &count);
        text(
            &mut pm,
            &fonts.text,
            k(12.0),
            w as f32 - k(PAD + 6.0) - cw,
            k(26.0),
            theme.sub,
            0xff,
            &count,
        );
    }

    if rows.is_empty() {
        text(
            &mut pm,
            &fonts.text,
            k(13.0),
            k(PAD + 4.0),
            k(HEADER_H + 30.0),
            theme.sub,
            0xff,
            "No wireless devices found",
        );
        return pm;
    }

    for (i, row) in rows.iter().enumerate() {
        let d = row.device;
        let top = k(HEADER_H + i as f32 * ROW_H);
        let alpha = if row.asleep { 0x90 } else { 0xff };
        let accent = level_color(Some(d), theme);

        // Kind glyph in a soft circle.
        let cx = k(PAD + 18.0);
        let cy = top + k(ROW_H / 2.0);
        let mut pb = PathBuilder::new();
        pb.push_circle(cx, cy, k(17.0));
        pm.fill_path(
            &pb.finish().unwrap(),
            &paint(theme.fg, 0x14),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
        if let Some(icons) = &fonts.icons {
            let g = kind_glyph(d.kind).to_string();
            let gs = k(16.0);
            let gw = text_width(icons, gs, &g);
            text(&mut pm, icons, gs, cx - gw / 2.0, cy + gs / 2.0 - k(1.0), theme.fg, alpha, &g);
        } else {
            let g = d.kind.label()[..1].to_string();
            let gs = k(15.0);
            let gw = text_width(&fonts.bold, gs, &g);
            text(
                &mut pm,
                &fonts.bold,
                gs,
                cx - gw / 2.0,
                cy + digit_height(&fonts.bold, gs) / 2.0,
                theme.fg,
                alpha,
                &g,
            );
        }

        // Name + status line.
        let tx = k(PAD + 46.0);
        let pct = match d.level {
            Some(l) if d.approximate => format!("~{l}%"),
            Some(l) => format!("{l}%"),
            None => "\u{2014}".into(),
        };
        let pct_w = text_width(&fonts.bold, k(15.0), &pct);
        let right = w as f32 - k(PAD + 6.0);
        let mut name = d.name.clone();
        let max_name = right - pct_w - k(10.0) - tx;
        if text_width(&fonts.text, k(13.0), &name) > max_name {
            while name.chars().count() > 1 && text_width(&fonts.text, k(13.0), &format!("{name}\u{2026}")) > max_name {
                name.pop();
            }
            name = format!("{}\u{2026}", name.trim_end());
        }
        text(&mut pm, &fonts.text, k(13.0), tx, top + k(23.0), theme.fg, alpha, &name);
        let status = if row.asleep {
            "Asleep - last known".to_string()
        } else if d.charging {
            "Charging".to_string()
        } else if d.level.is_none() {
            "Connected - level not reported".to_string()
        } else if d.approximate {
            "Approximate level".to_string()
        } else {
            "Connected".to_string()
        };
        text(
            &mut pm,
            &fonts.text,
            k(11.0),
            tx,
            top + k(39.0),
            if d.charging && !row.asleep { GREEN } else { theme.sub },
            alpha,
            &status,
        );
        text(&mut pm, &fonts.bold, k(15.0), right - pct_w, top + k(24.0), accent, alpha, &pct);

        // Slim level bar on the right, under the percentage.
        let bw = k(56.0);
        let bx = right - bw;
        let by = top + k(34.0);
        let bar_h = k(4.0);
        if let Some(track) = rounded(bx, by, bw, bar_h, bar_h / 2.0) {
            let mut tp = Paint::default();
            tp.set_color(Color::from_rgba8(theme.track[0], theme.track[1], theme.track[2], theme.track[3]));
            tp.anti_alias = true;
            pm.fill_path(&track, &tp, FillRule::Winding, Transform::identity(), None);
        }
        if let Some(l) = d.level.filter(|&l| l > 0) {
            if let Some(fill) = rounded(bx, by, (bw * l as f32 / 100.0).max(bar_h), bar_h, bar_h / 2.0) {
                pm.fill_path(&fill, &paint(accent, alpha), FillRule::Winding, Transform::identity(), None);
            }
        }

        // Divider.
        if i + 1 < rows.len() {
            if let Some(r) = Rect::from_xywh(tx, top + k(ROW_H) - 0.5, right - tx, 1.0) {
                pm.fill_rect(r, &paint(theme.fg, 0x12), Transform::identity(), None);
            }
        }
    }
    pm
}
