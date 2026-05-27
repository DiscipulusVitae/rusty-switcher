#![allow(unsafe_op_in_unsafe_fn)]

use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread;

use anyhow::{bail, Result};
use windows_sys::Win32::Foundation::{GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::{
    GetRawInputData, RegisterRawInputDevices, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER,
    RIDEV_INPUTSINK, RID_INPUT, RIM_TYPEKEYBOARD,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, LoadCursorW,
    PostQuitMessage, PostThreadMessageW, RegisterClassW, SetWindowsHookExW, TranslateMessage,
    UnhookWindowsHookEx, CS_HREDRAW, CS_VREDRAW, HWND_MESSAGE, IDC_ARROW, KBDLLHOOKSTRUCT,
    LLKHF_UP, MSG, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_APP, WM_DESTROY, WM_INPUT, WM_KEYDOWN, WM_KEYUP,
    WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_RBUTTONDOWN, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_XBUTTONDOWN,
    WNDCLASSW,
};

mod actions;
mod active_window;
mod clipboard;
mod config;
mod input_state;
mod keyboard;
mod layout;
mod logging;
mod transforms;
mod typed_buffer;
mod types;
mod util;

use actions::run_diagnostic_action;
use active_window::active_window;
use config::{
    active_actions_enabled, copy_method_display, copy_probe_enabled, lctrl_toggle_enabled,
    previous_word_probe_enabled, target_denylist_display, target_list_display,
    typed_buffer_enabled, typed_retype_method_display, typed_text_logging_enabled,
};
use input_state::{init_state, with_state};
use keyboard::{
    classify_break_intent, in_synthetic_window, is_break_vkey, modifier_snapshot, BREAK_MAKE_CODE,
    SYNTHETIC_EXTRA_INFO, VK_LCONTROL_NUM,
};
use layout::toggle_active_window_layout;
use logging::{log_detail, log_intent, stamp};
use typed_buffer::{
    handle_typed_break, handle_typed_buffer_key_down, init_typed_buffer_state,
    reset_typed_buffer_for_event,
};
use types::{ActiveWindow, BreakIntent, Modifiers};
use util::{bit, enabled_label, handle_label, now_ms, wide};

static STOPPING: AtomicBool = AtomicBool::new(false);
static MAIN_THREAD_ID: AtomicU32 = AtomicU32::new(0);
pub(crate) static ACTION_IN_PROGRESS: AtomicBool = AtomicBool::new(false);

const CLASS_NAME: &str = "RustyWinLocalWindow";
const WM_STOP_DAEMON: u32 = WM_APP + 0x27;
const BREAK_DEBOUNCE_MS: u128 = 120;
const BREAK_STUCK_RESET_MS: u128 = 1_000;
const LCTRL_MAX_TAP_MS: u128 = 800;

fn main() -> Result<()> {
    let mut config_path = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--config" || arg == "-c" {
            if let Some(val) = args.next() {
                config_path = Some(val);
            } else {
                bail!("Error: --config requires a path");
            }
        }
    }

    config::init_config(config_path.as_deref())?;

    init_state();
    init_typed_buffer_state();

    println!("rusty-win-local: Raw Input + WH_KEYBOARD_LL daemon");
    println!("target processes: {}", target_list_display());
    println!("target denylist: {}", target_denylist_display());
    println!("copy probe: {}", enabled_label(copy_probe_enabled()));
    println!(
        "active actions: {}",
        enabled_label(active_actions_enabled())
    );
    println!(
        "previous-word probe: {}",
        enabled_label(previous_word_probe_enabled())
    );
    println!(
        "left ctrl toggle: {}",
        enabled_label(lctrl_toggle_enabled())
    );
    println!("typed buffer: {}", enabled_label(typed_buffer_enabled()));
    println!(
        "typed text logging: {}",
        enabled_label(typed_text_logging_enabled())
    );
    println!("typed retype method: {}", typed_retype_method_display());
    println!("copy method: {}", copy_method_display());
    println!("note: text replacement only runs with explicit active action flags");
    println!("press Ctrl+C in this console to stop");
    println!();

    unsafe {
        MAIN_THREAD_ID.store(GetCurrentThreadId(), Ordering::SeqCst);
    }

    ctrlc::set_handler(|| {
        STOPPING.store(true, Ordering::SeqCst);
        let tid = MAIN_THREAD_ID.load(Ordering::SeqCst);
        if tid != 0 {
            unsafe {
                PostThreadMessageW(tid, WM_STOP_DAEMON, 0, 0);
            }
        }
    })?;

    unsafe {
        let instance = GetModuleHandleW(null());
        if instance.is_null() {
            bail!("GetModuleHandleW failed: {}", GetLastError());
        }

        let class_name = wide(CLASS_NAME);
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(window_proc),
            hInstance: instance as HINSTANCE,
            lpszClassName: class_name.as_ptr(),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            ..std::mem::zeroed()
        };

        if RegisterClassW(&wc) == 0 {
            bail!("RegisterClassW failed: {}", GetLastError());
        }

        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            class_name.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            null_mut(),
            instance as HINSTANCE,
            null_mut(),
        );
        if hwnd.is_null() {
            bail!("CreateWindowExW failed: {}", GetLastError());
        }

        register_raw_keyboard(hwnd)?;

        let hook = SetWindowsHookExW(
            WH_KEYBOARD_LL,
            Some(low_level_keyboard_proc),
            instance as HINSTANCE,
            0,
        );
        if hook.is_null() {
            bail!("SetWindowsHookExW failed: {}", GetLastError());
        }

        let mouse_hook = if typed_buffer_enabled() {
            let mouse_candidate = SetWindowsHookExW(
                WH_MOUSE_LL,
                Some(low_level_mouse_proc),
                instance as HINSTANCE,
                0,
            );
            if mouse_candidate.is_null() {
                let _ = UnhookWindowsHookEx(hook);
                bail!("SetWindowsHookExW(WH_MOUSE_LL) failed: {}", GetLastError());
            }
            mouse_candidate
        } else {
            null_mut()
        };

        let mut msg: MSG = std::mem::zeroed();
        while !STOPPING.load(Ordering::SeqCst) {
            let rc = GetMessageW(&mut msg, null_mut(), 0, 0);
            if rc == -1 {
                let err = GetLastError();
                let _ = UnhookWindowsHookEx(hook);
                if !mouse_hook.is_null() {
                    let _ = UnhookWindowsHookEx(mouse_hook);
                }
                bail!("GetMessageW failed: {}", err);
            }
            if rc == 0 || msg.message == WM_STOP_DAEMON {
                break;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        if UnhookWindowsHookEx(hook) == 0 {
            eprintln!("warning: UnhookWindowsHookEx failed: {}", GetLastError());
        }
        if !mouse_hook.is_null() && UnhookWindowsHookEx(mouse_hook) == 0 {
            eprintln!(
                "warning: UnhookWindowsHookEx(mouse) failed: {}",
                GetLastError()
            );
        }
    }

    Ok(())
}

