//! Reads the mapped title image in memory: executable sections, byte patterns with wildcards, the
//! exception directory (function starts), and the native handlers.
//!
//! Native discovery: every native handler of the title names its own hash when the interpreter
//! asks (`count < 0`) with `movabs r, <hash>; mov [rax], r` (`48 B8+r imm64 48 89 r<<3`). The
//! function holding that store is the handler: its start comes from the exception directory
//! (following chained unwind entries back to the primary one); a leaf handler with no entry starts
//! at `cmp dword [rcx+0x10], 0` right after int3 padding. A hash found in more than one function
//! is a constant, not a native, and is dropped.

use std::collections::HashMap;

#[derive(Clone, Copy)]
#[repr(C)]
struct RuntimeFunction {
    begin: u32,
    end: u32,
    unwind: u32,
}

pub struct Image {
    pub base: usize,
    pub size: usize,
    pub timestamp: u32,
    /// (rva, len) of each executable section.
    exec: Vec<(usize, usize)>,
    /// The exception directory, sorted by `begin` (as the PE format requires).
    pdata: &'static [RuntimeFunction],
}

unsafe fn rd<T: Copy>(at: usize) -> T {
    // SAFETY: the caller reads inside the mapped image.
    unsafe { std::ptr::read_unaligned(at as *const T) }
}

impl Image {
    /// # Safety
    /// `base` is a mapped PE image (headers and every section readable).
    pub unsafe fn new(base: usize) -> Option<Image> {
        unsafe {
            if rd::<u16>(base) != 0x5A4D {
                return None;
            }
            let pe = base + rd::<u32>(base + 0x3C) as usize;
            if rd::<u32>(pe) != 0x4550 || rd::<u16>(pe + 4) != 0x8664 {
                return None;
            }
            let sections = rd::<u16>(pe + 6) as usize;
            let timestamp = rd::<u32>(pe + 8);
            let opt_size = rd::<u16>(pe + 20) as usize;
            let opt = pe + 24;
            if rd::<u16>(opt) != 0x20B {
                return None;
            }
            let size = rd::<u32>(opt + 56) as usize;
            let (exc_rva, exc_size) = (rd::<u32>(opt + 112 + 3 * 8) as usize, rd::<u32>(opt + 112 + 3 * 8 + 4) as usize);
            let mut exec = Vec::new();
            for i in 0..sections {
                let s = opt + opt_size + i * 40;
                let (vsize, va, ch) = (rd::<u32>(s + 8) as usize, rd::<u32>(s + 12) as usize, rd::<u32>(s + 36));
                if ch & 0x2000_0000 != 0 && va < size {
                    exec.push((va, vsize.min(size - va)));
                }
            }
            let pdata = if exc_rva != 0 && exc_rva + exc_size <= size {
                std::slice::from_raw_parts((base + exc_rva) as *const RuntimeFunction, exc_size / 12)
            } else {
                &[]
            };
            Some(Image { base, size, timestamp, exec, pdata })
        }
    }

    fn section(&self, rva: usize, len: usize) -> &[u8] {
        // SAFETY: an executable section of the mapped image (bounded by SizeOfImage).
        unsafe { std::slice::from_raw_parts((self.base + rva) as *const u8, len) }
    }

    /// Every rva where `pat` (None = any byte) matches, in executable sections.
    pub fn find(&self, pat: &[Option<u8>]) -> Vec<usize> {
        let mut out = Vec::new();
        let Some(first) = pat.iter().position(Option::is_some) else { return out };
        let lead = pat[first].unwrap_or(0);
        for &(rva, len) in &self.exec {
            let b = self.section(rva, len);
            if b.len() < pat.len() {
                continue;
            }
            for i in 0..=b.len() - pat.len() {
                if b[i + first] == lead && pat.iter().zip(&b[i..]).all(|(p, &x)| p.is_none_or(|p| p == x)) {
                    out.push(rva + i);
                }
            }
        }
        out
    }

    /// The primary function start holding `rva`, from the exception directory.
    fn start_of(&self, rva: usize) -> Option<usize> {
        let rva = rva as u32;
        let i = self.pdata.partition_point(|f| f.begin <= rva).checked_sub(1)?;
        let mut f = self.pdata[i];
        if f.begin == 0 || rva >= f.end {
            return None;
        }
        for _ in 0..32 {
            let u = f.unwind as usize;
            if u + 4 > self.size {
                return None;
            }
            // SAFETY: inside the image (checked above).
            let (flags, count) = unsafe { (rd::<u8>(self.base + u) >> 3, rd::<u8>(self.base + u + 2) as usize) };
            if flags & 4 == 0 {
                return Some(f.begin as usize);
            }
            let chained = u + 4 + ((count + 1) & !1) * 2;
            if chained + 12 > self.size {
                return None;
            }
            // SAFETY: as above.
            f = unsafe { rd::<RuntimeFunction>(self.base + chained) };
        }
        None
    }

