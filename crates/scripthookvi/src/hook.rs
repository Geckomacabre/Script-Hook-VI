//! The hook at the interpreter's native call (`vzeroupper; call r15`, 6 bytes).
//!
//! The site becomes `jmp thunk; nop`. The thunk, on a page within rel32 of the site:
//! saves the flags, the volatile registers and xmm0-5; calls `before(regs)` on a 16-byte aligned
//! stack with shadow space; restores everything; then runs the replaced call itself as
//! `vzeroupper; push <site+6>; jmp r15`, so the handler returns straight into the title's code
//! (its unwind data covers that frame; nothing of ours is on the stack while a handler runs).
//!
//! Stack: before a `call` rsp = 0 mod 16. 8 pushes keep it there and `sub rsp, 0x80` too, so
//! `call rax` enters `before` at the ABI's 8 mod 16. (An entry hook's thunk, made for rsp = 8 mod
//! 16, needs 0x88 instead; using that here faulted on an aligned SSE store, 2026-12-04.)

use std::ffi::c_void;

use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE, PAGE_READWRITE, VirtualAlloc, VirtualProtect,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

pub const SITE_BYTES: [u8; 6] = [0xC5, 0xF8, 0x77, 0x41, 0xFF, 0xD7];

fn thunk(before: usize, resume: usize) -> Vec<u8> {
    let mut c = vec![0x9C, 0x50, 0x51, 0x52, 0x41, 0x50, 0x41, 0x51, 0x41, 0x52, 0x41, 0x53];
    c.extend([0x48, 0x81, 0xEC, 0x80, 0, 0, 0]); // sub rsp, 0x80
    for x in 0..6u8 {
        c.extend([0xF3, 0x0F, 0x7F, 0x44 | x << 3, 0x24, 0x20 + 0x10 * x]); // movdqu [rsp+0x20+16x], xmmX
    }
    c.extend([0x48, 0x8D, 0x8C, 0x24, 0x80, 0, 0, 0]); // lea rcx, [rsp+0x80]: the saved registers
    c.extend([0x48, 0xB8]);
    c.extend((before as u64).to_le_bytes()); // mov rax, before
    c.extend([0xFF, 0xD0]); // call rax
    for x in 0..6u8 {
        c.extend([0xF3, 0x0F, 0x6F, 0x44 | x << 3, 0x24, 0x20 + 0x10 * x]); // movdqu xmmX, [rsp+..]
    }
    c.extend([0x48, 0x81, 0xC4, 0x80, 0, 0, 0]); // add rsp, 0x80
    c.extend([0x41, 0x5B, 0x41, 0x5A, 0x41, 0x59, 0x41, 0x58, 0x5A, 0x59, 0x58, 0x9D]);
    c.extend([0xC5, 0xF8, 0x77]); // vzeroupper
    c.extend([0x48, 0x8D, 0x64, 0x24, 0xF8]); // lea rsp, [rsp-8] (flags untouched)
    c.extend([0xC7, 0x04, 0x24]);
    c.extend((resume as u32).to_le_bytes()); // mov dword [rsp], resume.lo
    c.extend([0xC7, 0x44, 0x24, 0x04]);
    c.extend(((resume >> 32) as u32).to_le_bytes()); // mov dword [rsp+4], resume.hi
    c.extend([0x41, 0xFF, 0xE7]); // jmp r15
    c
}

/// A fresh page within ±1.75 GiB of `near`.
fn alloc_near(near: usize) -> Option<*mut u8> {
    const GRAN: usize = 0x1_0000;
    const REACH: usize = 0x7000_0000;
    let start = near & !(GRAN - 1);
    let mut a = start.saturating_sub(GRAN);
    while a > near.saturating_sub(REACH) && a > GRAN {
        // SAFETY: asks for a free region at `a`; null if it is taken.
        let p = unsafe { VirtualAlloc(a as *const c_void, 4096, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE) };
        if !p.is_null() {
            return Some(p.cast());
        }
        a -= GRAN;
    }
    let mut a = start + GRAN;
    while a < near + REACH {
        // SAFETY: as above.
        let p = unsafe { VirtualAlloc(a as *const c_void, 4096, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE) };
        if !p.is_null() {
            return Some(p.cast());
        }
        a += GRAN;
    }
    None
}

