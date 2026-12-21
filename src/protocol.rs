//! Pure protocol encoders/decoders, independent of Windows so they can be unit-tested anywhere.
#![allow(dead_code)]

pub mod compx {

    pub const LEN: usize = 17;

    pub fn checksum(frame: &[u8]) -> u8 {
        let sum: u32 = frame.iter().map(|&b| b as u32).sum();
        (0x55u32.wrapping_sub(sum) & 0xff) as u8
    }

    pub fn request() -> [u8; LEN] {
        let mut f = [0u8; LEN];
        f[0] = 0x08;
        f[1] = 0x04;
        f[16] = checksum(&f[..16]);
        f
    }

    pub fn parse(r: &[u8]) -> Option<(u8, bool)> {
        if r.len() < LEN || r[0] != 0x08 || r[1] != 0x04 || r[16] != checksum(&r[..16]) || r[6] > 100 {
            return None;
        }
        // The echoed request itself (all zero payload) is not an answer.
        if r[..LEN] == request() {
            return None;
        }
        Some((r[6], r[7] != 0))
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn request_checksum() {
            let r = request();
            assert_eq!(&r[..2], &[0x08, 0x04]);
            assert_eq!(r[16], (0x55u8).wrapping_sub(0x0c));
        }
        #[test]
        fn parses_power_reply() {
            let mut f = [0u8; 17];
            f[0] = 8;
            f[1] = 4;
            f[6] = 73;
            f[7] = 1;
            f[16] = checksum(&f[..16]);
            assert_eq!(parse(&f), Some((73, true)));
            f[16] ^= 1;
            assert_eq!(parse(&f), None, "bad checksum");
            assert_eq!(parse(&request()), None, "echo is not an answer");
            assert_eq!(parse(&[8, 4, 0]), None, "short");
        }
    }
}

pub mod yichip {

    pub fn parse(r: &[u8]) -> Option<(u8, bool)> {
        let frame = if r.len() >= 65 && r[0] == 0 {
            &r[1..65]
        } else if r.len() >= 64 {
            &r[..64]
        } else {
            return None;
        };
        if !(frame[6] == 1 || frame[6] == 3) || !(1..=100).contains(&frame[1]) {
            return None;
        }
        Some((frame[1], frame[3] == 0))
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn royuan_and_monsgeek_layouts() {
            let mut r = [0u8; 65];
            r[2] = 64;
            r[4] = 0;
            r[7] = 1; // report id at [0]
            assert_eq!(parse(&r), Some((64, true)));
            r[4] = 1;
            assert_eq!(parse(&r), Some((64, false)), "not linked");
            r[7] = 2;
            assert_eq!(parse(&r), None);
            assert_eq!(parse(&[0u8; 10]), None);
        }
    }
}

pub mod telink {

    pub const REPORT: u8 = 0x51;

    pub const STATUS: u8 = 0x06;

    pub const LEN: u16 = 21;

    pub struct Status {
        pub vid: u16,
        pub pid: u16,
        pub linked: bool,
        pub level: u8,
        pub power: u8,
    }

