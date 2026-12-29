//! The runtime as a stand-in for the game's FidelityFX loader DLL (`--features standin`).
//!
//! Hosts map the DLLs a game ships beside its exe themselves, bind their imports and call their
//! DllMain before the game's entry point. As `amd_fidelityfx_loader_xbox.dll` the runtime is one
//! of them: the game exe stays as it was (hosts that know builds by the exe's hash keep knowing
//! it), and nothing has to be patched. The original DLL, renamed
//! `amd_fidelityfx_loader_xbox_original.dll`, is imported here, so the host maps and binds it too;
//! each of its exports is a jump to the original's.
//!
//! PengVIn (a native Linux host) serves the FidelityFX loader itself when its FSR 4 is on and then
//! never maps the file. It always maps `vcruntime140_1.dll`, so a second build (`--features
//! pengvin`) stands in for that one the same way. That one starts truekeys on PengVIn only, and
//! where it is mapped there the FidelityFX stand-in leaves the start to it.

#[cfg(not(test))]
use core::ffi::c_void;

#[cfg(not(test))]
use crate::{truekeys_start, TRUEKEYS_IMPORT_DIR};

/// The supported build, checked in the mapped header before anything is touched: its link time
/// stamp and image size, and its import directory (hosts clear the header's copy).
const BUILD_TIME_STAMP: u32 = 0x6AF7_83D4;
const BUILD_IMAGE_SIZE: u32 = 0x0B06_D000;
const BUILD_IMPORT_DIR: [u32; 2] = [0x0679_1AB4, 0x564];

#[cfg(all(feature = "standin", not(test)))]
#[link(name = "amd_fidelityfx_loader_xbox_original", kind = "raw-dylib")]
extern "C" {
    #[link_name = "ffxConfigure"]
    fn original_configure();
    #[link_name = "ffxCreateContext"]
    fn original_create_context();
    #[link_name = "ffxDestroyContext"]
    fn original_destroy_context();
    #[link_name = "ffxDispatch"]
    fn original_dispatch();
    #[link_name = "ffxQuery"]
    fn original_query();
}

#[cfg(all(feature = "pengvin", not(test)))]
#[link(name = "vcruntime140_1_original", kind = "raw-dylib")]
extern "C" {
    #[link_name = "__CxxFrameHandler4"]
    fn original_frame_handler4();
    #[link_name = "__NLG_Dispatch2"]
    fn original_nlg_dispatch2();
    #[link_name = "__NLG_Return2"]
    fn original_nlg_return2();
}

#[cfg(not(test))]
#[link(name = "api-ms-win-core-libraryloader-l1-2-0", kind = "raw-dylib")]
extern "system" {
    fn GetModuleHandleW(name: *const u16) -> *mut c_void;
}

// The exports: build.rs exports each under the original's name (`/EXPORT:ffxQuery=truekeys_ffx_query`),
// since the import thunks already carry those names. Arguments and results pass through untouched.
#[cfg(all(any(feature = "standin", feature = "pengvin"), not(test)))]
macro_rules! forward {
    ($export:ident, $original:ident) => {
        #[no_mangle]
        #[unsafe(naked)]
        pub unsafe extern "C" fn $export() {
            core::arch::naked_asm!("jmp {}", sym $original);
        }
    };
}
#[cfg(all(feature = "standin", not(test)))]
mod exports {
    use super::*;
    forward!(truekeys_ffx_configure, original_configure);
    forward!(truekeys_ffx_create_context, original_create_context);
    forward!(truekeys_ffx_destroy_context, original_destroy_context);
    forward!(truekeys_ffx_dispatch, original_dispatch);
    forward!(truekeys_ffx_query, original_query);
}
#[cfg(all(feature = "pengvin", not(test)))]
mod exports {
    use super::*;
    forward!(truekeys_frame_handler4, original_frame_handler4);
    forward!(truekeys_nlg_dispatch2, original_nlg_dispatch2);
    forward!(truekeys_nlg_return2, original_nlg_return2);
}