unsafe fn register_raw_keyboard(hwnd: HWND) -> Result<()> {
    let rid = RAWINPUTDEVICE {
        usUsagePage: 0x01,
        usUsage: 0x06,
        dwFlags: RIDEV_INPUTSINK,
        hwndTarget: hwnd,
    };

    if RegisterRawInputDevices(&rid, 1, std::mem::size_of::<RAWINPUTDEVICE>() as u32) == 0 {
        bail!("RegisterRawInputDevices failed: {}", GetLastError());
    }

    Ok(())
}

unsafe extern "system" fn low_level_keyboard_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code >= 0 {
        let kb = *(lparam as *const KBDLLHOOKSTRUCT);
        if handle_hook_key(
            wparam as u32,
            kb.vkCode as u16,
            kb.scanCode,
            kb.flags,
            kb.dwExtraInfo,
        ) {
            return 1;
        }
    }

    CallNextHookEx(null_mut(), code, wparam, lparam)
}

unsafe extern "system" fn low_level_mouse_proc(
    code: i32,
    wparam: WPARAM,
    _lparam: LPARAM,
) -> LRESULT {
    if code >= 0 && is_mouse_button_down(wparam as u32) {
        let active = unsafe { active_window() };
        if lctrl_toggle_enabled() {
            cancel_lctrl_candidate(&active, "mouse_click");
        }
        if active.is_target {
            reset_typed_buffer_for_event(&active, "mouse_click");
        }
    }

    CallNextHookEx(null_mut(), code, wparam, _lparam)
}

