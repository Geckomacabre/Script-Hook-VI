//! `ScriptHookVI.log` next to the DLL, written fresh each launch.

use std::io::Write;
use std::path::Path;
use std::sync::Mutex;

use windows_sys::Win32::System::SystemInformation::GetLocalTime;

static FILE: Mutex<Option<std::fs::File>> = Mutex::new(None);

pub fn open(dir: &Path) {
    let f = std::fs::OpenOptions::new().create(true).write(true).truncate(true).open(dir.join("ScriptHookVI.log"));
    *FILE.lock().unwrap_or_else(|e| e.into_inner()) = f.ok();
}

pub fn line(s: &str) {
    // SAFETY: fills the struct.
    let t = unsafe {
        let mut t = std::mem::zeroed();
        GetLocalTime(&mut t);
        t
    };
    if let Some(f) = FILE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        let _ = writeln!(f, "[{:02}:{:02}:{:02}.{:03}] {s}", t.wHour, t.wMinute, t.wSecond, t.wMilliseconds);
        let _ = f.flush();
    }
}

#[macro_export]
macro_rules! log {
    ($($t:tt)*) => { $crate::log::line(&format!($($t)*)) };
}