    pub fn parse(r: &[u8]) -> Option<Status> {
        if r.len() < 13 || r[0] != REPORT || r[1] != STATUS || r[2] != 0x01 {
            return None;
        }
        Some(Status {
            vid: r[4] as u16 | (r[5] as u16) << 8,
            pid: r[6] as u16 | (r[7] as u16) << 8,
            linked: r[10] & 0x08 != 0,
            level: r[11],
            power: r[12],
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn status_reply() {
            let r = [0x51, 0x06, 0x01, 0, 0x8a, 0x24, 0x10, 0xff, 0, 0, 0x08, 57, 1];
            let s = parse(&r).unwrap();
            assert_eq!((s.vid, s.pid, s.linked, s.level, s.power), (0x248a, 0xff10, true, 57, 1));
            assert!(parse(&r[..12]).is_none());
        }
    }
}

pub mod rapoo {
    //! Rapoo receivers (VID 24AE) push battery frames on their vendor collections; nothing
    //! is sent. Source: HaloBattery RapooProvider.cs (providers/rapoo.py, #109/#215).
    //!   Gen-2:  07 .. .. .. .. .. .. SS LL   (SS 1 battery / 2 charging, LL percent)
    //!   AHUB:   BD 01 .. .. .. .. .. SS LL
    //!   VT9 Pro family: BB B0 .. .. 03 SS LL 00..00

    /// (level, charging) from one input report, or None when it is not a battery frame.
    pub fn parse(r: &[u8]) -> Option<(u8, bool)> {
        if r.len() >= 7 && r.len() <= 64 && r[0] == 0xbb && r[1] == 0xb0 {
            if r[4] != 3 || !(r[5] == 1 || r[5] == 2) || r[6] > 100 || r[7..].iter().any(|&b| b != 0) {
                return None;
            }
            return Some((r[6], r[5] == 2));
        }
        if r.len() > 8 && (r[0] == 0x07 || (r[0] == 0xbd && r[1] == 0x01)) && (r[7] == 1 || r[7] == 2) && r[8] <= 100 {
            return Some((r[8], r[7] == 2));
        }
        None
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn frames() {
            assert_eq!(parse(&[0xbb, 0xb0, 0, 0, 3, 1, 64]), Some((64, false)));
            assert_eq!(parse(&[0xbb, 0xb0, 0, 0, 3, 2, 80, 0, 0]), Some((80, true)));
            assert_eq!(parse(&[0xbb, 0xb0, 0, 0, 3, 1, 64, 5]), None);
            assert_eq!(parse(&[7, 0, 0, 0, 0, 0, 0, 1, 55, 0]), Some((55, false)));
            assert_eq!(parse(&[0xbd, 1, 0, 0, 0, 0, 0, 2, 90]), Some((90, true)));
            assert_eq!(parse(&[7, 0, 0, 0, 0, 0, 0, 3, 55]), None);
            assert_eq!(parse(&[2, 1, 0, 0, 0, 0, 0]), None);
        }
    }
}

pub mod rapoo_query {
    //! Rapoo MT760 (24AE:1870) vendor channel FF00:000E. Battery request: output report
    //! BA A5 AA 00 00 00 00 00 .. (32 bytes); the answer is read with GetInputReport(0xBA):
    //! status 01 ready / 02 busy, then 1 discharging / 2 charging, then percent.
    //! Source: ToxesFoxes/rapoo-tray PROTOCOL.md (MIT), reverse-engineered from
    //! RapooOfficeDev.exe and verified on the mouse.

    pub const REPORT: u8 = 0xba;
    pub const LEN: usize = 32;

    pub fn request() -> Vec<u8> {
        let mut r = vec![0u8; LEN];
        r[0] = REPORT;
        r[1] = 0xa5;
        r[2] = 0xaa;
        r
    }

    pub enum Reply {
        Busy,
        /// The mouse is asleep or off.
        Offline,
        Level(u8, bool),
    }

    /// Windows may return the report with or without its id in front.
    pub fn parse(r: &[u8]) -> Option<Reply> {
        let b = if r.first() == Some(&REPORT) { &r[1..] } else { r };
        if b.len() < 3 {
            return None;
        }
        match (b[0], b[1]) {
            (0x02, _) => Some(Reply::Busy),
            (0x01, 0) => Some(Reply::Offline),
            (0x01, s @ (1 | 2)) => Some(Reply::Level(b[2].min(100), s == 2)),
            _ => None,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn replies() {
            assert!(matches!(parse(&[0xba, 1, 1, 88, 0]), Some(Reply::Level(88, false))));
            assert!(matches!(parse(&[1, 2, 40, 0]), Some(Reply::Level(40, true))));
            assert!(matches!(parse(&[0xba, 2, 0, 0]), Some(Reply::Busy)));
            assert!(matches!(parse(&[0xba, 1, 0, 0]), Some(Reply::Offline)));
            assert!(parse(&[0xba, 7, 1, 50]).is_none());
            assert_eq!(request()[..4], [0xba, 0xa5, 0xaa, 0]);
        }
    }
}

pub mod flydigi {
    //! Flydigi Vader 4 (Pro) family. Source: fuyue521/Wireless-Device-Battery-Monitor-CN PR #7
    //! (GPL-3.0) drivers/flydigi_vader4.cpp, which cites wutong233/flydigi-battery,
    //! oneday5799/PeriTray and Jackwmtr/flydigi-apex4-linux.
    //!
    //! 1. Flydigi Space Station service pipe \\.\pipe\fcs.sock (works in any pad mode):
    //!    "FDG_PROTOCOL\n" + u32le(len) + protobuf IpcCommand{cmdId = 4097}; the reply is
    //!    "FDG_PROTOCOL\n" + u32le(len) + protobuf IpcResult: field 5 -> repeated field 1
    //!    DeviceInfo {2: category (1 gamepad), 3: connection, 9: battery 0..6}.
    //! 2. DInput mode (04B4:2412), vendor collection FFA0: output report 05 EC + 10 zeros;
    //!    the reply in the 04 input stream echoes EC at byte 15 (14 without the id) and the
    //!    level 0..5 (6 = charging) sits four bytes before the echo.

    pub const PIPE_HEAD: &[u8] = b"FDG_PROTOCOL\n";
    const REQUEST: [u8; 5] = [0x08, 0x81, 0x20, 0x1a, 0x00];

    pub fn pipe_request() -> Vec<u8> {
        let mut f = PIPE_HEAD.to_vec();
        f.extend_from_slice(&(REQUEST.len() as u32).to_le_bytes());
        f.extend_from_slice(&REQUEST);
        f
    }

    fn varint(b: &[u8], i: &mut usize) -> Option<u64> {
        let mut out = 0u64;
        for shift in (0..64).step_by(7) {
            let c = *b.get(*i)?;
            *i += 1;
            out |= ((c & 0x7f) as u64) << shift;
            if c & 0x80 == 0 {
                return Some(out);
            }
        }
        None
    }

    /// (field number, varint value or (offset, len) of a length-delimited field).
    enum Field {
        Int(u32, u64),
        Bytes(u32, usize, usize),
        Other,
    }

    fn next(b: &[u8], i: &mut usize) -> Option<Field> {
        if *i >= b.len() {
            return None;
        }
        let key = varint(b, i)?;
        let (num, wire) = ((key >> 3) as u32, key & 7);
        Some(match wire {
            0 => Field::Int(num, varint(b, i)?),
            2 => {
                let len = varint(b, i)? as usize;
                if len > b.len() - *i {
                    return None;
                }
                let f = Field::Bytes(num, *i, len);
                *i += len;
                f
            }
            5 => {
                *i = i.checked_add(4).filter(|&n| n <= b.len())?;
                Field::Other
            }
            1 => {
                *i = i.checked_add(8).filter(|&n| n <= b.len())?;
                Field::Other
            }
            _ => return None,
        })
    }

    /// Payload of a complete pipe frame, or None while incomplete / not this protocol.
    pub fn pipe_payload(buf: &[u8]) -> Option<&[u8]> {
        let h = PIPE_HEAD.len();
        if buf.len() < h + 4 || &buf[..h] != PIPE_HEAD {
            return None;
        }
        let len = u32::from_le_bytes([buf[h], buf[h + 1], buf[h + 2], buf[h + 3]]) as usize;
        buf.get(h + 4..h + 4 + len)
    }

    /// (level 0..6, connection) of the first gamepad in an IpcResult.
    pub fn parse_pipe(payload: &[u8]) -> Option<(u8, u8)> {
        let mut i = 0;
        let list = loop {
            match next(payload, &mut i)? {
                Field::Bytes(5, off, len) => break &payload[off..off + len],
                _ => continue,
            }
        };
        let mut j = 0;
        while let Some(f) = next(list, &mut j) {
            let Field::Bytes(1, off, len) = f else { continue };
            let dev = &list[off..off + len];
            let (mut category, mut conn, mut level) = (None, 0u8, None);
            let mut k = 0;
            while let Some(d) = next(dev, &mut k) {
                match d {
                    Field::Int(2, v) => category = Some(v),
                    Field::Int(3, v) => conn = v as u8,
                    Field::Int(9, v) => level = Some(v),
                    _ => {}
                }
            }
            if category == Some(1) {
                return level.filter(|&l| l <= 6).map(|l| (l as u8, conn));
            }
        }
        None
    }

    pub fn dinput_request() -> Vec<u8> {
        let mut r = vec![0u8; 12];
        r[0] = 0x05;
        r[1] = 0xec;
        r
    }

    /// Level 0..6 from a 04 input report answering the EC query.
    pub fn parse_dinput(r: &[u8]) -> Option<u8> {
        let echo = if r.first() == Some(&0x04) { 15 } else { 14 };
        if r.len() <= echo || r[echo] != 0xec || r[echo - 4] > 6 {
            return None;
        }
        Some(r[echo - 4])
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn pipe() {
            assert_eq!(&pipe_request()[..13], b"FDG_PROTOCOL\n");
            assert_eq!(&pipe_request()[13..], &[5, 0, 0, 0, 0x08, 0x81, 0x20, 0x1a, 0x00]);
            // IpcResult { 1: 0, 5: { 1: DeviceInfo { 2: 1, 3: 2, 9: 4 } } }
            let dev = [0x10, 1, 0x18, 2, 0x48, 4];
            let mut list = vec![0x0a, dev.len() as u8];
            list.extend_from_slice(&dev);
            let mut payload = vec![0x08, 0, 0x2a, list.len() as u8];
            payload.extend_from_slice(&list);
            assert_eq!(parse_pipe(&payload), Some((4, 2)));
            let mut frame = PIPE_HEAD.to_vec();
            frame.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            assert!(pipe_payload(&frame).is_none());
            frame.extend_from_slice(&payload);
            assert_eq!(pipe_payload(&frame), Some(&payload[..]));
        }
        #[test]
        fn dinput() {
            let mut r = vec![0u8; 20];
            r[0] = 0x04;
            r[11] = 3;
            r[15] = 0xec;
            assert_eq!(parse_dinput(&r), Some(3));
            assert_eq!(parse_dinput(&r[1..]), Some(3));
            r[15] = 0;
            assert_eq!(parse_dinput(&r), None);
        }
    }
}

pub mod semico {
    //! SEMICO keyboard receivers (VID 1A2C): 65-byte vendor reports. The status query
    //! [00][AA 55 CC 33 0E] is answered with AA 55 CC 33 0E LL SS (LL percent, SS 0 offline).
    //! Source: HaloBattery SemicoProvider.cs (providers/semico.py #576), citing BatteryHub
    //! drivers/semico.cpp and openajazz PROTOCOL.md. The reply must echo the command.

    pub const COMMAND: [u8; 5] = [0xaa, 0x55, 0xcc, 0x33, 0x0e];

    /// The request with report id 0 in front.
    pub fn request() -> Vec<u8> {
        let mut r = vec![0u8; 65];
        r[1..6].copy_from_slice(&COMMAND);
        r
    }

    /// (online, level) from a reply.
    pub fn parse(r: &[u8]) -> Option<(bool, u8)> {
        let b = if r.len() > 1 && r[0] == 0 && r[1] == 0xaa { &r[1..] } else { r };
        if b.len() < 7 || b[..5] != COMMAND || b[6] > 3 || b[5] > 100 {
            return None;
        }
        Some((b[6] != 0, b[5]))
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn status_reply() {
            assert_eq!(parse(&[0, 0xaa, 0x55, 0xcc, 0x33, 0x0e, 73, 1, 0]), Some((true, 73)));
            assert_eq!(parse(&[0xaa, 0x55, 0xcc, 0x33, 0x0e, 40, 0]), Some((false, 40)));
            assert_eq!(parse(&[0, 0xaa, 0x55, 0xcc, 0x33, 0x0f, 73, 1]), None);
            assert_eq!(parse(&[0, 0xaa, 0x55, 0xcc, 0x33, 0x0e, 173, 1]), None);
            assert_eq!(request()[..6], [0, 0xaa, 0x55, 0xcc, 0x33, 0x0e]);
        }
    }
}

pub mod logitech {

    pub const VOLTAGE_CURVE: [(i32, i32); 13] = [
        (4186, 100),
        (4067, 90),
        (3989, 80),
        (3922, 70),
        (3859, 60),
        (3811, 50),
        (3778, 40),
        (3751, 30),
        (3717, 20),
        (3671, 10),
        (3646, 5),
        (3579, 2),
        (3500, 0),
    ];

    pub fn voltage_to_percent(mv: i32) -> u8 {
        if mv >= VOLTAGE_CURVE[0].0 {
            return 100;
        }
        for i in 1..VOLTAGE_CURVE.len() {
            let (m, l) = VOLTAGE_CURVE[i];
            if mv >= m {
                let (pm, pl) = VOLTAGE_CURVE[i - 1];
                return (l as f64 + (mv - m) as f64 * (pl - l) as f64 / (pm - m) as f64).round() as u8;
            }
        }
        0
    }

    /// (level, charging, approximate) from one battery feature reply.
    pub fn parse_battery(feature: u16, p: &[u8]) -> Option<(u8, bool, bool)> {
        if p.len() < 3 {
            return None;
        }
        let charging = matches!(p[2], 1..=4);
        match feature {
            0x1004 => {
                if (1..=100).contains(&p[0]) {
                    return Some((p[0], charging, false));
                }
                let grade = match p[1] {
                    8 => 90,
                    4 => 50,
                    2 => 20,
                    1 => 5,
                    _ => return None,
                };
                Some((grade, charging, true))
            }
            0x1000 => (1..=100).contains(&p[0]).then_some((p[0], charging, false)),
            0x1001 | 0x1f20 => {
                let mv = p[0] as i32 * 256 + p[1] as i32;
                if (feature == 0x1f20 && p[2] & 1 == 0) || !(2500..=5000).contains(&mv) {
                    return None;
                }
                let chg = p[2] & if feature == 0x1001 { 0x80 } else { 2 } != 0;
                Some((voltage_to_percent(mv), chg, false))
            }
            _ => None,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn battery_features() {
            assert_eq!(parse_battery(0x1004, &[80, 8, 0]), Some((80, false, false)));
            assert_eq!(parse_battery(0x1004, &[0, 4, 1]), Some((50, true, true)));
            assert_eq!(parse_battery(0x1000, &[0, 0, 0]), None);
            // 3.9 V on 0x1001 -> between 60 and 70 %
            let (l, _, _) = parse_battery(0x1001, &[0x0f, 0x3c, 0]).unwrap();
            assert!((60..=70).contains(&l), "{l}");
            assert_eq!(voltage_to_percent(4300), 100);
            assert_eq!(voltage_to_percent(3000), 0);
        }
    }
}

pub mod playstation {

    pub fn parse_ds4(v: u8) -> Option<(u8, bool)> {
        let raw = v & 15;
        let charging = v & 16 != 0;
        if raw <= 10 {
            Some((raw * 10, charging))
        } else if charging && raw == 11 {
            Some((100, true))
        } else {
            None
        }
    }

    pub fn parse_dualsense(v: u8) -> Option<(u8, bool)> {
        let raw = v & 15;
        let charge = v >> 4;
        match charge {
            2 => Some((100, true)),
            0 | 1 if raw <= 10 => Some((raw * 10, charge == 1)),
            _ => None,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn ds4_and_dualsense() {
            assert_eq!(parse_ds4(0x07), Some((70, false)));
            assert_eq!(parse_ds4(0x1b), Some((100, true)));
            assert_eq!(parse_ds4(0x0e), None);
            assert_eq!(parse_dualsense(0x14), Some((40, true)));
            assert_eq!(parse_dualsense(0x20), Some((100, true)));
        }
    }
}

pub mod phonelink {
    use serde_json::Value;

    pub const CONNECTED_SUFFIX: &str = " - Connected to your PC";

    pub fn strings<'a>(v: &'a Value, key: Option<&str>, out: &mut Vec<(Option<String>, &'a str)>) {
        match v {
            Value::String(s) => out.push((key.map(str::to_string), s)),
            Value::Array(a) => a.iter().for_each(|x| strings(x, key, out)),
            Value::Object(o) => o.iter().for_each(|(k, x)| strings(x, Some(k), out)),
            _ => {}
        }
    }

    /// The one percentage in a label ("Battery 82% remaining", "Batterie : 82 %", "٨٢٪"...).
    pub fn level_in(text: &str) -> Option<u8> {
        if text.chars().count() > 100 || !(text.contains('%') || text.contains('٪')) {
            return None;
        }
        let mut runs = Vec::new();
        let mut cur = String::new();
        for c in text.chars() {
            if let Some(d) = c.to_digit(10).or_else(|| ('٠'..='٩').contains(&c).then(|| c as u32 - '٠' as u32)) {
                cur.push(char::from_digit(d, 10).unwrap());
            } else if !cur.is_empty() {
                runs.push(std::mem::take(&mut cur));
            }
        }
        if !cur.is_empty() {
            runs.push(cur);
        }
        if runs.len() != 1 || runs[0].len() > 3 {
            return None;
        }
        runs[0].parse::<u8>().ok().filter(|&l| l <= 100)
    }

    pub fn parse(card: &Value) -> Option<(String, u8, bool)> {
        let mut all = Vec::new();
        strings(card, None, &mut all);
        let mut level = None;
        let mut charging = false;
        for (key, s) in &all {
            if key.as_deref() != Some("tooltip") && key.as_deref() != Some("text") {
                continue;
            }
            let lower = s.to_ascii_lowercase();
            if lower.starts_with("battery") || key.as_deref() == Some("tooltip") {
                if let Some(l) = level_in(s) {
                    level = Some(l);
                    charging = lower.contains("charging");
                    if lower.starts_with("battery") {
                        break;
                    }
                }
            }
        }
        let name = all
            .iter()
            .find_map(|(_, s)| s.strip_suffix(CONNECTED_SUFFIX).map(str::trim).map(str::to_string))
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "Phone".to_string());
        Some((name, level?, charging))
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn levels() {
            assert_eq!(level_in("Battery 82% remaining"), Some(82));
            assert_eq!(level_in("Batterie : 82 %"), Some(82));
            assert_eq!(level_in("٨٢٪"), Some(82));
            assert_eq!(level_in("12 of 34%"), None);
            assert_eq!(level_in("no percent 5"), None);
        }
        #[test]
        fn card() {
            let v: Value = serde_json::from_str(
                r#"{"body":[{"type":"TextBlock","text":"Galaxy S24 - Connected to your PC"},
                {"type":"Column","items":[{"type":"Image","tooltip":"Battery 64% remaining, charging"}]}]}"#,
            )
            .unwrap();
            assert_eq!(parse(&v), Some(("Galaxy S24".to_string(), 64, true)));
        }
    }
}

pub mod standard {

    pub fn scale(value: i64, min: i64, max: i64, vid: u16) -> Option<u8> {
        if value < 0 {
            return None;
        }
        if vid == 0x05ac && value <= 100 {
            return Some(value as u8); // Apple declares 0-255 but reports a percentage
        }
        if max > min {
            return Some(((value - min) as f64 * 100.0 / (max - min) as f64).clamp(0.0, 100.0) as u8);
        }
        (value <= 100).then_some(value as u8)
    }

    pub fn signed(raw: u32, bits: u16, min: i32) -> i64 {
        let raw = raw as i64;
        if min < 0 && bits > 0 && bits < 32 && raw & (1 << (bits - 1)) != 0 {
            raw - (1 << bits)
        } else if min < 0 && bits == 32 {
            raw as u32 as i32 as i64
        } else {
            raw
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn scaling() {
            assert_eq!(scale(255, 0, 255, 0x1234), Some(100));
            assert_eq!(scale(50, 0, 100, 0x1234), Some(50));
            assert_eq!(scale(80, 0, 255, 0x05ac), Some(80));
            assert_eq!(signed(0xff, 8, -1), -1);
        }
    }
}

pub mod version {
    /// "v1.2.3" / "1.2.3" -> (1,2,3)
    pub fn parse_version(s: &str) -> Option<(u32, u32, u32)> {
        let mut it = s
            .trim()
            .trim_start_matches(['v', 'V'])
            .split(['.', '-'])
            .map(|p| p.parse::<u32>().ok());
        Some((it.next()??, it.next().flatten().unwrap_or(0), it.next().flatten().unwrap_or(0)))
    }

    pub fn is_newer(remote: &str, local: &str) -> bool {
        matches!((parse_version(remote), parse_version(local)), (Some(r), Some(l)) if r > l)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn versions() {
            assert!(is_newer("v0.2.0", "0.1.9"));
            assert!(!is_newer("v0.1.0", "0.1.0"));
            assert!(is_newer("1.0", "0.9.9"));
            assert!(!is_newer("garbage", "0.1.0"));
        }
    }
}