fn is_mouse_button_down(message: u32) -> bool {
    matches!(
        message,
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN
    )
}

fn handle_hook_key(message: u32, vk: u16, scan_code: u32, flags: u32, extra_info: usize) -> bool {
    if extra_info == SYNTHETIC_EXTRA_INFO || in_synthetic_window() {
        return false;
    }

    let is_down = matches!(message, WM_KEYDOWN | WM_SYSKEYDOWN) && flags & LLKHF_UP == 0;
    let is_up = matches!(message, WM_KEYUP | WM_SYSKEYUP) || flags & LLKHF_UP != 0;
    if !is_down && !is_up {
        return false;
    }

    let typed_buffer_on = typed_buffer_enabled();
    let lctrl_toggle_on = lctrl_toggle_enabled();
    let active = if typed_buffer_on || lctrl_toggle_on {
        Some(unsafe { active_window() })
    } else {
        None
    };

    if lctrl_toggle_on {
        if let Some(active) = active.as_ref() {
            handle_lctrl_candidate(vk, is_down, is_up, active);
        }
    }

    if typed_buffer_on && is_down && !is_break_vkey(vk) {
        if let Some(active) = active.as_ref() {
            handle_typed_buffer_key_down(vk, scan_code, active, unsafe { modifier_snapshot() });
        }
    }

    if !is_break_vkey(vk) {
        return false;
    }

    let active = active.unwrap_or_else(|| unsafe { active_window() });
    if !active.is_target {
        return false;
    }

    let mods = unsafe { modifier_snapshot() };
    log_detail(
        "hook",
        if is_down {
            "hook_break_down"
        } else {
            "hook_break_up"
        },
        &active,
        &format!("vk=0x{vk:02X} flags=0x{flags:X} mods={}", mods.compact()),
    );

    if typed_buffer_on {
        handle_hook_break_for_typed_buffer_mode(is_up, &active, mods);
        log_detail(
            "hook",
            "hook_break_suppressed_typed_buffer",
            &active,
            &format!("vk=0x{vk:02X} flags=0x{flags:X}"),
        );
        return true;
    }

    if active_actions_enabled() {
        handle_hook_break_for_active_mode(is_up, &active, mods);
        log_detail(
            "hook",
            "hook_break_suppressed",
            &active,
            &format!("vk=0x{vk:02X} flags=0x{flags:X}"),
        );
        return true;
    }

    false
}

fn handle_lctrl_candidate(vk: u16, is_down: bool, is_up: bool, active: &ActiveWindow) {
    if vk == VK_LCONTROL_NUM {
        if is_down {
            begin_lctrl_candidate(active);
        } else if is_up {
            finish_lctrl_candidate(active);
        }
    } else if is_down {
        cancel_lctrl_candidate(active, &format!("key_down_vk=0x{vk:02X}"));
    }
}

fn begin_lctrl_candidate(active: &ActiveWindow) {
    with_state(|state| {
        if state.lctrl.down {
            return;
        }
        state.lctrl.down = true;
        state.lctrl.candidate = active.is_target;
        state.lctrl.started_in_target = active.is_target;
        state.lctrl.down_ms = now_ms();
        if active.is_target {
            log_detail("state", "lctrl_down_candidate", active, "");
        }
    });
}

fn finish_lctrl_candidate(active: &ActiveWindow) {
    let mut should_toggle = false;
    let mut elapsed_ms = 0;

    with_state(|state| {
        elapsed_ms = now_ms().saturating_sub(state.lctrl.down_ms);
        should_toggle = state.lctrl.down
            && state.lctrl.candidate
            && state.lctrl.started_in_target
            && active.is_target
            && elapsed_ms <= LCTRL_MAX_TAP_MS;

        if should_toggle {
            log_detail(
                "state",
                "lctrl_clean_tap",
                active,
                &format!("elapsed_ms={elapsed_ms}"),
            );
        } else if state.lctrl.down && state.lctrl.started_in_target {
            log_detail(
                "state",
                "lctrl_not_clean_tap",
                active,
                &format!(
                    "elapsed_ms={elapsed_ms} candidate={} active_target={}",
                    bit(state.lctrl.candidate),
                    bit(active.is_target)
                ),
            );
        }

        state.lctrl = Default::default();
    });

    if should_toggle {
        run_lctrl_toggle(active.clone(), elapsed_ms);
    }
}