/// Whether this copy is the one to start truekeys: the PengVIn build on PengVIn, the other one
/// elsewhere (and on PengVIn when it is the only one there). Under `asi`, yield if the FidelityFX
/// stand-in DLL or any earlier-loaded module in PEB load order is already a truekeys DLL
/// (avoiding double-start on classic hosts, renamed hosted stand-ins like LMB 0.8.x, or duplicate
/// ASI copies in `mods\` and `plugins\`).
#[cfg(not(test))]
unsafe fn ours_to_start(own_module: usize) -> bool {
    #[cfg(feature = "asi")]
    {
        return !is_truekeys(GetModuleHandleW(STANDIN_SLOT.as_ptr()) as usize)
            && !truekeys_host::win::has_earlier_module(own_module, |m| is_truekeys(m));
    }
    #[cfg(not(feature = "asi"))]
    {
        let _ = own_module;
        let native = truekeys_host::native::detect();
        if cfg!(feature = "pengvin") {
            return native;
        }
        !native || !is_truekeys(GetModuleHandleW(PENGVIN_SLOT.as_ptr()) as usize)
    }
}

#[cfg(all(feature = "asi", not(test)))]
const STANDIN_SLOT: [u16; 31] = {
    let name = b"amd_fidelityfx_loader_xbox.dll\0";
    let mut wide = [0u16; 31];
    let mut i = 0;
    while i < name.len() {
        wide[i] = name[i] as u16;
        i += 1;
    }
    wide
};

#[cfg(all(not(feature = "asi"), not(test)))]
const PENGVIN_SLOT: [u16; 19] = {
    let name = b"vcruntime140_1.dll\0";
    let mut wide = [0u16; 19];
    let mut i = 0;
    while i < name.len() {
        wide[i] = name[i] as u16;
        i += 1;
    }
    wide
};

/// Maximum `e_lfanew` that keeps all 264 bytes of `IMAGE_NT_HEADERS64` inside the first 4 KiB page.
const MAX_LFANEW: usize = 0x1000 - 0x108;
/// Minimum `SizeOfOptionalHeader` covering through `DataDirectory[1]` and adjacent PE32+ fields.
const MIN_OPTIONAL_HEADER: usize = 0x98;

/// Validates that `base` starts with a PE32+ header whose `e_lfanew` falls within `0x40..=MAX_LFANEW`
/// (keeping all 264 bytes of `IMAGE_NT_HEADERS64` inside the first 4 KiB page) and whose
/// `SizeOfOptionalHeader >= 0x98`, returning the NT header address.
unsafe fn pe32_plus_nt(base: usize) -> Option<usize> {
    if base == 0 || (base as *const u16).read_unaligned() != 0x5A4D {
        return None;
    }
    let e_lfanew = ((base + 0x3C) as *const u32).read_unaligned() as usize;
    if !(0x40..=MAX_LFANEW).contains(&e_lfanew) {
        return None;
    }
    let nt = base.checked_add(e_lfanew)?;
    if (nt as *const u32).read_unaligned() != 0x0000_4550
        || (((nt + 0x14) as *const u16).read_unaligned() as usize) < MIN_OPTIONAL_HEADER
        || ((nt + 0x18) as *const u16).read_unaligned() != 0x020B
    {
        return None;
    }
    Some(nt)
}

/// Whether the mapped DLL at `base` is truekeys' (its entry point's export).
#[cfg(not(test))]
unsafe fn is_truekeys(base: usize) -> bool {
    let Some(nt) = pe32_plus_nt(base) else {
        return false;
    };
    let size = ((nt + 0x18 + 56) as *const u32).read_unaligned() as usize;
    let min_headers = (nt - base).saturating_add(0x18 + 0x70 + 16);
    if size < min_headers {
        return false;
    }
    truekeys_host::win::exported(base, "truekeys_dll_main") != 0
}

/// Whether the image at `base` is the supported build (its mapped PE32+ header).
unsafe fn supported_for_mode(base: usize, is_asi: bool) -> bool {
    let Some(nt) = pe32_plus_nt(base) else {
        return false;
    };
    let stamp = ((nt + 8) as *const u32).read_unaligned();
    let size = ((nt + 0x18 + 56) as *const u32).read_unaligned();
    stamp == BUILD_TIME_STAMP
        && if is_asi {
            size >= BUILD_IMAGE_SIZE
        } else {
            size == BUILD_IMAGE_SIZE
        }
}

