//! Windows functions, found at run time (the runtime has no import table of its own):
//! - the game's own imports, read from its import table (bound by the loader before the entry
//!   runs). Under a host these may be the host's versions: `GetModuleFileNameW` there names
//!   the game, not the host's exe.
//! - functions the game doesn't import (`VirtualProtect`, ...), from the loaded system modules,
//!   found through the PEB's module list and their export tables;
//! - on a native host (PengVIn: no module list), through the game's imported `GetProcAddress`
//!   instead ([`crate::native`]).
//!
//! Layouts from Microsoft's PE format and PEB / LDR documentation.

use core::sync::atomic::{AtomicUsize, Ordering};

/// One function: its name and the address found for it (0 = not found).
pub struct Func {
    pub name: &'static str,
    addr: AtomicUsize,
}

impl Func {
    const fn new(name: &'static str) -> Self {
        Func { name, addr: AtomicUsize::new(0) }
    }
    pub fn get(&self) -> usize {
        self.addr.load(Ordering::Relaxed)
    }
}

// Files: the system's own (kernel32 / kernelbase), else the game's imports. A host's versions may
// answer with console paths or not write at all (community larp 1.2.1: no log, settings unread).
pub static CREATE_FILE_W: Func = Func::new("CreateFileW");
pub static WRITE_FILE: Func = Func::new("WriteFile");
pub static READ_FILE: Func = Func::new("ReadFile");
pub static CLOSE_HANDLE: Func = Func::new("CloseHandle");
pub static GET_FILE_SIZE_EX: Func = Func::new("GetFileSizeEx");
pub static GET_FILE_ATTRIBUTES_EX_W: Func = Func::new("GetFileAttributesExW");
// From the game's imports.
pub static GET_MODULE_FILE_NAME_W: Func = Func::new("GetModuleFileNameW");
pub static GET_TICK_COUNT64: Func = Func::new("GetTickCount64");
pub static QUERY_PERFORMANCE_COUNTER: Func = Func::new("QueryPerformanceCounter");
pub static QUERY_PERFORMANCE_FREQUENCY: Func = Func::new("QueryPerformanceFrequency");
pub static GET_CURRENT_THREAD_ID: Func = Func::new("GetCurrentThreadId");
pub static GET_CURRENT_PROCESS: Func = Func::new("GetCurrentProcess");
pub static VIRTUAL_ALLOC: Func = Func::new("VirtualAlloc");
pub static OUTPUT_DEBUG_STRING_A: Func = Func::new("OutputDebugStringA");
// From the system modules.
pub static VIRTUAL_PROTECT: Func = Func::new("VirtualProtect");
pub static VIRTUAL_QUERY: Func = Func::new("VirtualQuery");
pub static FLUSH_INSTRUCTION_CACHE: Func = Func::new("FlushInstructionCache");
pub static GET_PROCESS_HEAP: Func = Func::new("GetProcessHeap");
pub static HEAP_ALLOC: Func = Func::new("HeapAlloc");
pub static HEAP_FREE: Func = Func::new("HeapFree");
pub static HEAP_REALLOC: Func = Func::new("HeapReAlloc");

static FILES: [&Func; 6] = [&CREATE_FILE_W, &WRITE_FILE, &READ_FILE, &CLOSE_HANDLE, &GET_FILE_SIZE_EX, &GET_FILE_ATTRIBUTES_EX_W];
/// The game's imported versions of [`FILES`] (for [`use_game_files`]).
static GAME_FILES: [AtomicUsize; 6] = [const { AtomicUsize::new(0) }; 6];
static FROM_GAME: [&Func; 8] = [
    &GET_MODULE_FILE_NAME_W,
    &GET_TICK_COUNT64,
    &QUERY_PERFORMANCE_COUNTER,
    &QUERY_PERFORMANCE_FREQUENCY,
    &GET_CURRENT_THREAD_ID,
    &GET_CURRENT_PROCESS,
    &VIRTUAL_ALLOC,
    &OUTPUT_DEBUG_STRING_A,
];
static FROM_SYSTEM: [&Func; 7] = [&VIRTUAL_PROTECT, &VIRTUAL_QUERY, &FLUSH_INSTRUCTION_CACHE, &GET_PROCESS_HEAP, &HEAP_ALLOC, &HEAP_FREE, &HEAP_REALLOC];
/// System modules searched, in order (kernelbase holds the real code; kernel32 may forward).
const SYSTEM_MODULES: [&str; 3] = ["kernelbase.dll", "kernel32.dll", "ntdll.dll"];

/// A system function looked up on first use and kept (user32 may load after start-up, so a miss
/// is retried on later calls; a native host's answer is kept either way).
pub struct Lazy {
    module: &'static str,
    name: &'static str,
    addr: AtomicUsize,
}

