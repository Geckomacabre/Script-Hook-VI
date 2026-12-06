//! Script Hook VI: plugin scripts (`*.asi`) for the title running under Darner, in the manner of
//! Script Hook V on PC. One drop-in DLL, no changes to Darner.
//!
//! Loading: a proxy (`xinput1_4.dll` next to darner.exe) loads this DLL at process start. It
//! registers a loader notification; when Darner maps the title image (`darner-image-*.dll`) it is
//! recognised by signature, before any of its code runs, and:
//! - the interpreter's native call site and the script-handler getter are found by pattern;
//! - every native handler is found by scan ([`scan`]), nothing read from files;
//! - the native call site is hooked ([`hook`]).
//!
//! Each frame (the title's own frame counter), on the first script thread that reaches the hook
//! while its running script has a handler object, every plugin script whose wait is over runs in
//! its own fiber until it calls `scriptWait`. Plugins are loaded from `<this DLL's folder>\scripts`
//! and the folder itself (`*.asi`) once the first frame has ticked.
//!
//! Exports (C ABI, as Script Hook V's where one exists): scriptRegister, scriptUnregister,
//! scriptWait, nativeInit, nativePush64, nativeCall, keyboardHandlerRegister,
//! keyboardHandlerUnregister, getGameBuild, getGameImageBase, shviLog, shviApiVersion.
//!
//! Off switches: `ScriptHookVI.ini` next to the DLL with `Enabled=0`; or `DARNER_SHVI=1` (the
//! Darner fork's built-in hook owns the site then).
#![allow(non_snake_case, clippy::missing_safety_doc)]

mod hook;
mod log;
mod scan;

use std::ffi::{CString, c_void};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use windows_sys::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleA, GetProcAddress, LoadLibraryW};
use windows_sys::Win32::System::ProcessStatus::{K32EnumProcessModules, K32GetModuleBaseNameW};
use windows_sys::Win32::System::Threading::{
    ConvertFiberToThread, ConvertThreadToFiber, CreateFiber, GetCurrentProcess, GetCurrentThreadId, IsThreadAFiber,
    SwitchToFiber,
};

pub const API_VERSION: u32 = 1;
const GET_FRAME_COUNT: u64 = 0x030E_FF3E_8820_56A7;
/// `lea rcx, [rsp+..]; vzeroupper; call r15`: the hook goes on the last 6 bytes.
const SITE_SIG: &str = "48 8D 8C 24 ?? ?? ?? ?? C5 F8 77 41 FF D7";
const SITE_OFFSET: usize = 8;
/// The getter of the running script's handler object (null for a script without one).
const GETTER_SIG: &str = "56 48 83 EC 30 48 8D 74 24 2C 48 89 F1 E8 ?? ?? ?? ?? 8B 0E E8 ?? ?? ?? ?? 48 85 C0";

static DIR: OnceLock<PathBuf> = OnceLock::new();
static INSTALLED: AtomicBool = AtomicBool::new(false);
static READY: AtomicBool = AtomicBool::new(false);
static BASE: AtomicUsize = AtomicUsize::new(0);
static GETTER: AtomicUsize = AtomicUsize::new(0);
static FRAME_FN: AtomicUsize = AtomicUsize::new(0);
static BUILD: OnceLock<CString> = OnceLock::new();
static NATIVES: OnceLock<std::collections::HashMap<u64, usize>> = OnceLock::new();
static OWNER: AtomicU32 = AtomicU32::new(0);
static LAST_FRAME: AtomicU64 = AtomicU64::new(u64::MAX);
static IN_TICK: AtomicBool = AtomicBool::new(false);
static PLUGINS_LOADING: AtomicBool = AtomicBool::new(false);
static MAIN_FIBER: AtomicUsize = AtomicUsize::new(0);
static CURRENT: AtomicUsize = AtomicUsize::new(usize::MAX);

fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    s.encode_wide().chain(Some(0)).collect()
}

// ---------------------------------------------------------------------------------------------
// Start-up

#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllMain(module: *mut c_void, reason: u32, _: *mut c_void) -> i32 {
    if reason == 1 {
        // SAFETY: our own module handle, at attach.
        unsafe { attach(module) };
    }
    1
}

unsafe fn attach(module: *mut c_void) {
    let mut buf = [0u16; 1024];
    // SAFETY: our module, a buffer of its length.
    let n = unsafe { GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) } as usize;
    let path = PathBuf::from(String::from_utf16_lossy(&buf[..n]));
    let dir = path.parent().map(PathBuf::from).unwrap_or_default();
    log::open(&dir);
    let _ = DIR.set(dir.clone());
    log!("Script Hook VI {} (API {API_VERSION}) in {}", env!("CARGO_PKG_VERSION"), dir.display());
    let ini = std::fs::read_to_string(dir.join("ScriptHookVI.ini")).unwrap_or_default();
    if ini.lines().any(|l| l.replace(' ', "").eq_ignore_ascii_case("enabled=0")) {
        log!("off: ScriptHookVI.ini says Enabled=0");
        return;
    }
    if std::env::var_os("DARNER_SHVI").is_some_and(|v| v == "1") {
        log!("off: DARNER_SHVI=1 (the Darner fork's built-in hook owns the native call site)");
        return;
    }
    // SAFETY: ntdll is always loaded; the documented callback signature.
    unsafe {
        let ntdll = GetModuleHandleA(c"ntdll.dll".as_ptr().cast());
        match GetProcAddress(ntdll, c"LdrRegisterDllNotification".as_ptr().cast()) {
            Some(f) => {
                let f: unsafe extern "system" fn(u32, Notify, *mut c_void, *mut *mut c_void) -> i32 = std::mem::transmute(f);
                let mut cookie = std::ptr::null_mut();
                let status = f(0, on_dll, std::ptr::null_mut(), &mut cookie);
                if status != 0 {
                    log!("LdrRegisterDllNotification failed: {status:#x}");
                }
            }
            None => log!("no LdrRegisterDllNotification"),
        }
        // The title may already be mapped (this DLL loaded late).
        let mut mods = vec![std::ptr::null_mut(); 1024];
        let mut need = 0;
        if K32EnumProcessModules(GetCurrentProcess(), mods.as_mut_ptr(), (mods.len() * 8) as u32, &mut need) != 0 {
            for &m in mods.iter().take((need as usize / 8).min(mods.len())) {
                let mut name = [0u16; 260];
                let n = K32GetModuleBaseNameW(GetCurrentProcess(), m, name.as_mut_ptr(), 260) as usize;
                consider(&String::from_utf16_lossy(&name[..n]), m as usize);
            }
        }
    }
}

#[repr(C)]
struct UnicodeString {
    len: u16,
    max: u16,
    buf: *const u16,
}
#[repr(C)]
struct NotifyData {
    flags: u32,
    full_name: *const UnicodeString,
    base_name: *const UnicodeString,
    base: *mut c_void,
    size: u32,
}
type Notify = unsafe extern "system" fn(u32, *const NotifyData, *mut c_void);

/// The loader's notification (under its lock): recognise and hook only, no loading or waiting.
unsafe extern "system" fn on_dll(reason: u32, data: *const NotifyData, _: *mut c_void) {
    if reason != 1 || INSTALLED.load(Ordering::Relaxed) {
        return;
    }
    // SAFETY: the loader's data for this notification.
    unsafe {
        let Some(d) = data.as_ref() else { return };
        let Some(n) = d.base_name.as_ref() else { return };
        let name = String::from_utf16_lossy(std::slice::from_raw_parts(n.buf, n.len as usize / 2));
        consider(&name, d.base as usize);
    }
}

