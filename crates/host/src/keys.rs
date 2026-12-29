//! The game's keyboard table: two 256-byte buffers indexed by virtual-key code (0x80 = down) and
//! the index of the current one, static data of the supported image (read by the game's keyboard
//! input source at 0x1452399C1).

const KEYBOARD_STATE: usize = 0x09AB_17E8;
const KEYBOARD_CURRENT: usize = 0x09AB_1AE8;

/// One copy of the current buffer.
#[derive(Clone)]
pub struct KeyTable(pub [u8; 256]);

impl KeyTable {
    pub fn down(&self, vk: u8) -> bool {
        self.0[vk as usize] & 0x80 != 0
    }
}

/// Whether key `vk` is down in the current buffer.
pub fn down(vk: u8) -> bool {
    let base = crate::hooks::game_base();
    // SAFETY: static data of the mapped image (plain bytes).
    base != 0
        && unsafe {
            let cur = core::ptr::read_volatile((base + KEYBOARD_CURRENT) as *const u32) as usize & 1;
            core::ptr::read_volatile((base + KEYBOARD_STATE + 256 * cur + usize::from(vk)) as *const u8) & 0x80 != 0
        }
}

/// Copies the current buffer, again if the game flipped buffers during the copy.
pub fn read_game_keyboard() -> KeyTable {
    let base = crate::hooks::game_base();
    let mut t = KeyTable([0; 256]);
    if base == 0 {
        return t;
    }
    // SAFETY: static data of the mapped image (plain bytes).
    unsafe {
        let index = || core::ptr::read_volatile((base + KEYBOARD_CURRENT) as *const u32) & 1;
        let mut cur = index();
        for _ in 0..4 {
            let from = (base + KEYBOARD_STATE + 256 * cur as usize) as *const u8;
            for i in 0..256 {
                t.0[i] = core::ptr::read_volatile(from.add(i));
            }
            let after = index();
            if after == cur {
                break;
            }
            cur = after;
        }
    }
    t
}

/// Writes non-mouse virtual-key states (`0x08..=0xFE`) into the game's current keyboard buffer
/// (mapping `0x0C` VK_CLEAR onto `0x65` VK_NUMPAD5 as Hustler does).
pub fn write_current_keys(down: impl Fn(u8) -> bool) {
    let base = crate::hooks::game_base();
    if base == 0 {
        return;
    }
    // SAFETY: static data of the mapped supported image (aligned u32 index + two 256-byte buffers).
    unsafe {
        let cur = (&*((base + KEYBOARD_CURRENT) as *const core::sync::atomic::AtomicU32))
            .load(core::sync::atomic::Ordering::Acquire) as usize
            & 1;
        let buf = (base + KEYBOARD_STATE + 256 * cur) as *mut u8;
        write_keys_to(buf, down);
    }
}

unsafe fn write_keys_to(buf: *mut u8, down: impl Fn(u8) -> bool) {
    let mut clear_down = false;
    for vk in 0x08u8..=0xFEu8 {
        let pressed = if vk == 0x0C {
            clear_down = down(0x0C);
            clear_down
        } else if vk == 0x65 {
            clear_down || down(0x65)
        } else {
            down(vk)
        };
        core::ptr::write_volatile(buf.add(usize::from(vk)), if pressed { 0x80 } else { 0x00 });
    }
}

#[cfg(test)]
mod tests {
    use super::write_keys_to;

    #[test]
    fn write_keys_updates_non_mouse_range_and_maps_clear_to_numpad5() {
        let mut buf = [0x55u8; 256];
        // SAFETY: `buf` is a 256-byte local array.
        unsafe {
            write_keys_to(buf.as_mut_ptr(), |vk| vk == 0x0C || vk == b'W');
        }
        // Mouse/reserved slots 0x00..=0x07 and 0xFF are untouched.
        for i in 0x00..=0x07 {
            assert_eq!(buf[i], 0x55);
        }
        assert_eq!(buf[0xFF], 0x55);
        assert_eq!(buf[b'W' as usize], 0x80);
        assert_eq!(buf[0x0C], 0x80);
        assert_eq!(buf[0x65], 0x80);
        assert_eq!(buf[b'A' as usize], 0x00);

        // When only 0x65 is down, 0x65 is 0x80 and 0x0C is 0x00.
        unsafe {
            write_keys_to(buf.as_mut_ptr(), |vk| vk == 0x65);
        }
        assert_eq!(buf[0x0C], 0x00);
        assert_eq!(buf[0x65], 0x80);
        assert_eq!(buf[b'W' as usize], 0x00);
    }
}