impl Lazy {
    pub const fn new(module: &'static str, name: &'static str) -> Self {
        Lazy { module, name, addr: AtomicUsize::new(0) }
    }
    pub fn get(&self) -> usize {
        const NONE: usize = usize::MAX;
        let a = self.addr.load(Ordering::Relaxed);
        if a != 0 {
            return if a == NONE { 0 } else { a };
        }
        if crate::native::on() {
            let a = crate::native::function(self.module, self.name);
            self.addr.store(if a == 0 { NONE } else { a }, Ordering::Relaxed);
            return a;
        }
        // SAFETY: walks the loader's module list and a loaded module's export table.
        let a = unsafe {
            let b = module(self.module);
            if b == 0 { 0 } else { exported(b, self.name) }
        };
        let a = if a == 0 && self.module == "kernel32.dll" {
            // SAFETY: as above.
            unsafe {
                let b = module("kernelbase.dll");
                if b == 0 { 0 } else { exported(b, self.name) }
            }
        } else {
            a
        };
        self.addr.store(a, Ordering::Relaxed);
        a
    }
}

unsafe fn rd<T: Copy>(at: usize) -> T {
    (at as *const T).read_unaligned()
}

unsafe fn cstr_eq(at: usize, name: &str) -> bool {
    let b = name.as_bytes();
    for (i, &c) in b.iter().enumerate() {
        if rd::<u8>(at + i) != c {
            return false;
        }
    }
    rd::<u8>(at + b.len()) == 0
}

/// The optional header's data directory `index`: (rva, size).
unsafe fn data_dir(base: usize, index: usize) -> (usize, usize) {
    let nt = base + rd::<u32>(base + 0x3C) as usize;
    let dir = nt + 0x18 + 0x70 + 8 * index;
    (rd::<u32>(dir) as usize, rd::<u32>(dir + 4) as usize)
}

/// The game's import directory (rva, size) as the original exe had it (truekeys-patch records it in
/// the runtime): a host may point the mapped image's header at an empty table and bind the imports
/// itself, and the descriptors are still where the original header said.
static IMPORT_DIR: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];

/// Maximum `e_lfanew` that keeps all 264 bytes of `IMAGE_NT_HEADERS64` inside the first 4 KiB page.
const MAX_LFANEW: usize = 0x1000 - 0x108;
/// Minimum `SizeOfOptionalHeader` covering through `DataDirectory[1]` and adjacent PE32+ fields.
const MIN_OPTIONAL_HEADER: usize = 0x98;

/// The mapped PE32+ image's `SizeOfImage`, after verifying DOS/NT header offsets and signatures;
/// 0 if the header is invalid or truncated.
unsafe fn image_size(base: usize) -> usize {
    if base == 0 || rd::<u16>(base) != 0x5A4D {
        return 0;
    }
    let e_lfanew = rd::<u32>(base + 0x3C) as usize;
    if !(0x40..=MAX_LFANEW).contains(&e_lfanew) {
        return 0;
    }
    let nt = base + e_lfanew;
    if rd::<u32>(nt) != 0x0000_4550
        || (rd::<u16>(nt + 0x14) as usize) < MIN_OPTIONAL_HEADER
        || rd::<u16>(nt + 0x18) != 0x020B
    {
        return 0;
    }
    let size = rd::<u32>(nt + 0x18 + 56) as usize;
    let min_headers = e_lfanew.saturating_add(0x18 + 0x70 + 16);
    if size < min_headers {
        return 0;
    }
    size
}

/// The mapped image header's import directory (rva, size).
unsafe fn header_import_dir(base: usize) -> (u32, u32) {
    if image_size(base) == 0 {
        return (0, 0);
    }
    let (rva, size) = data_dir(base, 1);
    (rva as u32, size as u32)
}