unsafe fn supported(base: usize) -> bool {
    supported_for_mode(base, cfg!(feature = "asi"))
}

/// Locates the mapped supported game image: fast path via `GetModuleHandleW(NULL)` (all native
/// hosts and classic stand-in / PengVIn), with PEB module list and `VirtualQuery` fallbacks under
/// `asi` for hosted runners (e.g. LMB 0.8.x mapping the game as `larp-image-*.dll` or manually).
#[cfg(not(test))]
unsafe fn find_game_image() -> usize {
    let base = GetModuleHandleW(core::ptr::null()) as usize;
    if base != 0 && supported(base) {
        return base;
    }
    #[cfg(feature = "asi")]
    {
        let peb = truekeys_host::win::find_loaded_module(|m| supported(m));
        if peb != 0 {
            return peb;
        }
        truekeys_host::win::find_mapped_image(|m| supported(m))
    }
    #[cfg(not(feature = "asi"))]
    {
        0
    }
}

/// Chooses `TRUEKEYS_IMPORT_DIR` for the mapped supported game image at `base`: only expanded
/// native images (`SizeOfImage > BUILD_IMAGE_SIZE`) under `asi` whose PE header `DataDirectory[1]`
/// points to a committed, readable, non-empty import table at a different RVA clear the saved
/// directory (`[0, 0]`). Every other case keeps `BUILD_IMPORT_DIR` (including LMB 0.8.x where
/// `DataDirectory[1]` points to a 20-byte all-zero terminator while the original `BUILD_IMPORT_DIR`
/// retains bound imports).
unsafe fn choose_import_dir_for_mode(
    base: usize,
    is_asi: bool,
    is_readable: impl Fn(usize, usize) -> bool,
) -> [u32; 2] {
    if !is_asi {
        return BUILD_IMPORT_DIR;
    }
    let Some(nt) = pe32_plus_nt(base) else {
        return BUILD_IMPORT_DIR;
    };
    let size = ((nt + 0x18 + 56) as *const u32).read_unaligned();
    if size <= BUILD_IMAGE_SIZE {
        return BUILD_IMPORT_DIR;
    }
    let header_imp_rva = ((nt + 0x18 + 0x70 + 8) as *const u32).read_unaligned();
    let header_imp_size = ((nt + 0x18 + 0x70 + 12) as *const u32).read_unaligned();
    let header_has_imports = header_imp_rva != 0
        && header_imp_size >= 20
        && (header_imp_rva as usize).saturating_add(20) <= size as usize
        && base
            .checked_add(header_imp_rva as usize)
            .is_some_and(|imp_at| {
                is_readable(imp_at, 20) && ((imp_at + 12) as *const u32).read_unaligned() != 0
            });
    if header_has_imports && header_imp_rva != BUILD_IMPORT_DIR[0] {
        [0, 0]
    } else {
        BUILD_IMPORT_DIR
    }
}

unsafe fn choose_import_dir(base: usize) -> [u32; 2] {
    choose_import_dir_for_mode(base, cfg!(feature = "asi"), |at, len| {
        truekeys_host::win::is_readable_range(at, len)
    })
}

/// Whether the image already carries truekeys (an exe the old patcher wrote: a `.tkeys` section).
/// Then that copy runs and this one only forwards; two would hook the same code.
unsafe fn patched_with_readable(base: usize, is_readable: impl Fn(usize, usize) -> bool) -> bool {
    let Some(nt) = pe32_plus_nt(base) else {
        return false;
    };
    let size = ((nt + 0x18 + 56) as *const u32).read_unaligned() as usize;
    if size < 0x1000 {
        return false;
    }
    let headers = (((nt + 0x18 + 60) as *const u32).read_unaligned() as usize).clamp(0x1000, size);
    let count = ((nt + 6) as *const u16).read_unaligned() as usize;
    let optional = ((nt + 0x14) as *const u16).read_unaligned() as usize;
    let first_off = (nt - base).saturating_add(0x18).saturating_add(optional);
    for i in 0..count.min(96) {
        let sec_off = first_off.saturating_add(40 * i);
        let sec_end = sec_off.saturating_add(40);
        if sec_end > headers {
            return false;
        }
        let Some(sec_at) = base.checked_add(sec_off) else {
            return false;
        };
        if sec_end > 0x1000 && !is_readable(sec_at, 40) {
            return false;
        }
        if core::slice::from_raw_parts(sec_at as *const u8, 8).starts_with(b".tkeys") {
            return true;
        }
    }
    false
}

