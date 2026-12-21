//! Minimal Windows HID layer: enumerate collections with their report lengths,
//! open them for I/O, and exchange output / input / feature reports with timeouts.

use std::ffi::c_void;

use windows::core::{GUID, PCWSTR};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_Device_Interface_ListW, CM_Get_Device_Interface_List_SizeW, CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CR_SUCCESS,
};
use windows::Win32::Devices::HumanInterfaceDevice::*;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_FLAGS_AND_ATTRIBUTES, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::Win32::System::IO::{CancelIo, GetOverlappedResult, OVERLAPPED};

const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
pub const HIDP_STATUS_SUCCESS: i32 = 0x0011_0000;

/// One HID top-level collection (Windows exposes each as its own device path).
#[derive(Clone, Debug)]
pub struct HidInfo {
    pub path: String,
    pub vid: u16,
    pub pid: u16,
    pub usage_page: u16,
    pub usage: u16,
    pub input_len: u16,
    pub output_len: u16,
    pub feature_len: u16,
    pub interface: Option<u8>,
    pub product: String,
    pub bluetooth: bool,
}

impl HidInfo {
    pub fn is_mouse(&self) -> bool {
        self.usage_page == 1 && self.usage == 2
    }
    pub fn is_keyboard(&self) -> bool {
        self.usage_page == 1 && self.usage == 6
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

fn open_raw(path: &str, access: u32, overlapped: bool) -> Option<Handle> {
    let w = wide(path);
    let flags = if overlapped {
        FILE_FLAG_OVERLAPPED
    } else {
        FILE_FLAGS_AND_ATTRIBUTES(0)
    };
    unsafe {
        CreateFileW(
            PCWSTR(w.as_ptr()),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            flags,
            None,
        )
        .ok()
        .map(Handle)
    }
}

/// Parsed report descriptor of an open collection. Freed on drop.
pub struct Preparsed(pub PHIDP_PREPARSED_DATA);
impl Drop for Preparsed {
    fn drop(&mut self) {
        unsafe {
            let _ = HidD_FreePreparsedData(self.0);
        }
    }
}

fn preparsed(h: HANDLE) -> Option<Preparsed> {
    let mut p = PHIDP_PREPARSED_DATA::default();
    unsafe {
        if HidD_GetPreparsedData(h, &mut p).as_bool() && p.0 != 0 {
            Some(Preparsed(p))
        } else {
            None
        }
    }
}

fn interface_number(path: &str) -> Option<u8> {
    let lower = path.to_ascii_lowercase();
    let at = lower.find("&mi_")?;
    u8::from_str_radix(lower.get(at + 4..at + 6)?, 16).ok()
}

/// All present HID collections. Opening with access 0 never disturbs the device
/// and also works for the keyboard / mouse collections Windows keeps exclusive.
pub fn enumerate() -> Vec<HidInfo> {
    let mut out = Vec::new();
    unsafe {
        let guid: GUID = HidD_GetHidGuid();
        let mut len = 0u32;
        if CM_Get_Device_Interface_List_SizeW(&mut len, &guid, PCWSTR::null(), CM_GET_DEVICE_INTERFACE_LIST_PRESENT) != CR_SUCCESS
            || len == 0
        {
            return out;
        }
        let mut buf = vec![0u16; len as usize];
        if CM_Get_Device_Interface_ListW(&guid, PCWSTR::null(), &mut buf, CM_GET_DEVICE_INTERFACE_LIST_PRESENT) != CR_SUCCESS {
            return out;
        }
        for chunk in buf.split(|&c| c == 0).filter(|c| !c.is_empty()) {
            let path = String::from_utf16_lossy(chunk);
            if let Some(info) = describe(&path) {
                out.push(info);
            }
        }
    }
    out
}

fn describe(path: &str) -> Option<HidInfo> {
    let h = open_raw(path, 0, false)?;
    unsafe {
        let mut attrs = HIDD_ATTRIBUTES {
            Size: std::mem::size_of::<HIDD_ATTRIBUTES>() as u32,
            ..Default::default()
        };
        if !HidD_GetAttributes(h.0, &mut attrs).as_bool() {
            return None;
        }
        let pp = preparsed(h.0)?;
        let mut caps = HIDP_CAPS::default();
        if HidP_GetCaps(pp.0, &mut caps).0 != HIDP_STATUS_SUCCESS {
            return None;
        }
        let mut name = [0u16; 128];
        let product = if HidD_GetProductString(h.0, name.as_mut_ptr() as *mut c_void, (name.len() * 2) as u32).as_bool() {
            let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
            String::from_utf16_lossy(&name[..end]).trim().to_string()
        } else {
            String::new()
        };
        let lower = path.to_ascii_lowercase();
        Some(HidInfo {
            path: path.to_string(),
            vid: attrs.VendorID,
            pid: attrs.ProductID,
            usage_page: caps.UsagePage,
            usage: caps.Usage,
            input_len: caps.InputReportByteLength,
            output_len: caps.OutputReportByteLength,
            feature_len: caps.FeatureReportByteLength,
            interface: interface_number(path),
            product,
            bluetooth: lower.contains("{00001124-0000-1000-8000-00805f9b34fb}") || lower.contains("{00001812-0000-1000-8000-00805f9b34fb}"),
        })
    }
}

/// An opened collection for report I/O.
pub struct HidDevice {
    h: Handle,
    event: Handle,
    pub info: HidInfo,
}

impl HidDevice {
    /// Read/write handle. Fails for collections Windows owns exclusively.
    pub fn open(info: &HidInfo) -> Option<HidDevice> {
        let h = open_raw(&info.path, GENERIC_READ | GENERIC_WRITE, true)?;
        let event = unsafe { CreateEventW(None, true, false, None).ok()? };
        Some(HidDevice {
            h,
            event: Handle(event),
            info: info.clone(),
        })
    }

    /// Read-only handle: enough to listen to the input reports a device pushes.
    pub fn open_read(info: &HidInfo) -> Option<HidDevice> {
        let h = open_raw(&info.path, GENERIC_READ, true)?;
        let event = unsafe { CreateEventW(None, true, false, None).ok()? };
        Some(HidDevice {
            h,
            event: Handle(event),
            info: info.clone(),
        })
    }

    /// Read-only handle without data access: enough for Get Feature / Get Input Report.
    pub fn open_query(info: &HidInfo) -> Option<HidDevice> {
        let h = open_raw(&info.path, 0, true)?;
        let event = unsafe { CreateEventW(None, true, false, None).ok()? };
        Some(HidDevice {
            h,
            event: Handle(event),
            info: info.clone(),
        })
    }

    fn sized(data: &[u8], len: u16) -> Vec<u8> {
        let mut buf = data.to_vec();
        if len > 0 {
            buf.resize(len as usize, 0);
        }
        buf
    }

    /// Interrupt-OUT write. data[0] is the report id (0 when the device uses none).
    pub fn write(&self, data: &[u8]) -> bool {
        let buf = Self::sized(data, self.info.output_len);
        unsafe {
            let mut ov = OVERLAPPED {
                hEvent: self.event.0,
                ..Default::default()
            };
            let mut written = 0u32;
            let started = WriteFile(self.h.0, Some(&buf), None, Some(&mut ov));
            if started.is_err() && windows::Win32::Foundation::GetLastError() != windows::Win32::Foundation::ERROR_IO_PENDING {
                return false;
            }
            if WaitForSingleObject(self.event.0, 1000) != WAIT_OBJECT_0 {
                let _ = CancelIo(self.h.0);
                let _ = GetOverlappedResult(self.h.0, &ov, &mut written, true);
                return false;
            }
            GetOverlappedResult(self.h.0, &ov, &mut written, false).is_ok()
        }
    }

    /// One input report, or an empty Vec after `timeout_ms`.
    pub fn read(&self, timeout_ms: u32) -> Vec<u8> {
        let len = self.info.input_len.max(1) as usize;
        let mut buf = vec![0u8; len];
        unsafe {
            let mut ov = OVERLAPPED {
                hEvent: self.event.0,
                ..Default::default()
            };
            let mut got = 0u32;
            let started = ReadFile(self.h.0, Some(&mut buf), None, Some(&mut ov));
            if started.is_err() && windows::Win32::Foundation::GetLastError() != windows::Win32::Foundation::ERROR_IO_PENDING {
                return Vec::new();
            }
            if WaitForSingleObject(self.event.0, timeout_ms) != WAIT_OBJECT_0 {
                let _ = CancelIo(self.h.0);
                let _ = GetOverlappedResult(self.h.0, &ov, &mut got, true);
                return Vec::new();
            }
            if GetOverlappedResult(self.h.0, &ov, &mut got, false).is_err() {
                return Vec::new();
            }
        }
        buf.truncate(got_len(&buf, len));
        buf
    }

    /// Discard reports already queued, so a reply is not confused with stale data.
    pub fn drain(&self) {
        for _ in 0..8 {
            if self.read(5).is_empty() {
                break;
            }
        }
    }

    pub fn set_feature(&self, data: &[u8], len: Option<u16>) -> bool {
        let mut buf = Self::sized(data, len.unwrap_or(self.info.feature_len));
        unsafe { HidD_SetFeature(self.h.0, buf.as_mut_ptr() as *const c_void, buf.len() as u32).as_bool() }
    }

    pub fn get_feature(&self, report_id: u8, len: u16) -> Option<Vec<u8>> {
        let mut buf = vec![0u8; len.max(2) as usize];
        buf[0] = report_id;
        unsafe {
            HidD_GetFeature(self.h.0, buf.as_mut_ptr() as *mut c_void, buf.len() as u32)
                .as_bool()
                .then_some(buf)
        }
    }

    pub fn get_input_report(&self, report_id: u8, len: u16) -> Option<Vec<u8>> {
        let mut buf = vec![0u8; len.max(2) as usize];
        buf[0] = report_id;
        unsafe {
            HidD_GetInputReport(self.h.0, buf.as_mut_ptr() as *mut c_void, buf.len() as u32)
                .as_bool()
                .then_some(buf)
        }
    }

    /// HID SET_REPORT(Output) over the control pipe, for dongles that refuse WriteFile.
    pub fn set_output_report(&self, data: &[u8]) -> bool {
        let mut buf = Self::sized(data, self.info.output_len);
        unsafe { HidD_SetOutputReport(self.h.0, buf.as_mut_ptr() as *const c_void, buf.len() as u32).as_bool() }
    }

    pub fn preparsed(&self) -> Option<Preparsed> {
        preparsed(self.h.0)
    }
}

// ReadFile on HID always fills a whole report; keep the full buffer.
fn got_len(_buf: &[u8], len: usize) -> usize {
    len
}

pub fn hex(data: &[u8], max: usize) -> String {
    data.iter().take(max).map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ")
}