fn cancel_lctrl_candidate(active: &ActiveWindow, reason: &str) {
    with_state(|state| {
        if state.lctrl.down && state.lctrl.candidate {
            state.lctrl.candidate = false;
            if state.lctrl.started_in_target {
                log_detail("state", "lctrl_chord_detected", active, reason);
            }
        }
    });
}

fn run_lctrl_toggle(active: ActiveWindow, elapsed_ms: u128) {
    if ACTION_IN_PROGRESS.swap(true, Ordering::SeqCst) {
        log_detail(
            "layout",
            "layout_toggle_ignored_busy",
            &active,
            "previous action is still running",
        );
        return;
    }

    thread::spawn(move || {
        let started = now_ms();
        match toggle_active_window_layout(&active) {
            Ok(target) => log_detail(
                "layout",
                "layout_toggle_ok",
                &active,
                &format!(
                    "source=lctrl target={} tap_ms={} elapsed_ms={}",
                    target.as_str(),
                    elapsed_ms,
                    now_ms().saturating_sub(started)
                ),
            ),
            Err(err) => log_detail(
                "layout",
                "layout_toggle_failed",
                &active,
                &format!("source=lctrl tap_ms={} error={err}", elapsed_ms),
            ),
        }
        ACTION_IN_PROGRESS.store(false, Ordering::SeqCst);
    });
}

fn handle_hook_break_for_typed_buffer_mode(is_up: bool, active: &ActiveWindow, mods: Modifiers) {
    if is_up {
        let mut intent_to_run = None;
        with_state(|state| {
            state.break_is_down = false;
            intent_to_run = state.pending_break_intent.take();
        });
        if let Some(intent) = intent_to_run {
            if active_actions_enabled() && intent != BreakIntent::PreviousWord {
                run_diagnostic_action(intent, active);
            } else {
                handle_typed_break(intent, active);
            }
        }
        return;
    }

    with_state(|state| {
        let now = now_ms();
        let elapsed = now.saturating_sub(state.last_break_intent_ms);
        if elapsed < BREAK_DEBOUNCE_MS {
            log_detail(
                "state",
                "hook_break_debounced",
                active,
                &format!("mods={} elapsed_ms={elapsed}", mods.compact()),
            );
            state.break_is_down = true;
            return;
        }

        state.break_is_down = true;
        state.last_break_intent_ms = now;
        let intent = classify_break_intent(mods);
        log_detail(
            "intent",
            intent.as_str(),
            active,
            &format!("source=hook_typed_buffer mods={}", mods.compact()),
        );
        state.pending_break_intent = Some(intent);
    });
}

