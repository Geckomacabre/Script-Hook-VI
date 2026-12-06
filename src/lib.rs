//! Script Hook VI: the API plugins (`*.asi`) call, in the manner of Script Hook V.
//!
//! larp's Script Hook VI host (`LARP_SHVI=1`) loads this DLL before any plugin and hands it its
//! function table through [`shvi_set_host`]. The host hooks the title's native calls and runs the
//! plugin scripts on the title's script thread; every export here forwards to that table. Plugins
//! find these exports with `GetModuleHandle("ScriptHookVI.dll")` + `GetProcAddress`, or link against
//! this DLL.
//!
//! The calls (C ABI):
//! - `scriptRegister(module, main)`: `main` runs as a script on the title's script thread; it
//!   loops and calls `scriptWait` to give the frame back.
//! - `scriptUnregister(module)`, `scriptWait(ms)`.
//! - `scriptRegisterTick(module, f)`, `scriptUnregisterTick(module)`: `f` is called once a frame
//!   on the title's script thread, natives allowed; it returns without calling `scriptWait`. All
//!   tick callbacks run in one script of this DLL's own.
//! - `nativeInit(hash)`, `nativePush64(value)`, `nativeCall() -> u64*`: one native call, its
//!   arguments as 64-bit slots (an entity, a vector component, an int or a float each take what
//!   the title's handler reads; this title's entities take two slots), its return slots back.
//! - `nativeInvoke(hash, args, count) -> u64*`: the same in one call (null when `count` is over
//!   [`MAX_ARGS`] or there is no host).
//! - `keyboardHandlerRegister(f)`, `keyboardHandlerUnregister(f)`: f(key, repeats, scan, extended,
//!   alt, wasDownBefore, isUpNow), as Script Hook V's.
//! - `getGameBuild() -> const char*`, `shviLog(text)` (a line in larp's log),
//!   `shviApiVersion()` ([`API_LEVEL`]).
//!
//! A native called outside a script or a tick is refused by the host and returns zeroed slots.
#![allow(non_snake_case, clippy::missing_safety_doc)]

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};

type ScriptMain = unsafe extern "C" fn();
type KeyboardHandler = unsafe extern "C" fn(u32, u16, u8, i32, i32, i32, i32);

/// The host's table (larp's `shvi::Api`, version [`VERSION`]).
#[repr(C)]
pub struct Api {
    version: u32,
    script_register: unsafe extern "C" fn(usize, ScriptMain),
    script_unregister: unsafe extern "C" fn(usize),
    script_wait: unsafe extern "C" fn(u32),
    native_init: unsafe extern "C" fn(u64),
    native_push64: unsafe extern "C" fn(u64),
    native_call: unsafe extern "C" fn() -> *mut u64,
    keyboard_register: unsafe extern "C" fn(KeyboardHandler),
    keyboard_unregister: unsafe extern "C" fn(KeyboardHandler),
    game_build: unsafe extern "C" fn() -> *const u8,
    log: unsafe extern "C" fn(*const u8),
}

/// The host table version this DLL takes.
const VERSION: u32 = 1;
/// What `shviApiVersion` answers: 2 = version 1 plus `nativeInvoke` and the tick calls.
pub const API_LEVEL: u32 = 2;
/// Argument slots the host keeps per call.
pub const MAX_ARGS: u32 = 32;
/// The key the tick script is registered under (odd, so never a module handle).
const TICK_MODULE: usize = 0x5449_434B;

static HOST: AtomicPtr<Api> = AtomicPtr::new(std::ptr::null_mut());
static mut ZERO: [u64; 16] = [0; 16];
/// Tick callbacks: (module, callback), in the order they were registered.
static TICKS: Mutex<Vec<(usize, ScriptMain)>> = Mutex::new(Vec::new());
static TICK_SCRIPT: AtomicBool = AtomicBool::new(false);

