//! The phone's battery as Windows Phone Link shows it on its Start-menu card.
//! Port of HaloBattery providers/phone_link.py: read-only look at the companion card cache
//! %LOCALAPPDATA%\Packages\Microsoft.YourPhone_8wekyb3d8bbwe\LocalState\StartMenu\StartMenuCompanion.json
//! No phone request, network or private database is used.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use serde_json::Value;

use super::Ctx;
use crate::model::{Device, Kind};
use crate::protocol::phonelink::*;

const MAX_AGE: Duration = Duration::from_secs(3 * 3600);

fn card_path() -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")?;
    Some(PathBuf::from(local).join(r"Packages\Microsoft.YourPhone_8wekyb3d8bbwe\LocalState\StartMenu\StartMenuCompanion.json"))
}

pub fn poll(ctx: &mut Ctx, _owned: &mut HashSet<(u16, u16)>) -> Vec<Device> {
    let Some(path) = card_path() else { return vec![] };
    let Ok(meta) = std::fs::metadata(&path) else {
        ctx.note("[Phone Link] no companion card (Phone Link not set up)");
        return vec![];
    };
    if meta.len() > 1_048_576 {
        return vec![];
    }
    let age = meta
        .modified()
        .ok()
        .and_then(|m| SystemTime::now().duration_since(m).ok())
        .unwrap_or_default();
    if age > MAX_AGE {
        ctx.note(format!("[Phone Link] card is {} min old; phone not connected", age.as_secs() / 60));
        return vec![];
    }
    let Ok(text) = std::fs::read_to_string(&path) else { return vec![] };
    let Ok(card) = serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')) else {
        return vec![];
    };
    match parse(&card) {
        Some((name, level, charging)) => {
            ctx.note(format!("[Phone Link] '{name}' {level}%"));
            vec![Device::new("phonelink", name, Kind::Phone, Some(level), "Phone Link").charging(charging)]
        }
        None => {
            ctx.note("[Phone Link] card has no battery label");
            vec![]
        }
    }
}