/// The bound address of `name` in the import directory `(rva, size)` of the image at `base`.
unsafe fn imported_from_dir(base: usize, rva: u32, size: u32, name: &str) -> usize {
    let img_size = image_size(base);
    if rva == 0 || size < 20 || img_size == 0 {
        return 0;
    }
    let mut offset = 0usize;
    while offset.saturating_add(20) <= size as usize
        && (rva as usize).saturating_add(offset).saturating_add(20) <= img_size
    {
        let Some(desc) = base.checked_add((rva as usize).saturating_add(offset)) else {
            return 0;
        };
        if !is_readable_range(desc, 20) {
            return 0;
        }
        let (lookup, dll_name, iat) = (rd::<u32>(desc), rd::<u32>(desc + 12), rd::<u32>(desc + 16));
        if dll_name == 0 {
            return 0;
        }
        // Never treat a bound IAT as an ILT (lookup == 0): reading bound pointers as RVAs faults.
        if lookup == 0 || iat == 0 {
            offset += 20;
            continue;
        }
        let mut i = 0usize;
        loop {
            let slot_off = 8usize.saturating_mul(i);
            let lookup_rva = (lookup as usize).saturating_add(slot_off);
            let iat_rva = (iat as usize).saturating_add(slot_off);
            if lookup_rva.saturating_add(8) > img_size || iat_rva.saturating_add(8) > img_size {
                break;
            }
            let (Some(lookup_at), Some(iat_at)) =
                (base.checked_add(lookup_rva), base.checked_add(iat_rva))
            else {
                break;
            };
            if !is_readable_range(lookup_at, 8) || !is_readable_range(iat_at, 8) {
                break;
            }
            let entry = rd::<u64>(lookup_at);
            if entry == 0 {
                break;
            }
            // By-name import in PE32+: high 33 bits must be zero (not ordinal / not a bound pointer).
            if entry >> 31 == 0 {
                let name_rva = (entry as usize & 0x7FFF_FFFF).saturating_add(2);
                let name_len = name.len().saturating_add(1);
                if name_rva.saturating_add(name_len) <= img_size
                    && base
                        .checked_add(name_rva)
                        .is_some_and(|at| is_readable_range(at, name_len) && cstr_eq(at, name))
                {
                    let addr = rd::<usize>(iat_at);
                    // Exclude unbound IAT slots where the IAT still holds the ILT RVA entry.
                    if addr != 0 && addr as u64 != entry {
                        return addr;
                    }
                }
            }
            i += 1;
        }
        offset += 20;
    }
    0
}

pub unsafe fn imported_with_saved(base: usize, saved: (u32, u32), name: &str) -> usize {
    if saved != (0, 0) {
        let a = imported_from_dir(base, saved.0, saved.1, name);
        if a != 0 {
            return a;
        }
        let hdr = header_import_dir(base);
        if hdr.0 != 0 && hdr.1 != 0 && hdr != saved {
            return imported_from_dir(base, hdr.0, hdr.1, name);
        }
        return 0;
    }
    let hdr = header_import_dir(base);
    imported_from_dir(base, hdr.0, hdr.1, name)
}

/// The bound address of `name` in the import address table of the image at `base`.
unsafe fn imported(base: usize, name: &str) -> usize {
    let saved = (IMPORT_DIR[0].load(Ordering::Relaxed) as u32, IMPORT_DIR[1].load(Ordering::Relaxed) as u32);
    imported_with_saved(base, saved, name)
}

/// The base of the loaded module `name` (case-insensitive), from the PEB's load-order list.
pub unsafe fn module(name: &str) -> usize {
    let peb: usize;
    core::arch::asm!("mov {}, gs:[0x60]", out(reg) peb, options(nostack, readonly, preserves_flags));
    if peb == 0 {
        return 0;
    }
    let ldr = rd::<usize>(peb + 0x18);
    if ldr == 0 {
        return 0;
    }
    let head = ldr + 0x10;
    let mut link = rd::<usize>(head);
    let mut guard = 0;
    while link != head && link != 0 && guard < 512 {
        // LDR_DATA_TABLE_ENTRY: InLoadOrderLinks at 0, DllBase at 0x30, BaseDllName at 0x58.
        let dll_base = rd::<usize>(link + 0x30);
        let len = rd::<u16>(link + 0x58) as usize / 2;
        let buf = rd::<usize>(link + 0x60);
        if buf != 0 && len == name.len() {
            let same = name.bytes().enumerate().all(|(i, c)| {
                let w = rd::<u16>(buf + 2 * i);
                w < 0x80 && (w as u8).eq_ignore_ascii_case(&c)
            });
            if same {
                return dll_base;
            }
        }
        link = rd::<usize>(link);
        guard += 1;
    }
    0
}

/// Calls `f` with the full path of every loaded module (load order), up to 512.
pub unsafe fn each_module_path(mut f: impl FnMut(&[u16])) {
    let peb: usize;
    core::arch::asm!("mov {}, gs:[0x60]", out(reg) peb, options(nostack, readonly, preserves_flags));
    if peb == 0 {
        return;
    }
    let ldr = rd::<usize>(peb + 0x18);
    if ldr == 0 {
        return;
    }
    let head = ldr + 0x10;
    let mut link = rd::<usize>(head);
    let mut guard = 0;
    while link != head && link != 0 && guard < 512 {
        // FullDllName (UNICODE_STRING) at 0x48: length in bytes, then the buffer at 0x50.
        let len = rd::<u16>(link + 0x48) as usize / 2;
        let buf = rd::<usize>(link + 0x50);
        if buf != 0 && len != 0 {
            f(core::slice::from_raw_parts(buf as *const u16, len));
        }
        link = rd::<usize>(link);
        guard += 1;
    }
}

/// Zero-allocation iterator over non-zero `DllBase` entries in `PEB->Ldr->InLoadOrderModuleList`
/// (capped at 512 entries to guard against corrupted circular lists). Does not require [`init`].
struct PebModules {
    head: usize,
    link: usize,
    guard: usize,
}