fn host() -> Option<&'static Api> {
    // SAFETY: set once by the host to its static table, never freed.
    unsafe { HOST.load(Ordering::Acquire).as_ref() }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn shvi_set_host(api: *const Api) -> i32 {
    // SAFETY: the host's static table.
    match unsafe { api.as_ref() } {
        Some(a) if a.version == VERSION => {
            HOST.store(api as *mut Api, Ordering::Release);
            1
        }
        _ => 0,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn scriptRegister(module: usize, main: ScriptMain) {
    if let Some(h) = host() {
        unsafe { (h.script_register)(module, main) }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn scriptUnregister(module: usize) {
    if let Some(h) = host() {
        unsafe { (h.script_unregister)(module) }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn scriptWait(ms: u32) {
    if let Some(h) = host() {
        unsafe { (h.script_wait)(ms) }
    }
}

/// Calls every registered tick callback once.
fn run_ticks() {
    let ticks: Vec<ScriptMain> = TICKS.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|t| t.1).collect();
    for f in ticks {
        // SAFETY: a callback given to scriptRegisterTick.
        unsafe { f() };
    }
}

/// The tick script: the tick callbacks, then the frame back to the title.
unsafe extern "C" fn tick_main() {
    loop {
        run_ticks();
        unsafe { scriptWait(0) };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn scriptRegisterTick(module: usize, f: ScriptMain) {
    let Some(h) = host() else { return };
    TICKS.lock().unwrap_or_else(|e| e.into_inner()).push((module, f));
    if !TICK_SCRIPT.swap(true, Ordering::AcqRel) {
        unsafe { (h.script_register)(TICK_MODULE, tick_main) }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn scriptUnregisterTick(module: usize) {
    TICKS.lock().unwrap_or_else(|e| e.into_inner()).retain(|t| t.0 != module);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nativeInit(hash: u64) {
    if let Some(h) = host() {
        unsafe { (h.native_init)(hash) }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nativePush64(value: u64) {
    if let Some(h) = host() {
        unsafe { (h.native_push64)(value) }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nativeCall() -> *mut u64 {
    match host() {
        Some(h) => unsafe { (h.native_call)() },
        None => std::ptr::addr_of_mut!(ZERO).cast(),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nativeInvoke(hash: u64, args: *const u64, count: u32) -> *mut u64 {
    let Some(h) = host() else { return std::ptr::null_mut() };
    if count > MAX_ARGS || (count > 0 && args.is_null()) {
        return std::ptr::null_mut();
    }
    // SAFETY: `count` slots at `args`, the caller's.
    unsafe {
        (h.native_init)(hash);
        for i in 0..count as usize {
            (h.native_push64)(*args.add(i));
        }
        (h.native_call)()
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn keyboardHandlerRegister(f: KeyboardHandler) {
    if let Some(h) = host() {
        unsafe { (h.keyboard_register)(f) }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn keyboardHandlerUnregister(f: KeyboardHandler) {
    if let Some(h) = host() {
        unsafe { (h.keyboard_unregister)(f) }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn getGameBuild() -> *const u8 {
    match host() {
        Some(h) => unsafe { (h.game_build)() },
        None => c"".as_ptr().cast(),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn shviLog(text: *const u8) {
    if let Some(h) = host() {
        unsafe { (h.log)(text) }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn shviApiVersion() -> u32 {
    API_LEVEL
}

#[cfg(test)]
mod tests {
    //! A stand-in host that records what reaches it.
    use super::*;

    static SEEN: Mutex<Vec<String>> = Mutex::new(Vec::new());
    static MAIN: Mutex<Option<usize>> = Mutex::new(None);
    static mut RET: [u64; 16] = [0; 16];

    fn seen(s: String) {
        SEEN.lock().unwrap().push(s);
    }
    unsafe extern "C" fn register(m: usize, f: ScriptMain) {
        seen(format!("register {m:#x}"));
        *MAIN.lock().unwrap() = Some(f as usize);
    }
    unsafe extern "C" fn unregister(m: usize) {
        seen(format!("unregister {m:#x}"));
    }
    unsafe extern "C" fn wait(ms: u32) {
        seen(format!("wait {ms}"));
    }
    unsafe extern "C" fn init(h: u64) {
        seen(format!("init {h:#x}"));
    }
    unsafe extern "C" fn push(v: u64) {
        seen(format!("push {v}"));
    }
    unsafe extern "C" fn call() -> *mut u64 {
        seen("call".into());
        std::ptr::addr_of_mut!(RET).cast()
    }
    unsafe extern "C" fn key(_: KeyboardHandler) {}
    unsafe extern "C" fn build() -> *const u8 {
        c"test".as_ptr().cast()
    }
    unsafe extern "C" fn log(_: *const u8) {}

    static FAKE: Api = Api {
        version: VERSION,
        script_register: register,
        script_unregister: unregister,
        script_wait: wait,
        native_init: init,
        native_push64: push,
        native_call: call,
        keyboard_register: key,
        keyboard_unregister: key,
        game_build: build,
        log,
    };

    unsafe extern "C" fn tick_a() {
        seen("tick a".into());
    }
    unsafe extern "C" fn tick_b() {
        seen("tick b".into());
    }

    #[test]
    fn forwards_invokes_and_ticks() {
        unsafe {
            assert!(nativeInvoke(1, std::ptr::null(), 0).is_null(), "no host yet");
            let old = Api { version: 9, ..FAKE };
            assert_eq!(shvi_set_host(&old), 0);
            assert_eq!(shvi_set_host(&FAKE), 1);
            assert_eq!(shviApiVersion(), 2);

            let args = [7u64, 8, 9];
            assert!(!nativeInvoke(0xABC, args.as_ptr(), 3).is_null());
            assert!(nativeInvoke(0xABC, args.as_ptr(), MAX_ARGS + 1).is_null());
            assert!(nativeInvoke(0xABC, std::ptr::null(), 1).is_null());

            scriptRegisterTick(0x10000, tick_a);
            scriptRegisterTick(0x20000, tick_b);
            scriptUnregisterTick(0x20000);
            assert_eq!(*MAIN.lock().unwrap(), Some(tick_main as usize));
            run_ticks();
            run_ticks();
            scriptWait(0);
        }
        let got = SEEN.lock().unwrap().clone();
        assert_eq!(
            got,
            [
                "init 0xabc",
                "push 7",
                "push 8",
                "push 9",
                "call",
                "register 0x5449434b",
                "tick a",
                "tick a",
                "wait 0",
            ]
        );
    }
}
