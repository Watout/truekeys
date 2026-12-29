//! Call-site redirects: a `call rel32` in the game's code pointed at our function instead. Each
//! site's bytes are checked against the stock call first; a site that differs is left alone and
//! logged.
//!
//! A 32-bit displacement reaches 2 GB. Linked into the exe (the patcher) our code is in the image;
//! as a DLL beside the game (the installer's stand-in) the host's loader may put it farther away,
//! so a branch that can't reach goes through a jump stub inside the game image ([`reach`]).

use core::sync::atomic::{AtomicUsize, Ordering};

use crate::lock::Lock;
use crate::{log, win};

/// Stubs written so far: (target, stub address).
static STUBS: Lock<[(usize, usize); 64]> = Lock::new([(0, 0); 64]);
/// Where the search for padding goes on from (an entry of the game's function table).
static CURSOR: AtomicUsize = AtomicUsize::new(0);

/// An address a `call` / `jmp rel32` at `at` (in the game image at `base`) can use to reach `to`:
/// `to` itself when it's within 2 GB, else a 14-byte `jmp [rip+0]; dq to` written into padding of
/// the game's code, one per target. None if no padding is left (64 stubs) or it can't be written.
///
/// Padding is found with the game's function table (the exception directory): the bytes from one
/// function's end to the next one's start, all `int3`, never run. A run of `0xCC` found by looking
/// alone can begin with an instruction's last byte (`jmp short` back 0x34 is `EB CC`); the table
/// says where each function ends.
pub unsafe fn reach(base: usize, at: usize, to: usize) -> Option<usize> {
    if !cfg!(feature = "force-stubs") && i32::try_from(to as i64 - (at as i64 + 5)).is_ok() {
        return Some(to);
    }
    let mut stubs = STUBS.lock();
    if let Some(&(_, stub)) = stubs.iter().find(|&&(t, s)| t == to && s != 0) {
        return Some(stub);
    }
    let slot = stubs.iter().position(|&(_, s)| s == 0)?;
    let (table, count) = function_table(base)?;
    let entry = |i: usize| {
        let e = table + 12 * i;
        (((e as *const u32).read_unaligned() as usize), (((e + 4) as *const u32).read_unaligned() as usize))
    };
    let mut i = CURSOR.load(Ordering::Relaxed);
    let stub = loop {
        if i + 1 >= count {
            return None;
        }
        let (_, end) = entry(i);
        let (next, _) = entry(i + 1);
        i += 1;
        if next >= end + 14 && core::slice::from_raw_parts((base + end) as *const u8, next - end).iter().all(|&b| b == 0xCC) {
            break base + end;
        }
    };
    CURSOR.store(i, Ordering::Relaxed);
    let mut bytes = [0xCCu8; 14];
    bytes[..6].copy_from_slice(&[0xFF, 0x25, 0, 0, 0, 0]);
    bytes[6..14].copy_from_slice(&(to as u64).to_le_bytes());
    if !write(stub, &bytes) {
        return None;
    }
    stubs[slot] = (to, stub);
    log::line(format_args!("hook: {to:#x} is out of a call's reach; through a jump at {stub:#x} in the game's code"));
    Some(stub)
}

/// The game's function table (exception directory: 12-byte entries of begin, end, unwind RVAs,
/// sorted by begin), from the mapped headers: its address and entry count.
unsafe fn function_table(base: usize) -> Option<(usize, usize)> {
    let nt = base + ((base + 0x3C) as *const u32).read_unaligned() as usize;
    let dir = nt + 0x18 + 112 + 8 * 3;
    let rva = (dir as *const u32).read_unaligned() as usize;
    let size = ((dir + 4) as *const u32).read_unaligned() as usize;
    (rva != 0 && size >= 24).then_some((base + rva, size / 12))
}

/// Writes `bytes` at `at` in the game's image (made writable for it) and flushes it: code, or a
/// read-only table such as a vtable slot.
pub unsafe fn write(at: usize, bytes: &[u8]) -> bool {
    let vp = win::VIRTUAL_PROTECT.get();
    if vp == 0 {
        return false;
    }
    let protect: extern "system" fn(usize, usize, u32, *mut u32) -> i32 = core::mem::transmute(vp);
    let mut old = 0u32;
    if protect(at, bytes.len(), PAGE_EXECUTE_READWRITE, &mut old) == 0 {
        return false;
    }
    core::ptr::copy_nonoverlapping(bytes.as_ptr(), at as *mut u8, bytes.len());
    let mut unused = 0u32;
    protect(at, bytes.len(), old, &mut unused);
    let (fic, gcp) = (win::FLUSH_INSTRUCTION_CACHE.get(), win::GET_CURRENT_PROCESS.get());
    if fic != 0 && gcp != 0 {
        let process: extern "system" fn() -> usize = core::mem::transmute(gcp);
        let flush: extern "system" fn(usize, usize, usize) -> i32 = core::mem::transmute(fic);
        flush(process(), at, bytes.len());
    }
    true
}

