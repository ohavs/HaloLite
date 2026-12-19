# HaloLite

A lightweight Windows tray app (Rust, ~1 MB, no installer) that shows the battery of your
wireless devices: dongle mice and keyboards (branded or not), controllers, Bluetooth
headphones and your phone.

- **Tray:** one icon per device (a thin ring and the percentage), or a single summary icon.
  Hover for a tooltip, left-click for a flyout listing every device.
- **Colours:** green while charging, amber at 30% or less, red at 20% or less. A device that
  stopped answering (an asleep mouse) keeps its last value, greyed, for 10 minutes.
- **Right-click menu:** icon mode, Start with Windows, Refresh, Scan report, check for updates, Exit.
- **Updates:** the app checks GitHub Releases once a day (and on demand) and installs a new
  version itself, after verifying its SHA-256.

## Download

**[Download the installer (HaloLite-Setup.exe)](https://github.com/ohavs/HaloLite/releases/latest/download/HaloLite-Setup.exe)**
for Windows 10/11 x64. It installs for your user only, so no administrator rights are needed. It adds
a Start menu entry, starts with Windows (optional) and shows up in *Installed apps* for uninstalling.

A portable single file is also available: [HaloLite.exe](https://github.com/ohavs/HaloLite/releases/latest/download/HaloLite.exe).

Windows SmartScreen may warn about an unsigned app: *More info* > *Run anyway*.
If something goes wrong, the reason is written to `%APPDATA%\HaloLite\crash.log`.

## Releasing a version

Bump `version` in `Cargo.toml` and push to `main`. When that version has no release yet,
GitHub Actions builds the exe on Windows and publishes Release `v<version>` with `HaloLite.exe` and
`HaloLite.exe.sha256`. Installed copies pick it up within a day (or via *Check for updates*).

## What it can read

| Source | Devices |
|---|---|
| CompX report-8 (detected by HID signature, any VID/PID) | Most 2.4 GHz AliExpress gaming mice: VXE, ATK, Attack Shark, MCHOSE, unbranded... |
| YiChip 0xF7 (any 3151:xxxx receiver) | AliExpress keyboards: Royuan, Epomaker, MonsGeek, AULA, unbranded... |
| Telink dms (any 248A receiver with collection 008C:0001) | Darmoshark and other Telink mice |
| Logitech HID++ 2.0 / 1.0 | Unifying, Bolt and LIGHTSPEED receivers |
| Standard HID battery (06:20 / 85:65) | Any device that follows the HID spec, including nested fields in mouse/keyboard collections |
| XInput + Windows.Gaming.Input | Controllers in Xbox mode (percentage when the driver reports one, otherwise a grade) |
| DualShock 4 / DualSense input report | Sony pads and clones in "PS4 mode" |
| Windows Bluetooth battery property | Headphones, phones, BLE mice and keyboards |
| Phone Link companion card | Your phone, as Phone Link shows it |

Every request is a read-only query taken from a documented or open-source protocol. The
sources are named at the top of each file in `src/providers/`. Replies are validated
(checksums, command echo), so a device from another family can't produce a false reading.

**If a device doesn't show up:** right-click, then *Scan report*. It lists every HID
collection with its VID:PID, usage and report lengths, plus what each reader tried.
That's enough to add a new device. Some cheap receivers don't pass the battery level
to the PC at all; no software can read those.

## Build

```bash
# on Windows
cargo build --release
# cross-compile from Linux
rustup target add x86_64-pc-windows-gnu && sudo apt install gcc-mingw-w64-x86-64
cargo build --release --target x86_64-pc-windows-gnu
```

Protocol tests run on any OS: `cargo test --example protocol_tests`.
Design preview (PNG): `cargo run --example preview` (set `WINDIR` to a folder containing `Fonts/`).

Protocol knowledge comes from [HaloBattery](https://github.com/HeyOkay/HaloBattery)
(GPL-3.0), so this project is GPL-3.0-only as well.
