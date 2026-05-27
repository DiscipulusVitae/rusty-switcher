use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use anyhow::{bail, Context, Result};
use windows_sys::Win32::Foundation::{GetLastError, HWND};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    ActivateKeyboardLayout, LoadKeyboardLayoutW, HKL, KLF_ACTIVATE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    SendMessageTimeoutW, SMTO_ABORTIFHUNG, WM_INPUTLANGCHANGEREQUEST,
};

use crate::transforms::LayoutTarget;
use crate::types::{ActiveWindow, LayoutSnapshot};
use crate::util::wide;

const LANG_ID_RU: u16 = 0x0419;

static LAYOUT_OVERRIDES: OnceLock<Mutex<HashMap<LayoutOverrideKey, LayoutSnapshot>>> =
    OnceLock::new();

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
struct LayoutOverrideKey {
    hwnd: usize,
    pid: u32,
    thread_id: u32,
}

pub(crate) fn set_active_window_layout(active: &ActiveWindow, target: LayoutTarget) -> Result<()> {
    let hkl = load_layout_hkl(target)?;

    let activated = unsafe { ActivateKeyboardLayout(hkl, KLF_ACTIVATE) };
    if activated.is_null() {
        bail!("ActivateKeyboardLayout failed: {}", unsafe {
            GetLastError()
        });
    }

    send_input_lang_change(active.hwnd as HWND, hkl as isize).context("send to foreground hwnd")?;
    if active.focus_hwnd != 0 && active.focus_hwnd != active.hwnd {
        send_input_lang_change(active.focus_hwnd as HWND, hkl as isize)
            .context("send to focused hwnd")?;
    }

    remember_layout_override(active, hkl);
    Ok(())
}

pub(crate) fn toggle_active_window_layout(active: &ActiveWindow) -> Result<LayoutTarget> {
    let current = effective_layout_snapshot(active);
    let target = if current.lang_id == LANG_ID_RU {
        LayoutTarget::En
    } else {
        LayoutTarget::Ru
    };
    set_active_window_layout(active, target)?;
    Ok(target)
}

pub(crate) fn effective_layout_snapshot(active: &ActiveWindow) -> LayoutSnapshot {
    let lock = LAYOUT_OVERRIDES.get_or_init(|| Mutex::new(HashMap::new()));
    let guard = lock.lock().expect("layout override lock poisoned");
    guard
        .get(&layout_override_key(active))
        .copied()
        .unwrap_or(active.layout)
}

pub(crate) fn load_layout_hkl(target: LayoutTarget) -> Result<HKL> {
    let klid = match target {
        LayoutTarget::En => "00000409",
        LayoutTarget::Ru => "00000419",
    };
    let klid = wide(klid);

    let hkl = unsafe { LoadKeyboardLayoutW(klid.as_ptr(), KLF_ACTIVATE) };
    if hkl.is_null() {
        bail!("LoadKeyboardLayoutW failed: {}", unsafe { GetLastError() });
    }

    Ok(hkl)
}

fn remember_layout_override(active: &ActiveWindow, hkl: HKL) {
    let hkl_value = hkl as usize;
    let snapshot = LayoutSnapshot {
        hkl: hkl_value,
        lang_id: (hkl_value & 0xFFFF) as u16,
    };

    let lock = LAYOUT_OVERRIDES.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = lock.lock().expect("layout override lock poisoned");
    guard.insert(layout_override_key(active), snapshot);
}

fn layout_override_key(active: &ActiveWindow) -> LayoutOverrideKey {
    LayoutOverrideKey {
        hwnd: active.hwnd,
        pid: active.pid,
        thread_id: active.thread_id,
    }
}

fn send_input_lang_change(hwnd: HWND, hkl: isize) -> Result<()> {
    let mut result = 0usize;
    let sent = unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_INPUTLANGCHANGEREQUEST,
            0,
            hkl,
            SMTO_ABORTIFHUNG,
            100,
            &mut result,
        )
    };
    if sent == 0 {
        bail!(
            "SendMessageTimeoutW(WM_INPUTLANGCHANGEREQUEST) failed hwnd=0x{:X}: {}",
            hwnd as usize,
            unsafe { GetLastError() }
        );
    }

    Ok(())
}
