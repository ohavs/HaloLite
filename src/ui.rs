//! Glue between the app state and the Slint window (ui/app.slint, Windows 11 fluent style).

slint::include_modules!();

use slint::{ModelRc, SharedString, VecModel};

use crate::model::{Device, Kind, Unread};

#[derive(Clone, PartialEq, Debug)]
pub enum UpdState {
    Idle,
    Checking,
    UpToDate,
    Available(String),
    Downloading(String),
    Failed(String),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ReportState {
    Idle,
    Collecting,
    Copied,
    Failed,
}

fn kind_index(k: Kind) -> i32 {
    match k {
        Kind::Mouse => 0,
        Kind::Keyboard => 1,
        Kind::Gamepad => 2,
        Kind::Headset => 3,
        Kind::Phone => 4,
        Kind::Other => 5,
    }
}

fn status_of(d: &Device, asleep: bool) -> String {
    let state = if asleep {
        "Asleep \u{00b7} last known level"
    } else if d.charging {
        "Charging"
    } else if d.level.is_none() {
        "Connected \u{00b7} no level reported"
    } else if d.approximate {
        "Approximate level"
    } else {
        "Connected"
    };
    format!("{state} \u{00b7} {}", d.source)
}

pub fn device_items(list: &[(&Device, bool)]) -> ModelRc<DeviceItem> {
    let items: Vec<DeviceItem> = list
        .iter()
        .map(|&(d, asleep)| DeviceItem {
            name: SharedString::from(d.name.as_str()),
            status: status_of(d, asleep).into(),
            kind: kind_index(d.kind),
            level: d.level.map_or(-1, |l| l.min(100) as i32),
            level_text: match d.level {
                Some(l) if d.approximate => format!("~{l}%"),
                Some(l) => format!("{l}%"),
                None => "\u{2014}".into(),
            }
            .into(),
            charging: d.charging,
            asleep,
        })
        .collect();
    ModelRc::new(VecModel::from(items))
}

pub fn alert_items(list: &[(&Device, crate::model::Alert)]) -> ModelRc<AlertItem> {
    let items: Vec<AlertItem> = list
        .iter()
        .map(|(d, a)| AlertItem {
            key: SharedString::from(d.key.as_str()),
            name: SharedString::from(d.name.as_str()),
            kind: kind_index(d.kind),
            on: a.on,
            below: a.below as i32,
        })
        .collect();
    ModelRc::new(VecModel::from(items))
}

pub fn unread_items(list: &[Unread]) -> ModelRc<UnreadItem> {
    let items: Vec<UnreadItem> = list
        .iter()
        .map(|u| UnreadItem {
            name: SharedString::from(u.name.as_str()),
            id: format!(
                "{}{:04X}:{:04X}{}",
                if u.wired { "Wired \u{00b7} " } else { "" },
                u.vid,
                u.pid,
                if u.bluetooth { " \u{00b7} Bluetooth" } else { "" }
            )
            .into(),
            kind: kind_index(u.kind),
        })
        .collect();
    ModelRc::new(VecModel::from(items))
}

pub fn set_update(w: &AppWindow, s: &UpdState) {
    let (state, version, error) = match s {
        UpdState::Idle => (0, "", ""),
        UpdState::Checking => (1, "", ""),
        UpdState::UpToDate => (2, "", ""),
        UpdState::Available(v) => (3, v.as_str(), ""),
        UpdState::Downloading(v) => (4, v.as_str(), ""),
        UpdState::Failed(e) => (5, "", e.as_str()),
    };
    w.set_update_state(state);
    w.set_update_version(version.into());
    w.set_update_error(error.into());
}

pub fn set_report(w: &AppWindow, s: ReportState) {
    w.set_report_state(match s {
        ReportState::Idle => 0,
        ReportState::Collecting => 1,
        ReportState::Copied => 2,
        ReportState::Failed => 3,
    });
}