#[cfg(not(test))]
unsafe fn patched(base: usize) -> bool {
    patched_with_readable(base, |at, len| truekeys_host::win::is_readable_range(at, len))
}

/// The DLL's entry point (build.rs: `/ENTRY`). On process attach: the game's image is mapped and
/// its imports bound, its entry point not run yet; start truekeys on it, as the patched exe's
/// entry stub does. Another build: only the forwarding.
#[cfg(not(test))]
#[no_mangle]
pub extern "system" fn truekeys_dll_main(module: *mut c_void, reason: u32, _reserved: *mut c_void) -> i32 {
    const DLL_PROCESS_ATTACH: u32 = 1;
    if reason == DLL_PROCESS_ATTACH {
        let own = module as usize;
        // SAFETY: `own` is this DLL's HMODULE; `find_game_image` only returns a mapped supported image.
        if unsafe { ours_to_start(own) } {
            let base = unsafe { find_game_image() };
            if base != 0 && unsafe { !patched(base) } {
                let import_dir = unsafe { choose_import_dir(base) };
                // SAFETY: written once, before truekeys_start reads it, on the loading thread.
                unsafe { core::ptr::write_volatile(&raw mut TRUEKEYS_IMPORT_DIR, import_dir) };
                truekeys_start(base);
            }
        }
    }
    1
}

#[cfg(test)]
mod tests {
    use super::{
        choose_import_dir, choose_import_dir_for_mode, patched_with_readable, supported,
        supported_for_mode, BUILD_IMAGE_SIZE, BUILD_IMPORT_DIR, BUILD_TIME_STAMP, MAX_LFANEW,
    };
    use alloc::vec;
    use alloc::vec::Vec;

    fn write_u16(buf: &mut [u8], off: usize, v: u16) {
        buf[off..off + 2].copy_from_slice(&v.to_le_bytes());
    }
    fn write_u32(buf: &mut [u8], off: usize, v: u32) {
        buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
    }
    fn write_u64(buf: &mut [u8], off: usize, v: u64) {
        buf[off..off + 8].copy_from_slice(&v.to_le_bytes());
    }

    fn write_pe_header(
        buf: &mut [u8],
        nt: usize,
        magic: u16,
        stamp: u32,
        size_of_image: u32,
        imp_rva: u32,
        imp_size: u32,
    ) {
        write_u16(buf, 0, 0x5A4D); // MZ
        write_u32(buf, 0x3C, nt as u32);
        write_u32(buf, nt, 0x0000_4550); // PE\0\0
        write_u32(buf, nt + 8, stamp);
        write_u16(buf, nt + 0x14, 0xF0); // SizeOfOptionalHeader (PE32+)
        write_u16(buf, nt + 0x18, magic);
        write_u32(buf, nt + 0x18 + 56, size_of_image);
        write_u32(buf, nt + 0x18 + 60, 0x1000); // SizeOfHeaders
        write_u32(buf, nt + 0x18 + 0x70 + 8, imp_rva);
        write_u32(buf, nt + 0x18 + 0x70 + 12, imp_size);
    }

    fn write_desc(buf: &mut [u8], off: usize, lookup: u32, dll_name: u32, iat: u32) {
        write_u32(buf, off, lookup);
        write_u32(buf, off + 12, dll_name);
        write_u32(buf, off + 16, iat);
    }

    fn write_import_by_name(buf: &mut [u8], off: usize, name: &str) {
        write_u16(buf, off, 0);
        buf[off + 2..off + 2 + name.len()].copy_from_slice(name.as_bytes());
        buf[off + 2 + name.len()] = 0;
    }