const PAGE_READWRITE: u32 = 0x04;
const PAGE_EXECUTE_READ: u32 = 0x20;
const PAGE_EXECUTE_READWRITE: u32 = 0x40;
const MEM_COMMIT_RESERVE: u32 = 0x3000;

/// Decodes a ModRM byte (plus optional SIB and disp8/disp32) starting at `pos`.
/// Strictly rejects RIP-relative addressing (`mod == 0 && rm == 5`).
/// Returns `(next_pos, reg_field)` on success.
fn decode_modrm(bytes: &[u8], pos: usize) -> Option<(usize, u8)> {
    let modrm = *bytes.get(pos)?;
    let md = modrm >> 6;
    let reg = (modrm >> 3) & 7;
    let rm = modrm & 7;
    let mut next = pos + 1;
    match md {
        0 => {
            if rm == 5 {
                // RIP-relative [rip + disp32]: cannot be relocated verbatim.
                return None;
            }
            if rm == 4 {
                let sib = *bytes.get(next)?;
                next += 1;
                if (sib & 7) == 5 {
                    next += 4;
                }
            }
        }
        1 => {
            if rm == 4 {
                let _sib = *bytes.get(next)?;
                next += 1;
            }
            next += 1;
        }
        2 => {
            if rm == 4 {
                let _sib = *bytes.get(next)?;
                next += 1;
            }
            next += 4;
        }
        3 => {}
        _ => unreachable!(),
    }
    (next <= bytes.len()).then_some((next, reg))
}

