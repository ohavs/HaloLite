//! Shared device model.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Mouse,
    Keyboard,
    Gamepad,
    Headset,
    Phone,
    Other,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Mouse => "Mouse",
            Kind::Keyboard => "Keyboard",
            Kind::Gamepad => "Controller",
            Kind::Headset => "Headset",
            Kind::Phone => "Phone",
            Kind::Other => "Device",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Device {
    /// Stable identity, used to keep one tray icon per device across polls.
    pub key: String,
    pub name: String,
    pub kind: Kind,
    /// 0..=100, or None when the device is connected but reports no level.
    pub level: Option<u8>,
    pub charging: bool,
    /// The level is a coarse grade (XInput reports only empty/low/medium/full).
    pub approximate: bool,
    /// Which reader produced the value (shown in the tooltip and scan report).
    pub source: &'static str,
}

impl Device {
    pub fn new(key: impl Into<String>, name: impl Into<String>, kind: Kind, level: Option<u8>, source: &'static str) -> Self {
        Device {
            key: key.into(),
            name: name.into(),
            kind,
            level,
            charging: false,
            approximate: false,
            source,
        }
    }

    pub fn charging(mut self, charging: bool) -> Self {
        self.charging = charging;
        self
    }

    pub fn approximate(mut self, approximate: bool) -> Self {
        self.approximate = approximate;
        self
    }

    /// Tooltip text, e.g. "Mouse - 2.4G Receiver: 78% (charging)".
    pub fn tooltip(&self) -> String {
        let level = match self.level {
            Some(l) if self.approximate => format!("~{l}%"),
            Some(l) => format!("{l}%"),
            None => "connected, no level".to_string(),
        };
        let charge = if self.charging { " - charging" } else { "" };
        format!("{}\n{level}{charge}", self.name)
    }
}

/// Generic HID product strings say nothing useful ("2.4G Receiver", "USB Device").
/// Prefix those with the device kind so the tray tooltip is readable.
pub fn friendly_name(product: &str, kind: Kind) -> String {
    let p = product.trim();
    if p.is_empty() {
        return kind.label().to_string();
    }
    let lower = p.to_ascii_lowercase();
    let generic = ["receiver", "dongle", "usb device", "2.4g", "wireless device", "composite", "hid"]
        .iter()
        .any(|g| lower.contains(g));
    if generic && !lower.contains(&kind.label().to_ascii_lowercase()) {
        format!("{} ({p})", kind.label())
    } else {
        p.to_string()
    }
}

/// An input device (mouse, keyboard, controller) that no reader got a battery level from.
/// Wired devices land here too: they have no battery to report.
#[derive(Clone, Debug)]
pub struct Unread {
    pub name: String,
    pub kind: Kind,
    pub vid: u16,
    pub pid: u16,
    pub bluetooth: bool,
    /// Known to be a wired device: nothing to read.
    pub wired: bool,
}

/// Low-battery alert of one device.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Alert {
    pub on: bool,
    /// Notify when the level drops to this percentage or below.
    pub below: u8,
}

pub const DEFAULT_ALERT: Alert = Alert { on: true, below: 20 };