impl PebModules {
    unsafe fn new() -> Self {
        let peb: usize;
        core::arch::asm!("mov {}, gs:[0x60]", out(reg) peb, options(nostack, readonly, preserves_flags));
        if peb == 0 {
            return Self { head: 0, link: 0, guard: 512 };
        }
        let ldr = rd::<usize>(peb + 0x18);
        if ldr == 0 {
            return Self { head: 0, link: 0, guard: 512 };
        }
        let head = ldr + 0x10;
        let link = rd::<usize>(head);
        Self { head, link, guard: 0 }
    }
}

impl Iterator for PebModules {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        while self.link != self.head && self.link != 0 && self.guard < 512 {
            // SAFETY: `self.link` walks `PEB->Ldr->InLoadOrderModuleList` (`DllBase` at +0x30).
            let dll_base = unsafe { rd::<usize>(self.link + 0x30) };
            self.link = unsafe { rd::<usize>(self.link) };
            self.guard += 1;
            if dll_base != 0 {
                return Some(dll_base);
            }
        }
        None
    }
}

/// Pure load-order check shared by [`has_earlier_module`] and unit tests: returns `true` if any
/// non-zero module appearing before `own_base` in `modules` satisfies `pred`. Stops upon reaching
/// `own_base`; if `own_base` is absent (e.g. manually mapped), checks all non-zero entries.
pub fn has_earlier_in_order(
    modules: impl IntoIterator<Item = usize>,
    own_base: usize,
    mut pred: impl FnMut(usize) -> bool,
) -> bool {
    for dll_base in modules {
        if dll_base == 0 {
            continue;
        }
        if own_base != 0 && dll_base == own_base {
            return false;
        }
        if pred(dll_base) {
            return true;
        }
    }
    false
}

/// Walks `PEB->Ldr->InLoadOrderModuleList` (no heap allocation, no [`init`] dependency) and
/// returns the first non-zero `DllBase` for which `pred` returns `true` (0 if none).
pub unsafe fn find_loaded_module(mut pred: impl FnMut(usize) -> bool) -> usize {
    PebModules::new().find(|&dll_base| pred(dll_base)).unwrap_or(0)
}

/// Returns `true` if any non-zero module loaded before `own_base` in
/// `PEB->Ldr->InLoadOrderModuleList` satisfies `pred` (no heap allocation, no [`init`]
/// dependency). Stops upon reaching `own_base`; if `own_base` is absent from the PEB list, checks
/// all loaded modules.
pub unsafe fn has_earlier_module(own_base: usize, pred: impl FnMut(usize) -> bool) -> bool {
    has_earlier_in_order(PebModules::new(), own_base, pred)
}