fn decode_safe_insn(bytes: &[u8], mut pos: usize) -> Option<usize> {
    let mut legacy: u8 = 0;
    let b = *bytes.get(pos)?;
    if matches!(b, 0x66 | 0xF2 | 0xF3) {
        legacy = b;
        pos += 1;
    }
    let mut rex: u8 = 0;
    let b = *bytes.get(pos)?;
    if (0x40..=0x4F).contains(&b) {
        rex = b;
        pos += 1;
    }
    let rex_w = rex & 0x08 != 0;
    let has_66 = legacy == 0x66;
    let has_f2_f3 = matches!(legacy, 0xF2 | 0xF3);
    let op = *bytes.get(pos)?;
    pos += 1;
    match op {
        // push r64
        0x50..=0x57 => (!has_f2_f3).then_some(pos),
        // add/or/adc/sbb/and/sub/xor/cmp r/m, imm32 (imm16 with 0x66 and !REX.W)
        0x81 => {
            if has_f2_f3 {
                return None;
            }
            let (next, _) = decode_modrm(bytes, pos)?;
            let imm = if has_66 && !rex_w { 2 } else { 4 };
            let end = next.checked_add(imm)?;
            (end <= bytes.len()).then_some(end)
        }
        // add/or/adc/sbb/and/sub/xor/cmp r/m, imm8
        0x83 => {
            if has_f2_f3 {
                return None;
            }
            let (next, _) = decode_modrm(bytes, pos)?;
            let end = next.checked_add(1)?;
            (end <= bytes.len()).then_some(end)
        }
        // or/and/xor/cmp/test/mov
        0x09 | 0x0B | 0x21 | 0x23 | 0x31 | 0x33 | 0x38..=0x3B | 0x84 | 0x85 | 0x88..=0x8B => {
            if has_f2_f3 {
                return None;
            }
            let (next, _) = decode_modrm(bytes, pos)?;
            Some(next)
        }
        // lea r, m (register-direct mod == 3 is invalid)
        0x8D => {
            if has_f2_f3 {
                return None;
            }
            let modrm = *bytes.get(pos)?;
            if (modrm >> 6) == 3 {
                return None;
            }
            let (next, _) = decode_modrm(bytes, pos)?;
            Some(next)
        }
        // mov r/m, imm32 (imm16 with 0x66 and !REX.W); only /0 is mov
        0xC7 => {
            if has_f2_f3 {
                return None;
            }
            let (next, reg) = decode_modrm(bytes, pos)?;
            if reg != 0 {
                return None;
            }
            let imm = if has_66 && !rex_w { 2 } else { 4 };
            let end = next.checked_add(imm)?;
            (end <= bytes.len()).then_some(end)
        }
        // Two-byte 0x0F escape
        0x0F => {
            let op2 = *bytes.get(pos)?;
            pos += 1;
            match op2 {
                // movzx / movsx
                0xB6 | 0xB7 | 0xBE | 0xBF => {
                    if has_f2_f3 {
                        return None;
                    }
                    let (next, _) = decode_modrm(bytes, pos)?;
                    Some(next)
                }
                // SSE movups / movupd / movss / movsd
                0x10 | 0x11 => {
                    let (next, _) = decode_modrm(bytes, pos)?;
                    Some(next)
                }
                // SSE movaps / movapd / ucomiss / ucomisd / comiss / comisd / xorps / xorpd
                0x28 | 0x29 | 0x2E | 0x2F | 0x57 => {
                    if has_f2_f3 {
                        return None;
                    }
                    let (next, _) = decode_modrm(bytes, pos)?;
                    Some(next)
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// Decodes x86-64 prologue instructions from `bytes` until at least `min_len` bytes are covered
/// (capped at 32 bytes). Strictly whitelists common position-independent, non-branch,
/// non-RIP-relative prologue instructions and rejects anything else.
pub fn safe_prologue_len(bytes: &[u8], min_len: usize) -> Option<usize> {
    const MAX_PROLOGUE: usize = 32;
    if min_len > MAX_PROLOGUE {
        return None;
    }
    let limit = bytes.len().min(MAX_PROLOGUE);
    let mut pos = 0usize;
    while pos < min_len {
        let next = decode_safe_insn(&bytes[..limit], pos)?;
        if next <= pos || next > limit {
            return None;
        }
        pos = next;
    }
    Some(pos)
}

/// Installs a function-entry detour at `base + rva` by relocating `prologue_len` bytes into a
/// newly allocated trampoline (`prologue + jmp [rip+0]; dq resume`) and overwriting the entry
/// with `E9 rel32` (through [`reach`] when needed) plus NOP padding. Returns the trampoline address.
///
/// # Safety
/// `base + rva` must point to a valid function entry whose first `prologue_len` bytes were
/// validated by [`safe_prologue_len`] as position-independent, non-branching instructions.
pub unsafe fn install_entry_detour(base: usize, rva: u32, prologue_len: usize, replacement: usize) -> Option<usize> {
    if !(5..=32).contains(&prologue_len) {
        return None;
    }
    let entry = base.checked_add(rva as usize)?;
    let resume = entry.checked_add(prologue_len)?;
    let va_addr = win::VIRTUAL_ALLOC.get();
    let vp_addr = win::VIRTUAL_PROTECT.get();
    if va_addr == 0 || vp_addr == 0 {
        return None;
    }
    let target = reach(base, entry, replacement)?;
    let rel = i32::try_from(target as i64 - (entry as i64 + 5)).ok()?;

    let va: extern "system" fn(usize, usize, u32, u32) -> usize = core::mem::transmute(va_addr);
    let vp: extern "system" fn(usize, usize, u32, *mut u32) -> i32 = core::mem::transmute(vp_addr);

    let mut tramp = va(0, 4096, MEM_COMMIT_RESERVE, PAGE_READWRITE);
    let mut needs_rx = true;
    if tramp == 0 {
        tramp = va(0, 4096, MEM_COMMIT_RESERVE, PAGE_EXECUTE_READWRITE);
        if tramp == 0 {
            return None;
        }
        needs_rx = false;
    }
    core::ptr::copy_nonoverlapping(entry as *const u8, tramp as *mut u8, prologue_len);
    let jmp = (tramp + prologue_len) as *mut u8;
    core::ptr::copy_nonoverlapping([0xFFu8, 0x25, 0, 0, 0, 0].as_ptr(), jmp, 6);
    core::ptr::copy_nonoverlapping((resume as u64).to_le_bytes().as_ptr(), jmp.add(6), 8);

    if needs_rx {
        let mut old = 0u32;
        if vp(tramp, 4096, PAGE_EXECUTE_READ, &mut old) == 0
            && vp(tramp, 4096, PAGE_EXECUTE_READWRITE, &mut old) == 0
        {
            return None;
        }
    }
    let (fic, gcp) = (win::FLUSH_INSTRUCTION_CACHE.get(), win::GET_CURRENT_PROCESS.get());
    if fic != 0 && gcp != 0 {
        let process: extern "system" fn() -> usize = core::mem::transmute(gcp);
        let flush: extern "system" fn(usize, usize, usize) -> i32 = core::mem::transmute(fic);
        flush(process(), tramp, prologue_len + 14);
    }

    let mut patch = [0x90u8; 32];
    patch[0] = 0xE9;
    patch[1..5].copy_from_slice(&rel.to_le_bytes());
    if !write(entry, &patch[..prologue_len]) {
        return None;
    }
    Some(tramp)
}

/// The stock `call rel32` at `site` (RVA) calling `target` (RVA)?
unsafe fn is_call_to(base: usize, site: u32, target: u32) -> bool {
    let at = base + site as usize;
    let op = (at as *const u8).read();
    let rel = ((at + 1) as *const i32).read_unaligned();
    op == 0xE8 && (at as i64 + 5 + i64::from(rel)) as usize == base + target as usize
}

/// Points the call at `site` (RVA) to `to` (an address in this image). Returns whether it did.
pub unsafe fn redirect(base: usize, site: u32, target: u32, to: usize) -> bool {
    if !is_call_to(base, site, target) {
        log::line(format_args!("hook: site {:#x} is not the stock call to {:#x}; left alone", 0x1_4000_0000u64 + u64::from(site), 0x1_4000_0000u64 + u64::from(target)));
        return false;
    }
    let at = base + site as usize;
    let Some(to) = reach(base, at, to) else {
        log::line(format_args!("hook: {to:#x} is out of reach of site {:#x} and no jump stub could be placed; left alone", 0x1_4000_0000u64 + u64::from(site)));
        return false;
    };
    let rel = (to as i64 - (at as i64 + 5)) as i32;
    let vp = win::VIRTUAL_PROTECT.get();
    if vp == 0 {
        log::line(format_args!("hook: no VirtualProtect; site {:#x} left alone", 0x1_4000_0000u64 + u64::from(site)));
        return false;
    }
    let protect: extern "system" fn(usize, usize, u32, *mut u32) -> i32 = core::mem::transmute(vp);
    let mut old = 0u32;
    if protect(at, 5, PAGE_EXECUTE_READWRITE, &mut old) == 0 {
        log::line(format_args!("hook: VirtualProtect refused site {:#x}", 0x1_4000_0000u64 + u64::from(site)));
        return false;
    }
    ((at + 1) as *mut i32).write_unaligned(rel);
    let mut unused = 0u32;
    protect(at, 5, old, &mut unused);
    let (fic, gcp) = (win::FLUSH_INSTRUCTION_CACHE.get(), win::GET_CURRENT_PROCESS.get());
    if fic != 0 && gcp != 0 {
        let process: extern "system" fn() -> usize = core::mem::transmute(gcp);
        let flush: extern "system" fn(usize, usize, usize) -> i32 = core::mem::transmute(fic);
        flush(process(), at, 5);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::safe_prologue_len;

    #[test]
    fn decodes_common_x64_prologues_with_rex_sib_disp_and_sse() {
        // Real game prologue: push r15; push r14; push r13; ...; sub rsp, 0xF8
        let update_pad = [
            0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53,
            0x48, 0x81, 0xEC, 0xF8, 0x00, 0x00, 0x00,
        ];
        // 41 57 (2) + 41 56 (2) + 41 55 (2) = 6 >= 5
        assert_eq!(safe_prologue_len(&update_pad, 5), Some(6));
        assert_eq!(safe_prologue_len(&update_pad, 13), Some(19));

        // mov [rsp+8], rbx (5B); push rdi (1B); sub rsp, 0x20 (4B)
        let msvc_save = [0x48, 0x89, 0x5C, 0x24, 0x08, 0x57, 0x48, 0x83, 0xEC, 0x20];
        assert_eq!(safe_prologue_len(&msvc_save, 5), Some(5));
        assert_eq!(safe_prologue_len(&msvc_save, 6), Some(6));
        assert_eq!(safe_prologue_len(&msvc_save, 7), Some(10));

        // movss [rsp+0x10], xmm2 (6B) + movaps [rsp+0x20], xmm6 (5B)
        let sse = [0xF3, 0x0F, 0x11, 0x54, 0x24, 0x10, 0x0F, 0x29, 0x74, 0x24, 0x20];
        assert_eq!(safe_prologue_len(&sse, 5), Some(6));
        assert_eq!(safe_prologue_len(&sse, 7), Some(11));

        // SSE with 0x66 + REX + SIB + disp32: movapd [rsp+0x100], xmm8 (10B)
        let sse_disp32 = [0x66, 0x44, 0x0F, 0x29, 0x84, 0x24, 0x00, 0x01, 0x00, 0x00];
        assert_eq!(safe_prologue_len(&sse_disp32, 5), Some(10));

        // movzx eax, byte ptr [rcx+0x10] (4B) + mov dword ptr [rcx+0x4], 1 (7B)
        let movzx_c7 = [0x0F, 0xB6, 0x41, 0x10, 0xC7, 0x41, 0x04, 0x01, 0x00, 0x00, 0x00];
        assert_eq!(safe_prologue_len(&movzx_c7, 5), Some(11));

        // SIB mod=0 base=5 ([rax*4 + disp32]) is absolute displacement, not RIP-relative.
        // lea rcx, [rax*4 + 0x12345678] (8B)
        let sib_disp32 = [0x48, 0x8D, 0x0C, 0x85, 0x78, 0x56, 0x34, 0x12];
        assert_eq!(safe_prologue_len(&sib_disp32, 5), Some(8));

        // 0x66 0x81 without REX.W uses imm16 (2B): sub word ptr [rcx], 0x1234 (5B)
        let imm16 = [0x66, 0x81, 0x29, 0x34, 0x12];
        assert_eq!(safe_prologue_len(&imm16, 5), Some(5));

        // xorps xmm0, xmm0 (3B) + ucomiss xmm0, xmm1 (3B)
        let sse_cmp = [0x0F, 0x57, 0xC0, 0x0F, 0x2E, 0xC1];
        assert_eq!(safe_prologue_len(&sse_cmp, 5), Some(6));
    }

    #[test]
    fn rejects_rip_relative_branches_truncated_and_unknown_opcodes() {
        // RIP-relative lea rax, [rip + 0x10]
        assert_eq!(safe_prologue_len(&[0x48, 0x8D, 0x05, 0x10, 0x00, 0x00, 0x00], 5), None);
        // RIP-relative mov eax, [rip + 0x10]
        assert_eq!(safe_prologue_len(&[0x8B, 0x05, 0x10, 0x00, 0x00, 0x00], 5), None);
        // RIP-relative SSE movss xmm0, [rip + 0x10]
        assert_eq!(safe_prologue_len(&[0xF3, 0x0F, 0x10, 0x05, 0x10, 0x00, 0x00, 0x00], 5), None);
        // RIP-relative on second instruction still rejected
        assert_eq!(safe_prologue_len(&[0x56, 0x57, 0x48, 0x8B, 0x05, 0x00, 0x00, 0x00, 0x00], 5), None);

        // Branches and calls
        assert_eq!(safe_prologue_len(&[0xE9, 0x00, 0x00, 0x00, 0x00], 5), None);
        assert_eq!(safe_prologue_len(&[0xE8, 0x00, 0x00, 0x00, 0x00], 5), None);
        assert_eq!(safe_prologue_len(&[0xEB, 0x05, 0x56, 0x57, 0x53], 5), None);
        assert_eq!(safe_prologue_len(&[0xFF, 0x25, 0x00, 0x00, 0x00, 0x00], 5), None);
        assert_eq!(safe_prologue_len(&[0x74, 0x05, 0x56, 0x57, 0x53], 5), None);
        assert_eq!(safe_prologue_len(&[0x0F, 0x84, 0x10, 0x00, 0x00, 0x00], 5), None);
        assert_eq!(safe_prologue_len(&[0x56, 0xC3, 0x90, 0x90, 0x90], 5), None);

        // Invalid C7 /reg != 0 (e.g. XBEGIN C7 F8 ...)
        assert_eq!(safe_prologue_len(&[0xC7, 0xF8, 0x00, 0x00, 0x00, 0x00], 5), None);
        // Invalid LEA mod == 3
        assert_eq!(safe_prologue_len(&[0x48, 0x8D, 0xC0, 0x56, 0x57], 5), None);

        // Truncated buffers
        assert_eq!(safe_prologue_len(&[0x56, 0x57, 0x53], 5), None);
        assert_eq!(safe_prologue_len(&[0x48, 0x89, 0x5C, 0x24], 5), None);
        assert_eq!(safe_prologue_len(&[0x48, 0x81, 0xEC, 0xF8, 0x00], 5), None);
        assert_eq!(safe_prologue_len(&[], 5), None);

        // Unknown opcodes / int3 / nop
        assert_eq!(safe_prologue_len(&[0xCC, 0xCC, 0xCC, 0xCC, 0xCC], 5), None);
        assert_eq!(safe_prologue_len(&[0x90, 0x90, 0x90, 0x90, 0x90], 5), None);
        assert_eq!(safe_prologue_len(&[0x0F, 0x1F, 0x44, 0x00, 0x00], 5), None);

        // Exceeds 32-byte cap
        assert_eq!(safe_prologue_len(&[0x56; 40], 33), None);
    }
}

