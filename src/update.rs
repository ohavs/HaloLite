//! In-app updates from GitHub Releases.
//!
//! 1. GET api.github.com/repos/{REPO}/releases/latest and compare its tag with our version.
//! 2. Download the release asset `HaloLite.exe` and its `HaloLite.exe.sha256`; refuse on mismatch.
//! 3. Rename the running exe to `HaloLite.exe.old` (Windows allows renaming a running image),
//!    put the new file in its place, start it with `--updated` and exit. The new instance
//!    deletes the `.old` file. Any failure puts the original back.
//!
//! HTTPS goes through WinHTTP (the OS TLS stack and proxy settings); no extra dependencies.

use std::ffi::c_void;
use std::path::{Path, PathBuf};

use windows::core::PCWSTR;
use windows::Win32::Networking::WinHttp::*;
use windows::Win32::Security::Cryptography::{BCryptHash, BCRYPT_SHA256_ALG_HANDLE};

/// GitHub repository that publishes releases ("owner/name").
pub const REPO: &str = "ohavs/HaloLite";
pub const ASSET: &str = "HaloLite.exe";

#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    pub exe_url: String,
    pub sha_url: Option<String>,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

struct H(*mut c_void);
impl Drop for H {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

/// HTTPS GET following redirects. Returns the body when the final status is 200.
pub fn get(url: &str, limit: usize) -> Option<Vec<u8>> {
    let rest = url.strip_prefix("https://")?;
    let (host, path) = rest
        .split_once('/')
        .map(|(h, p)| (h, format!("/{p}")))
        .unwrap_or((rest, "/".into()));
    let agent = wide(&format!("HaloLite/{}", env!("CARGO_PKG_VERSION")));
    let host_w = wide(host);
    let path_w = wide(&path);
    let verb = wide("GET");
    let headers = wide("Accept: application/vnd.github+json, application/octet-stream, */*\r\n");
    unsafe {
        let session = H(WinHttpOpen(
            PCWSTR(agent.as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ));
        if session.0.is_null() {
            return None;
        }
        let _ = WinHttpSetTimeouts(session.0, 10_000, 10_000, 15_000, 60_000);
        let connect = H(WinHttpConnect(
            session.0,
            PCWSTR(host_w.as_ptr()),
            INTERNET_DEFAULT_HTTPS_PORT as u16,
            0,
        ));
        if connect.0.is_null() {
            return None;
        }
        let request = H(WinHttpOpenRequest(
            connect.0,
            PCWSTR(verb.as_ptr()),
            PCWSTR(path_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        ));
        if request.0.is_null() {
            return None;
        }
        WinHttpSendRequest(request.0, Some(&headers[..headers.len() - 1]), None, 0, 0, 0).ok()?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut()).ok()?;
        let mut status = 0u32;
        let mut size = 4u32;
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status as *mut u32 as *mut c_void),
            &mut size,
            std::ptr::null_mut(),
        )
        .ok()?;
        if status != 200 {
            return None;
        }
        let mut body = Vec::new();
        loop {
            let mut avail = 0u32;
            WinHttpQueryDataAvailable(request.0, &mut avail).ok()?;
            if avail == 0 {
                break;
            }
            let start = body.len();
            body.resize(start + avail as usize, 0);
            let mut read = 0u32;
            WinHttpReadData(request.0, body[start..].as_mut_ptr() as *mut c_void, avail, &mut read).ok()?;
            body.truncate(start + read as usize);
            if body.len() > limit {
                return None;
            }
        }
        Some(body)
    }
}

pub use crate::protocol::version::is_newer;

/// The latest release if it is newer than this build; Err when GitHub can't be reached.
pub fn check() -> Result<Option<Release>, String> {
    let body = get(&format!("https://api.github.com/repos/{REPO}/releases/latest"), 2 << 20).ok_or("could not reach GitHub")?;
    let v: serde_json::Value = serde_json::from_slice(&body).map_err(|_| "unexpected answer from GitHub")?;
    let tag = v.get("tag_name").and_then(|t| t.as_str()).ok_or("unexpected answer from GitHub")?.to_string();
    if !is_newer(&tag, env!("CARGO_PKG_VERSION")) {
        return Ok(None);
    }
    let empty = Vec::new();
    let assets = v.get("assets").and_then(|a| a.as_array()).unwrap_or(&empty);
    let url_of = |name: &str| {
        assets
            .iter()
            .find(|a| a.get("name").and_then(|n| n.as_str()) == Some(name))
            .and_then(|a| a.get("browser_download_url")?.as_str().map(str::to_string))
    };
    Ok(Some(Release {
        version: tag.trim_start_matches(['v', 'V']).to_string(),
        exe_url: url_of(ASSET).ok_or("the new release has no HaloLite.exe yet")?,
        sha_url: url_of(&format!("{ASSET}.sha256")),
    }))
}

pub fn sha256_hex(data: &[u8]) -> String {
    let mut out = [0u8; 32];
    unsafe {
        let _ = BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut out);
    }
    out.iter().map(|b| format!("{b:02x}")).collect()
}

fn old_path(exe: &Path) -> PathBuf {
    exe.with_file_name(format!("{}.old", exe.file_name().and_then(|n| n.to_str()).unwrap_or(ASSET)))
}

/// Download, verify and swap in the new exe. Returns the path to launch.
pub fn install(release: &Release) -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let data = get(&release.exe_url, 64 << 20).ok_or("download failed")?;
    if data.len() < 64 * 1024 || &data[..2] != b"MZ" {
        return Err("downloaded file is not a Windows program".into());
    }
    match &release.sha_url {
        Some(url) => {
            let text = get(url, 4096).ok_or("checksum download failed")?;
            let expected = String::from_utf8_lossy(&text)
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            if expected.len() != 64 || expected != sha256_hex(&data) {
                return Err("checksum mismatch - update refused".into());
            }
        }
        None => return Err("release has no checksum file - update refused".into()),
    }
    let new = exe.with_file_name(format!("{ASSET}.new"));
    std::fs::write(&new, &data).map_err(|e| format!("cannot write next to the app: {e}"))?;
    let old = old_path(&exe);
    let _ = std::fs::remove_file(&old);
    std::fs::rename(&exe, &old).map_err(|e| {
        let _ = std::fs::remove_file(&new);
        format!("cannot replace the app: {e}")
    })?;
    if let Err(e) = std::fs::rename(&new, &exe) {
        let _ = std::fs::rename(&old, &exe);
        let _ = std::fs::remove_file(&new);
        return Err(format!("cannot replace the app: {e}"));
    }
    Ok(exe)
}

/// After an update: remove the previous exe (it may still be closing).
pub fn cleanup_old() {
    if let Ok(exe) = std::env::current_exe() {
        let old = old_path(&exe);
        std::thread::spawn(move || {
            for _ in 0..20 {
                if !old.exists() || std::fs::remove_file(&old).is_ok() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
        });
    }
}