/// Win64 `MEMORY_BASIC_INFORMATION` (48 bytes).
#[repr(C)]
struct MemoryBasicInformation {
    base_address: usize,
    allocation_base: usize,
    allocation_protect: u32,
    _pad1: u32,
    region_size: usize,
    state: u32,
    protect: u32,
    kind: u32,
    _pad2: u32,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(core::mem::size_of::<MemoryBasicInformation>() == 48);

const USER_ADDR_LIMIT: usize = 0x7FFF_FFFF_0000;
const MEM_COMMIT: u32 = 0x1000;
const MEM_FREE: u32 = 0x10000;
const PAGE_GUARD: u32 = 0x100;
const PAGE_READABLE_MASK: u32 = 0xEE;
const MIN_HEADER_REGION: usize = 0x1000;

type VirtualQueryFn = extern "system" fn(usize, *mut MemoryBasicInformation, usize) -> usize;

static DIRECT_VIRTUAL_QUERY: AtomicUsize = AtomicUsize::new(0);

unsafe fn resolve_virtual_query() -> Option<VirtualQueryFn> {
    let mut addr = DIRECT_VIRTUAL_QUERY.load(Ordering::Relaxed);
    if addr == 0 {
        addr = ["kernelbase.dll", "kernel32.dll"]
            .iter()
            .map(|m| module(m))
            .filter(|&b| b != 0)
            .map(|b| exported(b, "VirtualQuery"))
            .find(|&a| a != 0)
            .unwrap_or(0);
        if addr != 0 {
            DIRECT_VIRTUAL_QUERY.store(addr, Ordering::Relaxed);
        }
    }
    (addr != 0).then(|| core::mem::transmute::<usize, VirtualQueryFn>(addr))
}

/// Checks whether `[addr, addr + len)` is backed by committed, readable, non-guard memory pages
/// without heap allocation or [`init`]. On non-Windows targets or native Linux hosts without a
/// Windows module list (PengVIn), validates only that the range is non-null, non-empty, and does
/// not overflow.
pub unsafe fn is_readable_range(addr: usize, len: usize) -> bool {
    if addr == 0 || len == 0 {
        return false;
    }
    let Some(end) = addr.checked_add(len) else {
        return false;
    };
    #[cfg(not(windows))]
    {
        let _ = end;
        return true;
    }
    #[cfg(windows)]
    {
        if crate::native::detect() {
            return true;
        }
        let Some(query) = resolve_virtual_query() else {
            return false;
        };
        let mbi_size = core::mem::size_of::<MemoryBasicInformation>();
        let mut cur = addr;
        while cur < end {
            let mut mbi: MemoryBasicInformation = core::mem::zeroed();
            if query(cur, &mut mbi, mbi_size) == 0 || mbi.region_size == 0 {
                return false;
            }
            if mbi.state != MEM_COMMIT
                || (mbi.protect & PAGE_GUARD) != 0
                || (mbi.protect & PAGE_READABLE_MASK) == 0
            {
                return false;
            }
            let Some(region_end) = mbi.base_address.checked_add(mbi.region_size) else {
                return false;
            };
            if mbi.base_address > cur || region_end <= cur {
                return false;
            }
            cur = region_end;
        }
        true
    }
}

/// Scans user-mode virtual memory via `VirtualQuery` (resolved directly from `kernelbase.dll` /
/// `kernel32.dll` without requiring [`init`]) for a committed, readable, non-guard image header
/// allocation satisfying `pred(allocation_base)` whose VAD spans `SizeOfImage`. Returns the first
/// matching `allocation_base` or `0` if none is found.
pub unsafe fn find_mapped_image(mut pred: impl FnMut(usize) -> bool) -> usize {
    let Some(query) = resolve_virtual_query() else {
        return 0;
    };
    let mbi_size = core::mem::size_of::<MemoryBasicInformation>();
    let mut addr = 0usize;
    let mut last_alloc = 0usize;
    while addr < USER_ADDR_LIMIT {
        let mut mbi: MemoryBasicInformation = core::mem::zeroed();
        if query(addr, &mut mbi, mbi_size) == 0 || mbi.region_size == 0 {
            break;
        }
        let alloc = mbi.allocation_base;
        if alloc != 0
            && alloc != last_alloc
            && mbi.base_address == alloc
            && mbi.state == MEM_COMMIT
            && (mbi.protect & PAGE_GUARD) == 0
            && (mbi.protect & PAGE_READABLE_MASK) != 0
            && mbi.region_size >= MIN_HEADER_REGION
        {
            last_alloc = alloc;
            if pred(alloc) {
                let img_size = image_size(alloc);
                if img_size >= MIN_HEADER_REGION {
                    if let Some(last) = alloc.checked_add(img_size - 1) {
                        if last < USER_ADDR_LIMIT {
                            let mut end_mbi: MemoryBasicInformation = core::mem::zeroed();
                            if query(last, &mut end_mbi, mbi_size) != 0
                                && end_mbi.allocation_base == alloc
                                && end_mbi.state != MEM_FREE
                            {
                                return alloc;
                            }
                        }
                    }
                }
            }
        }
        let next = mbi.base_address.saturating_add(mbi.region_size);
        if next <= addr {
            break;
        }
        addr = next;
    }
    0
}

/// The address of export `name` of the module at `base`, following forwarders ("ntdll.RtlX":
/// Wine's kernel32 / kernelbase forward the heap functions to ntdll); 0 for none.
pub unsafe fn exported(base: usize, name: &str) -> usize {
    exported_depth(base, name.as_bytes(), 0)
}

unsafe fn exported_depth(base: usize, name: &[u8], depth: u32) -> usize {
    let img_size = image_size(base);
    if img_size == 0 {
        return 0;
    }
    let (rva, size) = data_dir(base, 0);
    if rva == 0 || rva.saturating_add(0x28) > img_size {
        return 0;
    }
    let dir = base + rva;
    let (num_funcs, n, funcs, names, ords) = (
        rd::<u32>(dir + 0x14) as usize,
        rd::<u32>(dir + 0x18) as usize,
        rd::<u32>(dir + 0x1C) as usize,
        rd::<u32>(dir + 0x20) as usize,
        rd::<u32>(dir + 0x24) as usize,
    );
    if num_funcs == 0
        || n == 0
        || funcs == 0
        || names == 0
        || ords == 0
        || funcs.saturating_add(num_funcs.saturating_mul(4)) > img_size
        || names.saturating_add(n.saturating_mul(4)) > img_size
        || ords.saturating_add(n.saturating_mul(2)) > img_size
    {
        return 0;
    }
    for i in 0..n {
        let name_rva = rd::<u32>(base + names + 4 * i) as usize;
        if name_rva != 0
            && name_rva.saturating_add(name.len()) < img_size
            && cstr_bytes_eq(base + name_rva, name)
        {
            let ord = rd::<u16>(base + ords + 2 * i) as usize;
            if ord >= num_funcs {
                return 0;
            }
            let func_slot = funcs.saturating_add(ord.saturating_mul(4));
            if func_slot.saturating_add(4) > img_size {
                return 0;
            }
            let f = rd::<u32>(base + func_slot) as usize;
            if f == 0 || f >= img_size {
                return 0;
            }
            // An address inside the export directory is a forwarder string ("dll.function").
            if f >= rva && f < rva.saturating_add(size) {
                let max_len = (img_size - f).min(128);
                return if depth < 4 { forwarded(base + f, max_len, depth) } else { 0 };
            }
            return base + f;
        }
    }
    0
}

/// Resolves the forwarder string at `at` ("module.function"; by-ordinal forwarders unsupported).
/// Requires a NUL terminator within `max_len` bytes (capped at 128).
unsafe fn forwarded(at: usize, max_len: usize, depth: u32) -> usize {
    let mut s = [0u8; 128];
    let limit = max_len.min(s.len());
    let mut len = 0;
    let mut terminated = false;
    while len < limit {
        let c = rd::<u8>(at + len);
        if c == 0 {
            terminated = true;
            break;
        }
        s[len] = c;
        len += 1;
    }
    if !terminated {
        return 0;
    }
    let s = &s[..len];
    let Some(dot) = s.iter().rposition(|&c| c == b'.') else { return 0 };
    let (dll, func) = (&s[..dot], &s[dot + 1..]);
    if dll.is_empty() || func.is_empty() || func.first() == Some(&b'#') {
        return 0;
    }
    let mut m = [0u8; 132];
    m[..dll.len()].copy_from_slice(dll);
    m[dll.len()..dll.len() + 4].copy_from_slice(b".dll");
    let Ok(mname) = core::str::from_utf8(&m[..dll.len() + 4]) else { return 0 };
    let b = module(mname);
    if b == 0 {
        return 0;
    }
    exported_depth(b, func, depth + 1)
}

unsafe fn cstr_bytes_eq(at: usize, b: &[u8]) -> bool {
    for (i, &c) in b.iter().enumerate() {
        if rd::<u8>(at + i) != c {
            return false;
        }
    }
    rd::<u8>(at + b.len()) == 0
}

/// Finds every function. Safety: `image_base` is the mapped game image with its imports bound;
/// `import_dir` is the original header's import directory (0, 0 = read the mapped header).
pub unsafe fn init(image_base: usize, import_dir: (u32, u32)) {
    IMPORT_DIR[0].store(import_dir.0 as usize, Ordering::Relaxed);
    IMPORT_DIR[1].store(import_dir.1 as usize, Ordering::Relaxed);
    if crate::native::detect() {
        crate::native::init(imported(image_base, "GetModuleHandleW"), imported(image_base, "GetProcAddress"));
    }
    for f in FROM_GAME {
        let game = imported(image_base, f.name);
        f.addr.store(if game != 0 { game } else { system(f.name) }, Ordering::Relaxed);
    }
    for f in FROM_SYSTEM {
        f.addr.store(system(f.name), Ordering::Relaxed);
    }
    for (f, g) in FILES.iter().zip(GAME_FILES.iter()) {
        let game = imported(image_base, f.name);
        g.store(game, Ordering::Relaxed);
        let sys = system(f.name);
        f.addr.store(if sys != 0 { sys } else { game }, Ordering::Relaxed);
    }
}

unsafe fn system(name: &str) -> usize {
    if crate::native::on() {
        return crate::native::function("kernel32.dll", name);
    }
    SYSTEM_MODULES.iter().map(|m| module(m)).filter(|&b| b != 0).map(|b| exported(b, name)).find(|&a| a != 0).unwrap_or(0)
}

/// Inferred host paths must never be redirected through a guest filesystem.
pub(crate) fn system_files() -> bool {
    // SAFETY: same loaded system modules as during init.
    FILES.iter().all(|f| f.get() != 0 && f.get() == unsafe { system(f.name) })
}

/// The game's imported file functions instead of the system's (for a host whose game folder only
/// its own versions reach). False when the game imports none of them.
pub fn use_game_files() -> bool {
    if GAME_FILES.iter().any(|g| g.load(Ordering::Relaxed) == 0) {
        return false;
    }
    for (f, g) in FILES.iter().zip(GAME_FILES.iter()) {
        f.addr.store(g.load(Ordering::Relaxed), Ordering::Relaxed);
    }
    true
}

/// The game's imported `GetFileAttributesExW` (0 = not imported).
pub fn game_file_attributes() -> usize {
    GAME_FILES[5].load(Ordering::Relaxed)
}

/// Logs which functions were not found; true when all were.
pub fn report() -> bool {
    let all = || FROM_GAME.iter().chain(FROM_SYSTEM.iter()).chain(FILES.iter());
    let missing: usize = all().filter(|f| f.get() == 0).count();
    if missing == 0 {
        crate::log::line(format_args!("windows: all {} functions found", FROM_GAME.len() + FROM_SYSTEM.len() + FILES.len()));
    } else {
        for f in all().filter(|f| f.get() == 0) {
            crate::log::line(format_args!("windows: {} not found", f.name));
        }
    }
    missing == 0
}

/// Milliseconds since boot (0 if the clock wasn't found).
pub fn now_ms() -> u64 {
    let f = GET_TICK_COUNT64.get();
    if f == 0 {
        return 0;
    }
    // SAFETY: GetTickCount64's documented signature.
    unsafe { core::mem::transmute::<usize, extern "system" fn() -> u64>(f)() }
}

#[cfg(test)]
mod tests {
    use super::{exported, image_size, imported_from_dir, imported_with_saved, is_readable_range, MAX_LFANEW};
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

