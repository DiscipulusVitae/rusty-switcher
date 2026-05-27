use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::sleep;
use std::time::Duration;

use anyhow::{bail, Result};
use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, VkKeyScanExW, HKL, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT,
    KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, VIRTUAL_KEY, VK_BACK, VK_C, VK_CONTROL, VK_DELETE,
    VK_INSERT, VK_LCONTROL, VK_LEFT, VK_LMENU, VK_LSHIFT, VK_RCONTROL, VK_RIGHT, VK_RMENU,
    VK_RSHIFT, VK_SHIFT, VK_V,
};

use crate::types::{BreakIntent, CopyMethod, Modifiers};
use crate::util::{bit, now_ms};

static SYNTHETIC_UNTIL_MS: AtomicU64 = AtomicU64::new(0);

pub(crate) const BREAK_MAKE_CODE: u16 = 0x045;
pub(crate) const VK_CANCEL_NUM: u16 = 0x03;
pub(crate) const VK_LCONTROL_NUM: u16 = VK_LCONTROL;
pub(crate) const VK_PAUSE_NUM: u16 = 0x13;
pub(crate) const VK_RDP_BREAK_NUM: u16 = 0xFF;
pub(crate) const SYNTHETIC_EXTRA_INFO: usize = 0x5542_3236_574C_0001;
pub(crate) const MODIFIER_RELEASE_TIMEOUT_MS: u64 = 2_500;

const SYNTHETIC_GRACE_MS: u64 = 350;
const KEY_DELAY_MS: u64 = 4;
const UNICODE_KEY_DELAY_MS: u64 = 1;

pub(crate) fn is_break_vkey(vk: u16) -> bool {
    matches!(vk, VK_CANCEL_NUM | VK_PAUSE_NUM | VK_RDP_BREAK_NUM)
}

pub(crate) unsafe fn modifier_snapshot() -> Modifiers {
    Modifiers {
        left_shift: unsafe { is_key_down(VK_LSHIFT) },
        right_shift: unsafe { is_key_down(VK_RSHIFT) },
        shift: unsafe { is_key_down(0x10) },
        left_ctrl: unsafe { is_key_down(VK_LCONTROL) },
        right_ctrl: unsafe { is_key_down(VK_RCONTROL) },
        ctrl: unsafe { is_key_down(VK_CONTROL) },
        left_alt: unsafe { is_key_down(VK_LMENU) },
        right_alt: unsafe { is_key_down(VK_RMENU) },
        alt: unsafe { is_key_down(0x12) },
    }
}

pub(crate) unsafe fn is_key_down(vk: u16) -> bool {
    (unsafe { GetAsyncKeyState(vk as i32) } as u16 & 0x8000) != 0
}

impl Modifiers {
    pub(crate) fn compact(self) -> String {
        format!(
            "LS={},RS={},S={},LC={},RC={},C={},LA={},RA={},A={}",
            bit(self.left_shift),
            bit(self.right_shift),
            bit(self.shift),
            bit(self.left_ctrl),
            bit(self.right_ctrl),
            bit(self.ctrl),
            bit(self.left_alt),
            bit(self.right_alt),
            bit(self.alt)
        )
    }
}

pub(crate) fn classify_break_intent(mods: Modifiers) -> BreakIntent {
    if mods.ctrl {
        return BreakIntent::UnmappedChord;
    }
    if mods.alt && !mods.shift {
        return BreakIntent::SwapSelectionCase;
    }
    if mods.shift && !mods.alt {
        return BreakIntent::ConvertSelectionLayout;
    }
    if !mods.shift && !mods.alt {
        return BreakIntent::PreviousWord;
    }
    BreakIntent::UnmappedChord
}

pub(crate) fn wait_modifiers_released() -> bool {
    let deadline = now_ms().saturating_add(MODIFIER_RELEASE_TIMEOUT_MS as u128);

    while now_ms() <= deadline {
        let still_down = unsafe {
            is_key_down(VK_LSHIFT)
                || is_key_down(VK_RSHIFT)
                || is_key_down(VK_LMENU)
                || is_key_down(VK_RMENU)
                || is_key_down(VK_LCONTROL)
                || is_key_down(VK_RCONTROL)
        };

        if !still_down {
            return true;
        }

        sleep(Duration::from_millis(KEY_DELAY_MS));
    }

    false
}

pub(crate) fn send_select_previous_word() -> Result<()> {
    send_key_down(VK_LCONTROL)?;
    send_key_down(VK_LSHIFT)?;
    send_key_tap(VK_LEFT)?;
    send_key_up(VK_LSHIFT)?;
    send_key_up(VK_LCONTROL)?;
    Ok(())
}

pub(crate) fn send_copy_chord(method: CopyMethod) -> Result<()> {
    match method {
        CopyMethod::CtrlC => send_ctrl_chord(VK_C),
        CopyMethod::CtrlInsert => send_ctrl_chord(VK_INSERT),
    }
}

pub(crate) fn send_ctrl_chord(key: VIRTUAL_KEY) -> Result<()> {
    send_key_down(VK_LCONTROL)?;
    send_key_tap(key)?;
    send_key_up(VK_LCONTROL)?;
    Ok(())
}

pub(crate) fn send_backspaces(count: usize) -> Result<()> {
    for _ in 0..count {
        send_key_tap(VK_BACK)?;
    }
    Ok(())
}