/// A module `name` mapped at `base`: the title image if its signatures are there.
unsafe fn consider(name: &str, base: usize) {
    if !name.to_ascii_lowercase().starts_with("darner-image-") || INSTALLED.load(Ordering::Relaxed) {
        return;
    }
    // SAFETY: a mapped image.
    let Some(img) = (unsafe { scan::Image::new(base) }) else { return };
    let site = img.find(&scan::pattern(SITE_SIG));
    let getter = img.find(&scan::pattern(GETTER_SIG));
    if site.len() != 1 || getter.len() != 1 {
        if !site.is_empty() || !getter.is_empty() {
            log!("{name}: not this title build (site matches {}, getter matches {}): skipped", site.len(), getter.len());
        }
        return;
    }
    if INSTALLED.swap(true, Ordering::Relaxed) {
        return;
    }
    let t = std::time::Instant::now();
    let (natives, ambiguous) = img.natives();
    let natives: std::collections::HashMap<u64, usize> = natives.into_iter().map(|(h, rva)| (h, base + rva)).collect();
    log!(
        "{name}: title image at {base:#x} ({} MiB); site +{:#x}, getter +{:#x}; {} natives by scan ({} constants dropped) in {} ms",
        img.size >> 20,
        site[0] + SITE_OFFSET,
        getter[0],
        natives.len(),
        ambiguous,
        t.elapsed().as_millis()
    );
    let Some(&frame) = natives.get(&GET_FRAME_COUNT) else {
        log!("no frame counter native: not installed");
        return;
    };
    // Darner names the copy after the original's hash: darner-image-<hash16>[-p<patches>].dll.
    let build = name.get(13..).unwrap_or("").split(['.', '-']).next().unwrap_or("");
    let build = if build.len() >= 8 { build.to_owned() } else { format!("{:08x}-{:x}", img.timestamp, img.size) };
    let _ = BUILD.set(CString::new(build).unwrap_or_default());
    BASE.store(base, Ordering::Relaxed);
    GETTER.store(base + getter[0], Ordering::Relaxed);
    FRAME_FN.store(frame, Ordering::Relaxed);
    let _ = NATIVES.set(natives);
    // SAFETY: the site found above; the loader is mapping the image, none of its code runs yet.
    match unsafe { hook::install(base + site[0] + SITE_OFFSET, at_native) } {
        Ok(()) => {
            READY.store(true, Ordering::Release);
            log!("hooked; game build {}; plugins load after the first frame", BUILD.get().and_then(|b| b.to_str().ok()).unwrap_or(""));
        }
        Err(e) => log!("not hooked: {e}"),
    }
}

// ---------------------------------------------------------------------------------------------
// Natives

#[repr(C)]
struct Ctx {
    args: *const u64,
    ret: *mut u64,
    count: i32,
}

struct Call {
    hash: u64,
    args: [u64; 32],
    count: usize,
    ret: [u64; 16],
}
static mut CALL: Call = Call { hash: 0, args: [0; 32], count: 0, ret: [0; 16] };
static REFUSED: AtomicU64 = AtomicU64::new(0);

fn in_script() -> bool {
    // SAFETY: plain query.
    MAIN_FIBER.load(Ordering::Relaxed) != 0 && unsafe { GetCurrentThreadId() } == OWNER.load(Ordering::Relaxed)
}