    /// hash -> handler rva, and how many hashes were dropped as ambiguous.
    pub fn natives(&self) -> (HashMap<u64, usize>, usize) {
        let mut found: HashMap<u64, Option<usize>> = HashMap::new();
        for &(rva, len) in &self.exec {
            let b = self.section(rva, len);
            if b.len() < 13 {
                continue;
            }
            for i in 0..b.len() - 13 {
                if b[i] != 0x48 || b[i + 1] & 0xF8 != 0xB8 || b[i + 10] != 0x48 || b[i + 11] != 0x89 || b[i + 12] != (b[i + 1] - 0xB8) << 3 {
                    continue;
                }
                let hash = u64::from_le_bytes(b[i + 2..i + 10].try_into().unwrap_or_default());
                let start = self.start_of(rva + i).or_else(|| {
                    // A leaf handler: `cmp dword [rcx+0x10], 0` after int3 padding, within 0x100 bytes back.
                    let lo = i.saturating_sub(0x100).max(1);
                    (lo..i.saturating_sub(3)).rev().find(|&k| b[k..k + 4] == [0x83, 0x79, 0x10, 0x00] && b[k - 1] == 0xCC).map(|k| rva + k)
                });
                let Some(start) = start else { continue };
                found
                    .entry(hash)
                    .and_modify(|e| {
                        if *e != Some(start) {
                            *e = None;
                        }
                    })
                    .or_insert(Some(start));
            }
        }
        let ambiguous = found.values().filter(|v| v.is_none()).count();
        // A handler names its own hash in its first KiB (a leaf start found too far back fails this).
        let names_itself = |h: u64, rva: usize| {
            rva + 1024 <= self.size && {
                // SAFETY: inside the image (checked).
                let code = unsafe { std::slice::from_raw_parts((self.base + rva) as *const u8, 1024) };
                code.windows(8).any(|w| w == h.to_le_bytes())
            }
        };
        (found.into_iter().filter_map(|(h, s)| Some((h, s?))).filter(|&(h, s)| names_itself(h, s)).collect(), ambiguous)
    }
}

/// "48 8D ?? 24" -> pattern.
pub fn pattern(s: &str) -> Vec<Option<u8>> {
    s.split_whitespace().map(|t| u8::from_str_radix(t, 16).ok()).collect()
}

#[cfg(test)]
mod tests {
    /// `SHVI_TEST_IMAGE=<title exe> SHVI_TEST_LIST=<hash rva list>`: the scan on the real image,
    /// mapped read-only as an image (sections at their RVAs), against a known list.
    #[test]
    fn scan_real_image() {
        use windows_sys::Win32::System::LibraryLoader::{LOAD_LIBRARY_AS_IMAGE_RESOURCE, LoadLibraryExW};
        let (Some(img), Some(list)) = (std::env::var_os("SHVI_TEST_IMAGE"), std::env::var_os("SHVI_TEST_LIST")) else {
            eprintln!("SHVI_TEST_IMAGE / SHVI_TEST_LIST not set: skipped");
            return;
        };
        let w = super::super::wide(&img);
        let m = unsafe { LoadLibraryExW(w.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_AS_IMAGE_RESOURCE) } as usize;
        assert_ne!(m, 0, "not mapped");
        let image = unsafe { super::Image::new(m & !3) }.expect("PE");
        let site = image.find(&super::pattern(super::super::SITE_SIG));
        let getter = image.find(&super::pattern(super::super::GETTER_SIG));
        println!("site {:x?} getter {:x?}", site, getter);
        assert_eq!((site.len(), getter.len()), (1, 1));
        let t = std::time::Instant::now();
        let (natives, amb) = image.natives();
        println!("natives {} ambiguous {amb} in {:?}", natives.len(), t.elapsed());
        let known: Vec<(u64, usize)> = std::fs::read_to_string(list)
            .unwrap()
            .lines()
            .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
            .map(|l| {
                let mut it = l.split_whitespace();
                (u64::from_str_radix(it.next().unwrap(), 16).unwrap(), usize::from_str_radix(it.next().unwrap(), 16).unwrap())
            })
            .collect();
        let ok = known.iter().filter(|(h, r)| natives.get(h) == Some(r)).count();
        println!("match known {ok} / {}", known.len());
        assert_eq!(ok, known.len());
        assert!(natives.contains_key(&super::super::GET_FRAME_COUNT));
    }
}