    #[test]
    fn lmb_081_preprocessed_pe_keeps_build_import_dir_and_resolves_bound_imports() {
        const LMB_EMPTY_IMP_RVA: u32 = 0x0679_2004;
        const LMB_EMPTY_IMP_SIZE: u32 = 0x14;
        const BOUND_ADDR: usize = 0x7FFA_1234_5678;

        let mut pe: Vec<u8> = vec![0u8; BUILD_IMAGE_SIZE as usize];
        write_pe_header(
            &mut pe,
            0x80,
            0x020B,
            BUILD_TIME_STAMP,
            BUILD_IMAGE_SIZE,
            LMB_EMPTY_IMP_RVA,
            LMB_EMPTY_IMP_SIZE,
        );
        // LMB 0.8.1 leaves DataDirectory[1] pointing at an all-zero 20-byte terminator while the
        // original BUILD_IMPORT_DIR still holds bound descriptors.
        let orig_dir = BUILD_IMPORT_DIR[0] as usize;
        write_desc(&mut pe, orig_dir, 0x1000, 0x1200, 0x1100);
        write_u64(&mut pe, 0x1000, 0x1300);
        write_u64(&mut pe, 0x1100, BOUND_ADDR as u64);
        write_import_by_name(&mut pe, 0x1300, "GetTickCount64");

        let base = pe.as_ptr() as usize;
        // SAFETY: `pe` is a valid PE32+ image buffer of `BUILD_IMAGE_SIZE` bytes.
        unsafe {
            assert!(supported_for_mode(base, true));
            assert!(supported(base));
            let chosen = choose_import_dir_for_mode(base, true, |_, _| true);
            assert_eq!(chosen, BUILD_IMPORT_DIR);
            assert_eq!(choose_import_dir(base), BUILD_IMPORT_DIR);
            // Regression guard: `[0, 0]` would fail to resolve because the header points to zeros.
            assert_eq!(truekeys_host::win::imported_with_saved(base, (0, 0), "GetTickCount64"), 0);
            assert_eq!(
                truekeys_host::win::imported_with_saved(base, (chosen[0], chosen[1]), "GetTickCount64"),
                BOUND_ADDR
            );
        }
    }

    #[test]
    fn expanded_native_image_clears_saved_dir_only_when_header_imports_non_empty() {
        const EXPANDED_SIZE: u32 = BUILD_IMAGE_SIZE + 0x1000;
        const NEW_IMP_RVA: u32 = 0x2000;
        const BOUND_ADDR: usize = 0x7FFA_9988_7766;

        let mut pe: Vec<u8> = vec![0u8; EXPANDED_SIZE as usize];
        write_pe_header(
            &mut pe,
            0x80,
            0x020B,
            BUILD_TIME_STAMP,
            EXPANDED_SIZE,
            NEW_IMP_RVA,
            40,
        );
        // Non-empty header import table at NEW_IMP_RVA (!= BUILD_IMPORT_DIR[0]).
        write_desc(&mut pe, NEW_IMP_RVA as usize, 0x2100, 0x2200, 0x2180);
        write_u64(&mut pe, 0x2100, 0x2300);
        write_u64(&mut pe, 0x2180, BOUND_ADDR as u64);
        write_import_by_name(&mut pe, 0x2300, "GetTickCount64");

        let base = pe.as_ptr() as usize;
        // SAFETY: `pe` is a valid PE32+ image buffer of `EXPANDED_SIZE` bytes.
        unsafe {
            assert!(supported_for_mode(base, true));
            assert!(!supported_for_mode(base, false));
            // ASI mode switches to header imports `[0, 0]` for expanded native images.
            assert_eq!(choose_import_dir_for_mode(base, true, |_, _| true), [0, 0]);
            assert_eq!(
                choose_import_dir(base),
                if cfg!(feature = "asi") { [0, 0] } else { BUILD_IMPORT_DIR }
            );
            assert_eq!(
                truekeys_host::win::imported_with_saved(base, (0, 0), "GetTickCount64"),
                BOUND_ADDR
            );
            // Non-ASI mode always keeps BUILD_IMPORT_DIR.
            assert_eq!(choose_import_dir_for_mode(base, false, |_, _| true), BUILD_IMPORT_DIR);
        }

        // Now zero out the first descriptor's Name RVA (empty terminator): must retain BUILD_IMPORT_DIR.
        write_u32(&mut pe, NEW_IMP_RVA as usize + 12, 0);
        let base = pe.as_ptr() as usize;
        // SAFETY: `pe` remains valid.
        unsafe {
            assert_eq!(choose_import_dir_for_mode(base, true, |_, _| true), BUILD_IMPORT_DIR);
        }

        // Restore non-zero Name RVA, but shrink header_imp_size below 20 bytes: must retain BUILD_IMPORT_DIR.
        write_u32(&mut pe, NEW_IMP_RVA as usize + 12, 0x2200);
        write_u32(&mut pe, 0x80 + 0x18 + 0x70 + 12, 16);
        let base = pe.as_ptr() as usize;
        // SAFETY: `pe` remains valid.
        unsafe {
            assert_eq!(choose_import_dir_for_mode(base, true, |_, _| true), BUILD_IMPORT_DIR);
        }

        // Unreadable header import RVA on a 4 KiB-only backing buffer must NEVER be dereferenced
        // and must safely return BUILD_IMPORT_DIR when `is_readable` returns `false`.
        let mut header_only = vec![0u8; 0x1000];
        write_pe_header(
            &mut header_only,
            0x80,
            0x020B,
            BUILD_TIME_STAMP,
            EXPANDED_SIZE,
            0x0500_0000,
            40,
        );
        // SAFETY: `is_readable` returns false, so `base + 0x0500_0000` is never dereferenced.
        unsafe {
            assert_eq!(
                choose_import_dir_for_mode(header_only.as_ptr() as usize, true, |_, _| false),
                BUILD_IMPORT_DIR
            );
        }
    }