/// The title's frame counter (GET_FRAME_COUNT's handler: no lock, any thread).
fn frame_count() -> u64 {
    let mut ret = [0u64; 4];
    let ctx = Ctx { args: std::ptr::null(), ret: ret.as_mut_ptr(), count: 0 };
    // SAFETY: the handler found by scan, called as the interpreter calls it.
    let f: unsafe extern "system" fn(*const Ctx) = unsafe { std::mem::transmute(FRAME_FN.load(Ordering::Relaxed)) };
    unsafe { f(&ctx) };
    ret[0] & 0xFFFF_FFFF
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nativeInit(hash: u64) {
    // SAFETY: calls are built on the owner thread's fibers (checked at nativeCall).
    let c = unsafe { &mut *std::ptr::addr_of_mut!(CALL) };
    c.hash = hash;
    c.count = 0;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nativePush64(value: u64) {
    // SAFETY: as nativeInit.
    let c = unsafe { &mut *std::ptr::addr_of_mut!(CALL) };
    if c.count < c.args.len() {
        c.args[c.count] = value;
        c.count += 1;
    }
}

/// One native call in one step: `count` argument slots at `args`; returns the 16 return slots (zeroed,
/// and null returned instead, when refused: outside a script tick, or an unknown hash). For hosts
/// such as the .NET one, called from a tick callback (`scriptRegisterTick`) or a script fiber.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nativeInvoke(hash: u64, args: *const u64, count: u32) -> *mut u64 {
    // SAFETY: as nativeInit; `args` holds `count` slots (the caller's promise).
    unsafe {
        nativeInit(hash);
        for i in 0..count.min(32) as usize {
            nativePush64(*args.add(i));
        }
        let ret = nativeCall();
        let ok = in_script() && NATIVES.get().is_some_and(|m| m.contains_key(&hash));
        if ok { ret } else { std::ptr::null_mut() }
    }
}

/// Calls the native built with nativeInit/nativePush64; returns its return slots (zeroed when refused).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nativeCall() -> *mut u64 {
    // SAFETY: as nativeInit.
    let c = unsafe { &mut *std::ptr::addr_of_mut!(CALL) };
    c.ret = [0; 16];
    if !in_script() {
        if REFUSED.fetch_add(1, Ordering::Relaxed) < 5 {
            log!("native {:016x} called outside a script tick: refused", c.hash);
        }
        return c.ret.as_mut_ptr();
    }
    let Some(&handler) = NATIVES.get().and_then(|m| m.get(&c.hash)) else {
        if REFUSED.fetch_add(1, Ordering::Relaxed) < 50 {
            log!("unknown native {:016x}: refused", c.hash);
        }
        return c.ret.as_mut_ptr();
    };
    let ctx = Ctx { args: c.args.as_ptr(), ret: c.ret.as_mut_ptr(), count: c.count as i32 };
    // SAFETY: a handler of the title's (found by its own hash), on the script thread in a tick.
    let f: unsafe extern "system" fn(*const Ctx) = unsafe { std::mem::transmute(handler) };
    unsafe { f(&ctx) };
    c.ret.as_mut_ptr()
}

// ---------------------------------------------------------------------------------------------
// Scripts (fibers) and keyboard

type ScriptMain = unsafe extern "C" fn();
type KeyboardHandler = unsafe extern "C" fn(u32, u16, u8, i32, i32, i32, i32);

struct Script {
    module: usize,
    main: ScriptMain,
    fiber: usize,
    wake: u64,
}
static SCRIPTS: Mutex<Vec<Script>> = Mutex::new(Vec::new());
/// Tick callbacks: called once per tick on the script thread's own stack (not a fiber), natives allowed.
static TICKS: Mutex<Vec<(usize, ScriptMain)>> = Mutex::new(Vec::new());

/// `f` is called every tick, before the scripts, on the title's script thread with natives allowed.
/// For hosts whose code must not run on a fiber (the .NET runtime). It must return each time.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scriptRegisterTick(module: usize, f: ScriptMain) {
    log!("tick callback registered by module {module:#x}");
    TICKS.lock().unwrap_or_else(|e| e.into_inner()).push((module, f));
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn scriptUnregisterTick(module: usize) {
    TICKS.lock().unwrap_or_else(|e| e.into_inner()).retain(|&(m, _)| m != module);
}
static KEYBOARD: Mutex<Vec<KeyboardHandler>> = Mutex::new(Vec::new());
static KEYS_DOWN: Mutex<[bool; 256]> = Mutex::new([false; 256]);

