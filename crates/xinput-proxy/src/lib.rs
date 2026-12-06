//! `xinput1_4.dll` proxy: put next to darner.exe. Every XInput call goes to the System32 copy
//! (loaded on first use); at process start it loads `ScriptHookVI.dll` from its own folder.
//! `SCRIPTHOOKVI=0` in the environment skips that.
#![allow(non_snake_case, clippy::missing_safety_doc)]

use std::ffi::c_void;
use std::sync::OnceLock;

use windows_sys::Win32::System::LibraryLoader::{
    DisableThreadLibraryCalls, GetModuleFileNameW, GetProcAddress, LoadLibraryW,
};
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

static REAL: OnceLock<usize> = OnceLock::new();

fn real() -> usize {
    *REAL.get_or_init(|| {
        let mut buf = [0u16; 260];
        // SAFETY: a buffer of its length.
        let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), 260) } as usize;
        let mut path: Vec<u16> = buf[..n].to_vec();
        path.extend("\\xinput1_4.dll\0".encode_utf16());
        // SAFETY: a NUL-terminated path.
        unsafe { LoadLibraryW(path.as_ptr()) as usize }
    })
}

fn proc(name: &[u8]) -> Option<usize> {
    let m = real();
    if m == 0 {
        return None;
    }
    // SAFETY: a loaded module; `name` is NUL-terminated, or an ordinal below 0x10000.
    unsafe { GetProcAddress(m as *mut c_void, name.as_ptr()) }.map(|f| f as usize)
}

fn ordinal(n: u16) -> Option<usize> {
    let m = real();
    if m == 0 {
        return None;
    }
    // SAFETY: an ordinal lookup (MAKEINTRESOURCE).
    unsafe { GetProcAddress(m as *mut c_void, n as usize as *const u8) }.map(|f| f as usize)
}

const NOT_CONNECTED: u32 = 1167; // ERROR_DEVICE_NOT_CONNECTED

macro_rules! forward {
    ($name:ident, $find:expr, ($($a:ident: $t:ty),*) -> $r:ty, $fail:expr) => {
        #[unsafe(no_mangle)]
        pub unsafe extern "system" fn $name($($a: $t),*) -> $r {
            static F: OnceLock<Option<usize>> = OnceLock::new();
            match *F.get_or_init(|| $find) {
                // SAFETY: the System32 export of the same name/ordinal and signature.
                Some(f) => unsafe { std::mem::transmute::<usize, unsafe extern "system" fn($($t),*) -> $r>(f)($($a),*) },
                None => $fail,
            }
        }
    };
}

type P = *mut c_void;
forward!(XInputGetState, proc(b"XInputGetState\0"), (i: u32, s: P) -> u32, NOT_CONNECTED);
forward!(XInputSetState, proc(b"XInputSetState\0"), (i: u32, s: P) -> u32, NOT_CONNECTED);
forward!(XInputGetCapabilities, proc(b"XInputGetCapabilities\0"), (i: u32, f: u32, c: P) -> u32, NOT_CONNECTED);
forward!(XInputEnable, proc(b"XInputEnable\0"), (e: i32) -> (), ());
forward!(XInputGetAudioDeviceIds, proc(b"XInputGetAudioDeviceIds\0"), (i: u32, r: P, rc: P, c: P, cc: P) -> u32, NOT_CONNECTED);
forward!(XInputGetBatteryInformation, proc(b"XInputGetBatteryInformation\0"), (i: u32, t: u8, b: P) -> u32, NOT_CONNECTED);
forward!(XInputGetKeystroke, proc(b"XInputGetKeystroke\0"), (i: u32, r: u32, k: P) -> u32, NOT_CONNECTED);
forward!(XInputGetStateEx, ordinal(100), (i: u32, s: P) -> u32, NOT_CONNECTED);
forward!(XInputWaitForGuideButton, ordinal(101), (i: u32, f: u32, s: P) -> u32, NOT_CONNECTED);
forward!(XInputCancelGuideButtonWait, ordinal(102), (i: u32) -> u32, NOT_CONNECTED);
forward!(XInputPowerOffController, ordinal(103), (i: u32) -> u32, NOT_CONNECTED);
forward!(XInputGetBaseBusInformation, ordinal(104), (i: u32, b: P) -> u32, NOT_CONNECTED);
forward!(XInputGetCapabilitiesEx, ordinal(108), (a: u32, i: u32, f: u32, c: P) -> u32, NOT_CONNECTED);

#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllMain(module: *mut c_void, reason: u32, _: *mut c_void) -> i32 {
    if reason == 1 {
        // SAFETY: our module, at attach.
        unsafe { DisableThreadLibraryCalls(module) };
        if std::env::var_os("SCRIPTHOOKVI").is_some_and(|v| v == "0") {
            return 1;
        }
        let mut buf = [0u16; 1024];
        // SAFETY: our module, a buffer of its length.
        let n = unsafe { GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) } as usize;
        let path = &buf[..n];
        let cut = path.iter().rposition(|&c| c == u16::from(b'\\')).map_or(0, |i| i + 1);
        let mut dll: Vec<u16> = path[..cut].to_vec();
        dll.extend("ScriptHookVI.dll\0".encode_utf16());
        // SAFETY: a NUL-terminated path; ScriptHookVI only registers a loader notification at attach.
        unsafe { LoadLibraryW(dll.as_ptr()) };
    }
    1
}