fn handle_hook_break_for_active_mode(is_up: bool, active: &ActiveWindow, mods: Modifiers) {
    if is_up {
        let mut intent_to_run = None;
        with_state(|state| {
            state.break_is_down = false;
            intent_to_run = state.pending_break_intent.take();
        });
        if let Some(intent) = intent_to_run {
            run_diagnostic_action(intent, active);
        }
        return;
    }

    with_state(|state| {
        let now = now_ms();
        let elapsed = now.saturating_sub(state.last_break_intent_ms);
        if elapsed < BREAK_DEBOUNCE_MS {
            log_detail(
                "state",
                "hook_break_debounced",
                active,
                &format!("mods={} elapsed_ms={elapsed}", mods.compact()),
            );
            state.break_is_down = true;
            return;
        }

        state.break_is_down = true;
        state.last_break_intent_ms = now;
        let intent = classify_break_intent(mods);
        log_detail(
            "intent",
            intent.as_str(),
            active,
            &format!("source=hook_suppressed mods={}", mods.compact()),
        );
        if intent == BreakIntent::UnmappedChord {
            state.pending_break_intent = None;
        } else {
            state.pending_break_intent = Some(intent);
        }
    });
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_INPUT => {
            if let Err(err) = handle_raw_input(lparam as HRAWINPUT) {
                eprintln!("{} | raw_error | {err}", stamp());
            }
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn handle_raw_input(raw_handle: HRAWINPUT) -> Result<()> {
    let mut size = 0u32;
    let header_size = std::mem::size_of::<RAWINPUTHEADER>() as u32;
    let first = GetRawInputData(raw_handle, RID_INPUT, null_mut(), &mut size, header_size);
    if first != 0 || size == 0 {
        bail!(
            "GetRawInputData size failed: rc={first} err={}",
            GetLastError()
        );
    }

    let mut buf = vec![0u8; size as usize];
    let read = GetRawInputData(
        raw_handle,
        RID_INPUT,
        buf.as_mut_ptr() as *mut c_void,
        &mut size,
        header_size,
    );
    if read == u32::MAX {
        bail!("GetRawInputData read failed: {}", GetLastError());
    }

    let raw = &*(buf.as_ptr() as *const RAWINPUT);
    if raw.header.dwType != RIM_TYPEKEYBOARD {
        return Ok(());
    }

    let keyboard = raw.data.keyboard;
    let is_up = (keyboard.Flags & 0x01) != 0;
    let is_down = !is_up;
    let break_candidate = keyboard.MakeCode == BREAK_MAKE_CODE && is_break_vkey(keyboard.VKey);
    let synthetic_window = in_synthetic_window();

    if !break_candidate {
        return Ok(());
    }

    let active = active_window();
    let mods = modifier_snapshot();

    if !active.is_target {
        if is_down {
            log_detail(
                "ignored",
                "break_outside_target",
                &active,
                &format!(
                    "device={} make=0x{:03X} vkey=0x{:02X} flags=0x{:X} mods={}",
                    handle_label(raw.header.hDevice as usize),
                    keyboard.MakeCode,
                    keyboard.VKey,
                    keyboard.Flags,
                    mods.compact()
                ),
            );
        }
        return Ok(());
    }

    if active_actions_enabled() {
        return Ok(());
    }

    log_detail(
        "raw",
        if is_down {
            "raw_break_down"
        } else {
            "raw_break_up"
        },
        &active,
        &format!(
            "device={} make=0x{:03X} vkey=0x{:02X} flags=0x{:X} synthetic={} mods={}",
            handle_label(raw.header.hDevice as usize),
            keyboard.MakeCode,
            keyboard.VKey,
            keyboard.Flags,
            bit(synthetic_window),
            mods.compact()
        ),
    );

    if synthetic_window {
        return Ok(());
    }

    if is_up {
        let mut intent_to_probe = None;
        with_state(|state| {
            state.break_is_down = false;
            intent_to_probe = state.pending_break_intent.take();
        });
        if let Some(intent) = intent_to_probe {
            run_diagnostic_action(intent, &active);
        }
        return Ok(());
    }

    with_state(|state| {
        let now = now_ms();
        let elapsed = now.saturating_sub(state.last_break_intent_ms);
        if state.break_is_down && elapsed > BREAK_STUCK_RESET_MS {
            log_detail(
                "state",
                "break_down_stale_reset",
                &active,
                &format!("mods={} elapsed_ms={elapsed}", mods.compact()),
            );
            state.break_is_down = false;
        }

        if elapsed < BREAK_DEBOUNCE_MS {
            log_detail(
                "state",
                "break_debounced",
                &active,
                &format!("mods={} elapsed_ms={elapsed}", mods.compact()),
            );
            state.break_is_down = true;
            return;
        }

        state.break_is_down = true;
        state.last_break_intent_ms = now;

        let intent = classify_break_intent(mods);
        log_intent(intent, &active, &format!("mods={}", mods.compact()));
        if intent == BreakIntent::UnmappedChord {
            state.pending_break_intent = None;
        } else {
            state.pending_break_intent = Some(intent);
        }
    });

    Ok(())
}