    #[test]
    fn supported_rejects_malformed_e_lfanew_and_non_pe32_plus() {
        // Null base.
        // SAFETY: null is handled without dereference.
        assert!(!unsafe { supported_for_mode(0, true) });

        // Strict single-page 4 KiB buffer: every valid read must stay within `[0, 0x1000)`.
        let mut pe = vec![0u8; 0x1000];
        write_pe_header(&mut pe, 0x80, 0x020B, BUILD_TIME_STAMP, BUILD_IMAGE_SIZE, 0, 0);
        write_u16(&mut pe, 0, 0x0000);
        // SAFETY: `pe` is readable.
        assert!(!unsafe { supported_for_mode(pe.as_ptr() as usize, true) });

        // Maliciously huge e_lfanew (> MAX_LFANEW) must be rejected without dereferencing OOB.
        write_pe_header(&mut pe, 0x80, 0x020B, BUILD_TIME_STAMP, BUILD_IMAGE_SIZE, 0, 0);
        write_u32(&mut pe, 0x3C, 0xFFFF_FFF0);
        assert!(!unsafe { supported_for_mode(pe.as_ptr() as usize, true) });

        // e_lfanew below 0x40.
        write_u32(&mut pe, 0x3C, 0x20);
        assert!(!unsafe { supported_for_mode(pe.as_ptr() as usize, true) });

        // Cross-page e_lfanew values (0x0EF9, 0x0FC0, 0x1000) must all be rejected safely.
        for bad_lfanew in [MAX_LFANEW + 1, 0x0FC0, 0x1000] {
            write_u32(&mut pe, 0x3C, bad_lfanew as u32);
            assert!(!unsafe { supported_for_mode(pe.as_ptr() as usize, true) });
        }

        // SizeOfOptionalHeader below 0x98 rejected.
        write_pe_header(&mut pe, 0x80, 0x020B, BUILD_TIME_STAMP, BUILD_IMAGE_SIZE, 0, 0);
        write_u16(&mut pe, 0x80 + 0x14, 0x90);
        assert!(!unsafe { supported_for_mode(pe.as_ptr() as usize, true) });

        // Corrupt NT signature.
        write_pe_header(&mut pe, 0x80, 0x020B, BUILD_TIME_STAMP, BUILD_IMAGE_SIZE, 0, 0);
        write_u32(&mut pe, 0x80, 0x0000_454E); // NE\0\0
        assert!(!unsafe { supported_for_mode(pe.as_ptr() as usize, true) });

        // PE32 (0x010B) instead of PE32+ (0x020B).
        write_pe_header(&mut pe, 0x80, 0x010B, BUILD_TIME_STAMP, BUILD_IMAGE_SIZE, 0, 0);
        assert!(!unsafe { supported_for_mode(pe.as_ptr() as usize, true) });

        // Wrong TimeDateStamp.
        write_pe_header(&mut pe, 0x80, 0x020B, BUILD_TIME_STAMP ^ 1, BUILD_IMAGE_SIZE, 0, 0);
        assert!(!unsafe { supported_for_mode(pe.as_ptr() as usize, true) });

        // Valid PE32+ at exact single-page upper boundary e_lfanew = 0x0EF8 succeeds.
        pe.fill(0);
        write_pe_header(&mut pe, MAX_LFANEW, 0x020B, BUILD_TIME_STAMP, BUILD_IMAGE_SIZE, 0, 0);
        assert!(unsafe { supported_for_mode(pe.as_ptr() as usize, true) });
    }