pub(crate) fn send_unicode_text(text: &str) -> Result<()> {
    for unit in text.encode_utf16() {
        send_unicode_unit(unit, 0)?;
        send_unicode_unit(unit, KEYEVENTF_KEYUP)?;
    }
    Ok(())
}

pub(crate) fn send_physical_text(text: &str, hkl: HKL) -> Result<()> {
    for ch in text.chars() {
        let mapped = unsafe { VkKeyScanExW(ch as u16, hkl) };
        if mapped == -1 {
            bail!("VkKeyScanExW failed for U+{:04X}", ch as u32);
        }

        let vk = (mapped as u16 & 0x00FF) as VIRTUAL_KEY;
        let shift_state = ((mapped as u16 & 0xFF00) >> 8) as u8;
        let needs_shift = shift_state & 0x01 != 0;
        let needs_ctrl = shift_state & 0x02 != 0;
        let needs_alt = shift_state & 0x04 != 0;
        if needs_ctrl || needs_alt {
            bail!(
                "VkKeyScanExW produced unsupported modifier state 0x{shift_state:02X} for U+{:04X}",
                ch as u32
            );
        }

        if needs_shift {
            send_key_down(VK_SHIFT)?;
        }
        let tap_result = send_key_tap(vk);
        if needs_shift {
            let shift_result = send_key_up(VK_SHIFT);
            tap_result?;
            shift_result?;
        } else {
            tap_result?;
        }
    }
    Ok(())
}

pub(crate) fn collapse_selection_to_word_end() -> Result<()> {
    send_ctrl_chord(VK_RIGHT)
}

fn send_key_tap(vk: VIRTUAL_KEY) -> Result<()> {
    send_key_down(vk)?;
    send_key_up(vk)
}

fn send_key_down(vk: VIRTUAL_KEY) -> Result<()> {
    send_key_event(vk, 0)
}

fn send_key_up(vk: VIRTUAL_KEY) -> Result<()> {
    send_key_event(vk, KEYEVENTF_KEYUP)
}

fn send_key_event(vk: VIRTUAL_KEY, flags: u32) -> Result<()> {
    let input = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: SYNTHETIC_EXTRA_INFO,
            },
        },
    };

    mark_synthetic_window(SYNTHETIC_GRACE_MS);
    let sent = unsafe { SendInput(1, &input, std::mem::size_of::<INPUT>() as i32) };
    if sent != 1 {
        bail!(
            "SendInput vk=0x{vk:02X} flags=0x{flags:X} failed: {}",
            unsafe { GetLastError() }
        );
    }

    sleep(Duration::from_millis(KEY_DELAY_MS));
    mark_synthetic_window(SYNTHETIC_GRACE_MS);
    Ok(())
}

fn send_unicode_unit(unit: u16, flags: u32) -> Result<()> {
    let input = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: 0,
                wScan: unit,
                dwFlags: KEYEVENTF_UNICODE | flags,
                time: 0,
                dwExtraInfo: SYNTHETIC_EXTRA_INFO,
            },
        },
    };

    mark_synthetic_window(SYNTHETIC_GRACE_MS);
    let sent = unsafe { SendInput(1, &input, std::mem::size_of::<INPUT>() as i32) };
    if sent != 1 {
        bail!(
            "SendInput unicode=0x{unit:04X} flags=0x{flags:X} failed: {}",
            unsafe { GetLastError() }
        );
    }

    sleep(Duration::from_millis(UNICODE_KEY_DELAY_MS));
    mark_synthetic_window(SYNTHETIC_GRACE_MS);
    Ok(())
}

fn mark_synthetic_window(duration_ms: u64) {
    let until = now_ms().saturating_add(duration_ms as u128) as u64;
    SYNTHETIC_UNTIL_MS.store(until, Ordering::SeqCst);
}

pub(crate) fn in_synthetic_window() -> bool {
    let until = SYNTHETIC_UNTIL_MS.load(Ordering::SeqCst) as u128;
    until != 0 && now_ms() <= until
}

pub(crate) const DELETE_KEY: VIRTUAL_KEY = VK_DELETE;
pub(crate) const PASTE_KEY: VIRTUAL_KEY = VK_V;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_break_family() {
        let none = Modifiers {
            left_shift: false,
            right_shift: false,
            shift: false,
            left_ctrl: false,
            right_ctrl: false,
            ctrl: false,
            left_alt: false,
            right_alt: false,
            alt: false,
        };
        let shift = Modifiers {
            shift: true,
            ..none
        };
        let alt = Modifiers { alt: true, ..none };
        let ctrl = Modifiers { ctrl: true, ..none };
        let shift_alt = Modifiers {
            shift: true,
            alt: true,
            ..none
        };

        assert_eq!(classify_break_intent(none), BreakIntent::PreviousWord);
        assert_eq!(
            classify_break_intent(shift),
            BreakIntent::ConvertSelectionLayout
        );
        assert_eq!(classify_break_intent(alt), BreakIntent::SwapSelectionCase);
        assert_eq!(classify_break_intent(ctrl), BreakIntent::UnmappedChord);
        assert_eq!(classify_break_intent(shift_alt), BreakIntent::UnmappedChord);
    }

    #[test]
    fn recognizes_break_vkeys() {
        assert!(is_break_vkey(VK_CANCEL_NUM));
        assert!(is_break_vkey(VK_PAUSE_NUM));
        assert!(is_break_vkey(VK_RDP_BREAK_NUM));
        assert!(!is_break_vkey(0x90));
    }
}