    /// Builds a minimal valid PE32+ buffer of `size` bytes with DataDirectory[1] = `(hdr_rva, hdr_size)`.
    fn make_pe(size: usize, hdr_rva: u32, hdr_size: u32) -> Vec<u8> {
        let mut buf = vec![0u8; size];
        let nt = 0x80usize;
        write_u16(&mut buf, 0, 0x5A4D); // MZ
        write_u32(&mut buf, 0x3C, nt as u32);
        write_u32(&mut buf, nt, 0x0000_4550); // PE\0\0
        write_u16(&mut buf, nt + 0x14, 0xF0); // SizeOfOptionalHeader (PE32+)
        write_u16(&mut buf, nt + 0x18, 0x020B); // PE32+
        write_u32(&mut buf, nt + 0x18 + 56, size as u32); // SizeOfImage
        write_u32(&mut buf, nt + 0x18 + 0x70 + 8, hdr_rva);
        write_u32(&mut buf, nt + 0x18 + 0x70 + 12, hdr_size);
        buf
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
    fn skips_missing_ilt_and_unbound_iat_slots_safely() {
        let mut pe = make_pe(0x1000, 0x200, 80);
        // Descriptor 0: lookup == 0 (no ILT), IAT holds a high bound address (must NOT be dereferenced as RVA!).
        write_desc(&mut pe, 0x200, 0, 0x500, 0x300);
        write_u64(&mut pe, 0x300, 0x7FFA_DEAD_BEEF);
        // Descriptor 1: valid ILT, entry 0 is unbound (IAT == ILT entry), entry 1 is bound.
        write_desc(&mut pe, 0x200 + 20, 0x320, 0x500, 0x360);
        // Descriptor 2: null terminator.
        write_u64(&mut pe, 0x320, 0x400); // ILT[0] -> "UnboundFn"
        write_u64(&mut pe, 0x328, 0x420); // ILT[1] -> "BoundFn"
        write_u64(&mut pe, 0x360, 0x400); // IAT[0] == entry (unbound!)
        write_u64(&mut pe, 0x368, 0x7FFA_1122_3344); // IAT[1] bound
        write_import_by_name(&mut pe, 0x400, "UnboundFn");
        write_import_by_name(&mut pe, 0x420, "BoundFn");

        let base = pe.as_ptr() as usize;
        // SAFETY: `pe` is a valid PE32+ buffer for the duration of the test.
        unsafe {
            assert_eq!(imported_from_dir(base, 0x200, 80, "UnboundFn"), 0);
            assert_eq!(imported_from_dir(base, 0x200, 80, "BoundFn"), 0x7FFA_1122_3344);
        }
    }

    #[test]
    fn rejects_out_of_bounds_rvas_and_falls_back_to_header_import_dir() {
        let mut pe = make_pe(0x1000, 0x600, 40);
        // Saved directory at 0x200 has OOB lookup/name RVAs and an unbound target.
        write_desc(&mut pe, 0x200, 0x0FF8, 0x500, 0x0FF8); // lookup/iat at end (only 8B -> entry 0)
        write_u64(&mut pe, 0x0FF8, 0x0FF0); // name_rva = 0x0FF2; "GetTickCount64" (14B) exceeds 0x1000!
        write_desc(&mut pe, 0x200 + 20, 0x2000, 0x500, 0x300); // lookup completely OOB

        // Header directory at 0x600 holds the real bound import (e.g. .pcdata on Suspect Native).
        write_desc(&mut pe, 0x600, 0x640, 0x500, 0x660);
        write_u64(&mut pe, 0x640, 0x700);
        write_u64(&mut pe, 0x660, 0x7FFA_5566_7788);
        write_import_by_name(&mut pe, 0x700, "GetTickCount64");

        let base = pe.as_ptr() as usize;
        // SAFETY: `pe` is a valid PE32+ buffer for the duration of the test.
        unsafe {
            // OOB import directory RVA returns 0 cleanly.
            assert_eq!(imported_from_dir(base, 0xFFF0, 40, "GetTickCount64"), 0);
            // Saved directory misses (OOB name + OOB lookup), so imported_with_saved falls back to header dir.
            assert_eq!(imported_with_saved(base, (0x200, 60), "GetTickCount64"), 0x7FFA_5566_7788);
            // Zero saved dir uses header dir directly.
            assert_eq!(imported_with_saved(base, (0, 0), "GetTickCount64"), 0x7FFA_5566_7788);
        }
    }

    #[test]
    fn image_size_and_exported_enforce_single_page_header_and_export_slot_bounds() {
        // Strict 1-page PE32+: e_lfanew = MAX_LFANEW (0x0EF8) succeeds; 0x0EF9 and 0x1000 fail.
        let mut page = vec![0u8; 0x1000];
        let set_nt = |buf: &mut [u8], nt: usize, opt_size: u16| {
            buf.fill(0);
            write_u16(buf, 0, 0x5A4D);
            write_u32(buf, 0x3C, nt as u32);
            if nt + 0x108 <= buf.len() {
                write_u32(buf, nt, 0x0000_4550);
                write_u16(buf, nt + 0x14, opt_size);
                write_u16(buf, nt + 0x18, 0x020B);
                write_u32(buf, nt + 0x18 + 56, 0x1000);
            }
        };
        set_nt(&mut page, MAX_LFANEW, 0xF0);
        // SAFETY: `page` is a valid 4 KiB buffer.
        unsafe {
            assert_eq!(image_size(page.as_ptr() as usize), 0x1000);
            // SizeOfOptionalHeader < 0x98 rejected.
            write_u16(&mut page, MAX_LFANEW + 0x14, 0x90);
            assert_eq!(image_size(page.as_ptr() as usize), 0);
            // e_lfanew > MAX_LFANEW rejected without cross-page read.
            write_u32(&mut page, 0x3C, (MAX_LFANEW + 1) as u32);
            assert_eq!(image_size(page.as_ptr() as usize), 0);
            write_u32(&mut page, 0x3C, 0x1000);
            assert_eq!(image_size(page.as_ptr() as usize), 0);
            // is_readable_range accepts live buffer and rejects null/overflow.
            assert!(is_readable_range(page.as_ptr() as usize, page.len()));
            assert!(!is_readable_range(0, 16));
            assert!(!is_readable_range(usize::MAX - 4, 16));
        }

        // Export table hardening: f == 0, ord >= num_funcs, name_rva == 0, unterminated forwarder.
        let mut pe = make_pe(0x1000, 0, 0);
        let nt = 0x80usize;
        // DataDirectory[0] = (0x300, 0x100)
        write_u32(&mut pe, nt + 0x18 + 0x70, 0x300);
        write_u32(&mut pe, nt + 0x18 + 0x70 + 4, 0x100);
        // IMAGE_EXPORT_DIRECTORY at 0x300: num_funcs=2, n=4, funcs=0x400, names=0x420, ords=0x440
        write_u32(&mut pe, 0x300 + 0x14, 2);
        write_u32(&mut pe, 0x300 + 0x18, 4);
        write_u32(&mut pe, 0x300 + 0x1C, 0x400);
        write_u32(&mut pe, 0x300 + 0x20, 0x420);
        write_u32(&mut pe, 0x300 + 0x24, 0x440);
        // Funcs: [0] = 0 (empty slot!), [1] = 0x380 (forwarder inside export dir without NUL)
        write_u32(&mut pe, 0x400, 0);
        write_u32(&mut pe, 0x404, 0x380);
        // Names: [0]=0 (invalid name_rva), [1]=0x500 ("ZeroSlot"), [2]=0x520 ("BadOrd"), [3]=0x540 ("BadFwd")
        write_u32(&mut pe, 0x420, 0);
        write_u32(&mut pe, 0x424, 0x500);
        write_u32(&mut pe, 0x428, 0x520);
        write_u32(&mut pe, 0x42C, 0x540);
        // Ords: [0]=0, [1]=0 (ZeroSlot -> f==0), [2]=9 (BadOrd >= num_funcs), [3]=1 (BadFwd -> unterminated)
        write_u16(&mut pe, 0x440, 0);
        write_u16(&mut pe, 0x442, 0);
        write_u16(&mut pe, 0x444, 9);
        write_u16(&mut pe, 0x446, 1);
        pe[0x500..0x509].copy_from_slice(b"ZeroSlot\0");
        pe[0x520..0x527].copy_from_slice(b"BadOrd\0");
        pe[0x540..0x547].copy_from_slice(b"BadFwd\0");
        // Fill forwarder region at 0x380..0x400 with non-zero bytes (no NUL terminator within 128B).
        pe[0x380..0x400].fill(b'A');

        let base = pe.as_ptr() as usize;
        // SAFETY: `pe` is a valid 4 KiB buffer.
        unsafe {
            assert_eq!(exported(base, "ZeroSlot"), 0);
            assert_eq!(exported(base, "BadOrd"), 0);
            assert_eq!(exported(base, "BadFwd"), 0);
            // Valid non-zero slot works.
            write_u32(&mut pe, 0x400, 0x600);
            assert_eq!(exported(base, "ZeroSlot"), base + 0x600);
        }
    }
}