    #[test]
    fn patched_respects_size_of_headers_and_cross_page_readability() {
        let mut pe = vec![0u8; 0x1000];
        write_pe_header(&mut pe, 0x80, 0x020B, BUILD_TIME_STAMP, BUILD_IMAGE_SIZE, 0, 0);
        // 1 section at 0x80 + 0x18 + 0xF0 = 0x188 named ".tkeys"
        write_u16(&mut pe, 0x80 + 6, 1);
        pe[0x188..0x18E].copy_from_slice(b".tkeys");
        // SAFETY: `pe` is a valid 4 KiB buffer.
        assert!(unsafe { patched_with_readable(pe.as_ptr() as usize, |_, _| false) });

        // Huge NumberOfSections on a 4 KiB header with SizeOfHeaders = 0x1000 stops cleanly at 0x1000.
        pe[0x188..0x18E].fill(0);
        write_u16(&mut pe, 0x80 + 6, 96);
        assert!(!unsafe { patched_with_readable(pe.as_ptr() as usize, |_, _| true) });

        // SizeOfHeaders = 0x2000 claims sections past page 0, but `is_readable` returns false ->
        // must stop before reading past 0x1000 without faulting.
        write_u32(&mut pe, 0x80 + 0x18 + 60, 0x2000);
        assert!(!unsafe { patched_with_readable(pe.as_ptr() as usize, |_, _| false) });
    }

    #[test]
    fn load_order_dedup_allows_first_truekeys_and_yields_later_copies() {
        const HOST: usize = 0x1000_0000;
        const STANDIN_COPY: usize = 0x2000_0000;
        const ASI_1: usize = 0x3000_0000;
        const ASI_2: usize = 0x4000_0000;
        const MANUAL_ASI: usize = 0x5000_0000;

        let modules = [HOST, STANDIN_COPY, ASI_1, ASI_2];
        let is_tk = |m: usize| matches!(m, STANDIN_COPY | ASI_1 | ASI_2);

        // First truekeys module in load order has no earlier truekeys -> allowed to start.
        assert!(!truekeys_host::win::has_earlier_in_order(modules, STANDIN_COPY, is_tk));
        // Every subsequent truekeys copy sees STANDIN_COPY before itself -> must yield.
        assert!(truekeys_host::win::has_earlier_in_order(modules, ASI_1, is_tk));
        assert!(truekeys_host::win::has_earlier_in_order(modules, ASI_2, is_tk));
        // A manually mapped copy absent from PEB also yields when an earlier truekeys is present.
        assert!(truekeys_host::win::has_earlier_in_order(modules, MANUAL_ASI, is_tk));

        // Without standin, the first ASI starts and the second yields.
        let asi_only = [HOST, ASI_1, ASI_2];
        assert!(!truekeys_host::win::has_earlier_in_order(asi_only, ASI_1, is_tk));
        assert!(truekeys_host::win::has_earlier_in_order(asi_only, ASI_2, is_tk));

        // A manually mapped copy when no other truekeys is in PEB is allowed to start.
        assert!(!truekeys_host::win::has_earlier_in_order([HOST], MANUAL_ASI, is_tk));
    }
}