fn now_ms() -> u64 {
    // SAFETY: no arguments.
    unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn scriptRegister(module: usize, main: ScriptMain) {
    log!("script registered by module {module:#x}");
    SCRIPTS.lock().unwrap_or_else(|e| e.into_inner()).push(Script { module, main, fiber: 0, wake: 0 });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn scriptUnregister(module: usize) {
    // A fiber is parked (never woken), not deleted under itself.
    for s in SCRIPTS.lock().unwrap_or_else(|e| e.into_inner()).iter_mut().filter(|s| s.module == module) {
        s.wake = u64::MAX;
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn scriptWait(ms: u32) {
    let (i, main) = (CURRENT.load(Ordering::Relaxed), MAIN_FIBER.load(Ordering::Relaxed));
    if i == usize::MAX || main == 0 {
        return;
    }
    if let Some(s) = SCRIPTS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(i) {
        s.wake = if ms == u32::MAX { u64::MAX } else { now_ms() + u64::from(ms) };
    }
    // SAFETY: the tick's fiber, alive while it runs.
    unsafe { SwitchToFiber(main as *const c_void) };
}

unsafe extern "system" fn fiber_main(param: *mut c_void) {
    let main = SCRIPTS.lock().unwrap_or_else(|e| e.into_inner()).get(param as usize).map(|s| s.main);
    if let Some(main) = main {
        // SAFETY: the plugin's entry point.
        unsafe { main() };
    }
    loop {
        // SAFETY: as scriptWait.
        unsafe { scriptWait(u32::MAX) };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn keyboardHandlerRegister(f: KeyboardHandler) {
    KEYBOARD.lock().unwrap_or_else(|e| e.into_inner()).push(f);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn keyboardHandlerUnregister(f: KeyboardHandler) {
    KEYBOARD.lock().unwrap_or_else(|e| e.into_inner()).retain(|&g| g as usize != f as usize);
}

fn poll_keyboard() {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let handlers = KEYBOARD.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if handlers.is_empty() {
        return;
    }
    let mut pid = 0;
    // SAFETY: plain queries.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut pid) };
    if pid != std::process::id() {
        return;
    }
    let mut down = KEYS_DOWN.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: plain query.
    let alt = unsafe { GetAsyncKeyState(0x12) } < 0;
    for vk in 1u32..255 {
        // SAFETY: plain query.
        let now = unsafe { GetAsyncKeyState(vk as i32) } < 0;
        let was = down[vk as usize];
        if now != was {
            down[vk as usize] = now;
            for h in &handlers {
                // SAFETY: SHV's arguments (key, repeats, scan, extended, alt, wasDown, isUp).
                unsafe { h(vk, 1, 0, 0, i32::from(alt), i32::from(was), i32::from(!now)) };
            }
        }
    }
}

/// `GetCurrentFiber()`: the TEB's FiberData.
fn current_fiber() -> usize {
    let f: usize;
    // SAFETY: reads this thread's TEB.
    unsafe { std::arch::asm!("mov {}, gs:[0x20]", out(reg) f, options(nostack, readonly, preserves_flags)) };
    f
}

unsafe fn tick() {
    // SAFETY: the documented fiber calls; converted back if we converted.
    unsafe {
        let was_fiber = IsThreadAFiber() != 0;
        static ONCE: AtomicBool = AtomicBool::new(false);
        if !ONCE.swap(true, Ordering::Relaxed) {
            log!("script thread is {}a fiber before our tick", if was_fiber { "" } else { "not " });
        }
        let main = if was_fiber { current_fiber() } else { ConvertThreadToFiber(std::ptr::null()) as usize };
        if main == 0 {
            return;
        }
        MAIN_FIBER.store(main, Ordering::Relaxed);
        poll_keyboard();
        let ticks = TICKS.lock().unwrap_or_else(|e| e.into_inner()).clone();
        for (_, f) in ticks {
            // Runs on this thread's own stack: the main fiber is the converted thread.
            f();
        }
        let now = now_ms();
        let count = SCRIPTS.lock().unwrap_or_else(|e| e.into_inner()).len();
        for i in 0..count {
            let fiber = {
                let mut list = SCRIPTS.lock().unwrap_or_else(|e| e.into_inner());
                let s = &mut list[i];
                if s.wake > now {
                    continue;
                }
                if s.fiber == 0 {
                    s.fiber = CreateFiber(1 << 20, Some(fiber_main), i as *const c_void) as usize;
                }
                s.fiber
            };
            if fiber != 0 {
                CURRENT.store(i, Ordering::Relaxed);
                SwitchToFiber(fiber as *const c_void);
                CURRENT.store(usize::MAX, Ordering::Relaxed);
            }
        }
        MAIN_FIBER.store(0, Ordering::Relaxed);
        if !was_fiber {
            ConvertFiberToThread();
        }
    }
}

/// Before each of the title's native calls (the thunk calls this on an aligned stack).
unsafe extern "C" fn at_native(_regs: *mut u64) {
    if !READY.load(Ordering::Relaxed) {
        return;
    }
    // SAFETY: plain query.
    let me = unsafe { GetCurrentThreadId() };
    let owner = OWNER.load(Ordering::Relaxed);
    if owner != 0 && owner != me {
        return;
    }
    let frame = frame_count();
    if LAST_FRAME.load(Ordering::Relaxed) == frame {
        return;
    }
    // SAFETY: the title's getter (found by signature): no arguments, a pointer back.
    let get: extern "system" fn() -> usize = unsafe { std::mem::transmute(GETTER.load(Ordering::Relaxed)) };
    if get() == 0 {
        return;
    }
    if owner == 0 && OWNER.compare_exchange(0, me, Ordering::Relaxed, Ordering::Relaxed).is_ok() {
        log!("plugin scripts run on script thread {me}");
    }
    if LAST_FRAME.swap(frame, Ordering::Relaxed) == frame || IN_TICK.swap(true, Ordering::Acquire) {
        return;
    }
    if !PLUGINS_LOADING.swap(true, Ordering::Relaxed) {
        let _ = std::thread::Builder::new().name("shvi-plugins".into()).spawn(load_plugins);
    }
    // SAFETY: on the owner script thread at the interpreter's native call.
    unsafe { tick() };
    IN_TICK.store(false, Ordering::Release);
}

fn load_plugins() {
    let Some(dir) = DIR.get() else { return };
    let mut list: Vec<PathBuf> = [dir.join("scripts"), dir.clone()]
        .iter()
        .flat_map(|d| std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("asi")))
        .collect();
    list.sort();
    if list.is_empty() {
        log!("no plugins (*.asi) in {}\\scripts or {}", dir.display(), dir.display());
    }
    for p in list {
        // SAFETY: a NUL-terminated path.
        let m = unsafe { LoadLibraryW(wide(p.as_os_str()).as_ptr()) };
        if m.is_null() {
            log!("plugin {} not loaded: {}", p.display(), std::io::Error::last_os_error());
        } else {
            log!("plugin {} loaded", p.display());
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The rest of the API

#[unsafe(no_mangle)]
pub unsafe extern "C" fn getGameBuild() -> *const u8 {
    BUILD.get().map_or(c"".as_ptr(), |b| b.as_ptr()).cast()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn getGameImageBase() -> usize {
    BASE.load(Ordering::Relaxed)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn shviApiVersion() -> u32 {
    API_VERSION
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn shviLog(text: *const u8) {
    if !text.is_null() {
        // SAFETY: a NUL-terminated string from the plugin.
        log!("[plugin] {}", unsafe { std::ffi::CStr::from_ptr(text.cast()) }.to_string_lossy());
    }
}