/// Hooks `site` (its 6 bytes checked first).
///
/// # Safety
/// `site` is the interpreter's native call in the mapped image, and no title code runs yet.
pub unsafe fn install(site: usize, before: unsafe extern "C" fn(*mut u64)) -> Result<(), String> {
    // SAFETY: the caller's promise (inside the image).
    let now = unsafe { std::slice::from_raw_parts(site as *const u8, 6) };
    if now != SITE_BYTES {
        return Err(format!("site bytes differ ({now:02x?}): already hooked by something else?"));
    }
    let code = thunk(before as usize, site + 6);
    let page = alloc_near(site).ok_or("no free page within rel32 of the site")?;
    let rel = page as i64 - (site as i64 + 5);
    let rel = i32::try_from(rel).map_err(|_| "thunk page out of rel32 reach")?;
    let mut old = 0;
    // SAFETY: our fresh page; then the six checked bytes of the title's code.
    unsafe {
        std::ptr::copy_nonoverlapping(code.as_ptr(), page, code.len());
        if VirtualProtect(page as *const c_void, 4096, PAGE_EXECUTE_READ, &mut old) == 0 {
            return Err(format!("VirtualProtect(thunk): {}", std::io::Error::last_os_error()));
        }
        if VirtualProtect(site as *const c_void, 6, PAGE_EXECUTE_READWRITE, &mut old) == 0 {
            return Err(format!("VirtualProtect(site): {}", std::io::Error::last_os_error()));
        }
        let mut patch = [0xE9, 0, 0, 0, 0, 0x90];
        patch[1..5].copy_from_slice(&rel.to_le_bytes());
        std::ptr::copy_nonoverlapping(patch.as_ptr(), site as *mut u8, 6);
        let mut ignored = 0;
        VirtualProtect(site as *const c_void, 6, old, &mut ignored);
        FlushInstructionCache(GetCurrentProcess(), site as *const c_void, 6);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEEN: AtomicU64 = AtomicU64::new(0);
    static SEEN_RDX: AtomicU64 = AtomicU64::new(0);

    unsafe extern "C" fn before(regs: *mut u64) {
        // Regs: r11, r10, r9, r8, rdx, rcx, rax, flags.
        SEEN_RDX.store(unsafe { *regs.add(4) }, Ordering::Relaxed);
        let v = std::hint::black_box([1.5f64; 4]); // aligned SSE use in our frame
        SEEN.fetch_add(v.iter().sum::<f64>() as u64 / 6, Ordering::Relaxed);
    }

    extern "system" fn handler(x: u64) -> u64 {
        let v = std::hint::black_box([2.0f64; 4]);
        x + v.iter().sum::<f64>() as u64 / 8
    }

    /// f(handler, x): `push r15; sub rsp,0x20; mov r15,rcx; mov rcx,rdx; vzeroupper; call r15;
    /// add rsp,0x20; pop r15; ret`, hooked at the vzeroupper.
    #[test]
    fn thunk_round_trip() {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc};
        let code: [u8; 26] = [
            0x41, 0x57, 0x48, 0x83, 0xEC, 0x20, 0x49, 0x89, 0xCF, 0x48, 0x89, 0xD1, //
            0xC5, 0xF8, 0x77, 0x41, 0xFF, 0xD7, // site at +12
            0x48, 0x83, 0xC4, 0x20, 0x41, 0x5F, 0xC3, 0xCC,
        ];
        let page = unsafe { VirtualAlloc(std::ptr::null(), 4096, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) } as *mut u8;
        unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), page, code.len()) };
        let f: extern "system" fn(extern "system" fn(u64) -> u64, u64) -> u64 = unsafe { std::mem::transmute(page) };
        assert_eq!(f(handler, 41), 42);
        unsafe { super::install(page as usize + 12, before) }.unwrap();
        assert_eq!(f(handler, 41), 42);
        assert_eq!(f(handler, 99), 100);
        assert_eq!(SEEN.load(Ordering::Relaxed), 2);
        assert_eq!(SEEN_RDX.load(Ordering::Relaxed), 99);
        // A second install is refused (the bytes are ours now).
        assert!(unsafe { super::install(page as usize + 12, before) }.is_err());
    }
}
