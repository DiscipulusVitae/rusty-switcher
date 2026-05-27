#![allow(unsafe_op_in_unsafe_fn)]

use std::ffi::c_void;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread::{self, sleep};
use std::time::Duration;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, GlobalFree, HGLOBAL, HINSTANCE, HWND, LPARAM, LRESULT, MAX_PATH,
    WPARAM,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    SetClipboardData,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentThreadId, OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
    VIRTUAL_KEY, VK_C, VK_CONTROL, VK_LCONTROL, VK_LEFT, VK_LMENU, VK_LSHIFT, VK_MENU, VK_RCONTROL,
    VK_RMENU, VK_RSHIFT, VK_SHIFT, VK_V,
};
use windows_sys::Win32::UI::Input::{
    GetRawInputData, RegisterRawInputDevices, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER,
    RIDEV_INPUTSINK, RID_INPUT, RIM_TYPEKEYBOARD,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DispatchMessageW, GetForegroundWindow,
    GetMessageW, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, LoadCursorW,
    PostQuitMessage, PostThreadMessageW, RegisterClassW, SetWindowsHookExW, TranslateMessage,
    UnhookWindowsHookEx, CS_HREDRAW, CS_VREDRAW, HWND_MESSAGE, IDC_ARROW, KBDLLHOOKSTRUCT,
    LLKHF_UP, MSG, WH_KEYBOARD_LL, WM_APP, WM_DESTROY, WM_INPUT, WM_KEYDOWN, WM_KEYUP,
    WM_SYSKEYDOWN, WM_SYSKEYUP, WNDCLASSW,
};

#[allow(unused_imports)]
use rusty_switcher_core::{
    convert_keyboard_layout, convert_keyboard_layout_with_target, swap_case, LayoutTarget,
};

static EVENT_ID: AtomicU64 = AtomicU64::new(1);
static STOPPING: AtomicBool = AtomicBool::new(false);
static MAIN_THREAD_ID: AtomicU32 = AtomicU32::new(0);
static SYNTHETIC_UNTIL_MS: AtomicU64 = AtomicU64::new(0);
static ACTION_IN_PROGRESS: AtomicBool = AtomicBool::new(false);
static STATE: OnceLock<Mutex<DaemonState>> = OnceLock::new();
static LAYOUT_HELPER: OnceLock<Option<LayoutHelperClient>> = OnceLock::new();
static LAYOUT_QUEUE: OnceLock<std::sync::mpsc::Sender<LayoutRequest>> = OnceLock::new();

enum LayoutRequest {
    Toggle(ActiveWindow),
    Set(LayoutTarget, ActiveWindow),
}

const CLASS_NAME: &str = "RustyWinRdpWindow";
const WM_STOP_DAEMON: u32 = WM_APP + 0x26;
const BREAK_MAKE_CODE: u16 = 0x045;
const BREAK_RDP_VKEY: u16 = 0xFF;
const LEFT_CTRL_MAKE_CODE: u16 = 0x01D;
const CONTROL_VKEY: u16 = 0x11;
const RI_KEY_E0: u16 = 0x0002;
const LEFT_CTRL_TAP_MIN_MS: u128 = 70;
const LEFT_CTRL_TAP_MAX_MS: u128 = 280;
const BREAK_DEBOUNCE_MS: u128 = 120;
const BREAK_STUCK_RESET_MS: u128 = 1_000;
const SYNTHETIC_EXTRA_INFO: usize = 0x5542_3236_5053_0001;
const SYNTHETIC_GRACE_MS: u64 = 500;
const KEY_DELAY_MS: u64 = 4;
const COPY_TIMEOUT_MS: u64 = 1_500;
const COPY_RETRY_COUNT: usize = 1;
const CLIPBOARD_SETTLE_MS: u64 = 35;
const PASTE_SETTLE_MS: u64 = 100;
const SELECT_PREVIOUS_WORD_DELAY_MS: u64 = 35;
const MODIFIER_RELEASE_TIMEOUT_MS: u64 = 700;
const DEFERRED_MODIFIER_RELEASE_TIMEOUT_MS: u64 = 2_500;
const CLIPBOARD_RETRY_MS: u64 = 10;
const CF_UNICODETEXT: u32 = 13;
const DEFAULT_LAYOUT_HELPER_TIMEOUT_MS: u64 = 500;

#[derive(serde::Deserialize, Default, Clone, Debug)]
#[allow(dead_code)]
struct RdpConfig {
    #[serde(default)]
    helper: HelperConfig,
    #[serde(default)]
    daemon: DaemonConfig,
}

#[derive(serde::Deserialize, Default, Clone, Debug)]
#[allow(dead_code)]
struct HelperConfig {
    url: Option<String>,
    host: Option<String>,
    port: Option<u16>,
    token: Option<String>,
    timeout_ms: Option<u64>,
}

#[derive(serde::Deserialize, Default, Clone, Debug)]
#[allow(dead_code)]
struct DaemonConfig {
    enable_lctrl_toggle: Option<bool>,
    title_extra: Option<String>,
    log_dir: Option<String>,
    log_level: Option<String>,
}

static CONFIG: OnceLock<RdpConfig> = OnceLock::new();

fn init_config(config_path: Option<&str>) -> Result<()> {
    let mut config = RdpConfig::default();

    let path_to_load = if let Some(path) = config_path {
        Some(std::path::PathBuf::from(path))
    } else {
        let default_path = std::path::PathBuf::from("config/rusty-win-rdp.local.toml");
        if default_path.exists() {
            Some(default_path)
        } else {
            None
        }
    };

    if let Some(path) = path_to_load {
        let content = std::fs::read_to_string(&path)
            .with_context(|| format!("failed to read config file at {:?}", path))?;
        config = toml::from_str(&content)
            .with_context(|| format!("failed to parse TOML config at {:?}", path))?;
        println!("Loaded config from {:?}", path);
    } else {
        println!("No config file loaded, using environment variables and defaults.");
    }

    CONFIG
        .set(config)
        .map_err(|_| anyhow::anyhow!("config already initialized"))?;
    Ok(())
}

fn get_config() -> &'static RdpConfig {
    CONFIG.get().unwrap_or_else(|| {
        static DEFAULT: OnceLock<RdpConfig> = OnceLock::new();
        DEFAULT.get_or_init(RdpConfig::default)
    })
}

#[derive(Default, Debug)]
struct DaemonState {
    break_is_down: bool,
    last_break_intent_ms: u128,
    lctrl: LeftCtrlState,
}

#[derive(Default, Debug)]
struct LeftCtrlState {
    down: bool,
    candidate: bool,
    down_ms: u128,
    started_in_target: bool,
}

#[derive(Clone)]
struct ActiveWindow {
    pid: u32,
    process: String,
    title: String,
    is_target: bool,
}

#[derive(Clone, Copy)]
struct Modifiers {
    left_shift: bool,
    right_shift: bool,
    shift: bool,
    left_ctrl: bool,
    right_ctrl: bool,
    ctrl: bool,
    left_alt: bool,
    right_alt: bool,
    alt: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BreakIntent {
    PreviousWord,
    ConvertSelectionLayout,
    SwapSelectionCase,
    UnmappedChord,
}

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

    init_config(config_path.as_deref())?;

    STATE
        .set(Mutex::new(DaemonState::default()))
        .expect("state initialized once");

    let (tx, rx) = std::sync::mpsc::channel::<LayoutRequest>();
    LAYOUT_QUEUE.set(tx).expect("layout queue initialized once");

    std::thread::spawn(move || {
        while let Ok(req) = rx.recv() {
            match req {
                LayoutRequest::Toggle(active) => {
                    toggle_layout_via_helper_sync(&active);
                }
                LayoutRequest::Set(layout, active) => {
                    set_layout_via_helper_sync(layout, &active);
                }
            }
        }
    });

    println!("rusty-win-rdp: Raw Input + WH_KEYBOARD_LL daemon");
    println!("mode: active Break-family actions");
    println!("target: mstsc.exe title contains Ubuntu, :3389, or custom pattern from RUSTY_WIN_RDP_TITLE_EXTRA");
    println!("test: Break, Shift+Break, Alt+Break, clean Left Ctrl tap");
    println!("note: clipboard restore is Unicode-text only in this MVP");
    println!("{}", layout_helper_startup_message());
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

        let mut msg: MSG = std::mem::zeroed();
        while !STOPPING.load(Ordering::SeqCst) {
            let rc = GetMessageW(&mut msg, null_mut(), 0, 0);
            if rc == -1 {
                let err = GetLastError();
                let _ = UnhookWindowsHookEx(hook);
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
        handle_hook_key(wparam as u32, kb.vkCode as u16, kb.flags, kb.dwExtraInfo);
    }

    CallNextHookEx(null_mut(), code, wparam, lparam)
}

fn handle_hook_key(message: u32, vk: u16, flags: u32, extra_info: usize) {
    if extra_info == SYNTHETIC_EXTRA_INFO || in_synthetic_window() {
        return;
    }

    let is_down = matches!(message, WM_KEYDOWN | WM_SYSKEYDOWN) && flags & LLKHF_UP == 0;
    let is_up = matches!(message, WM_KEYUP | WM_SYSKEYUP) || flags & LLKHF_UP != 0;

    if !is_down && !is_up {
        return;
    }

    let active = unsafe { active_window() };
    let now = now_ms();

    if vk == VK_LCONTROL {
        if is_down {
            begin_lctrl_candidate(&active, now, "hook_lctrl_down");
        } else if is_up {
            finish_lctrl_candidate(&active, now, "hook_lctrl_tap");
        }
        return;
    }

    if is_down {
        cancel_lctrl_candidate(&active, &format!("hook_vk=0x{vk:02X}"));
    }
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
    let physical_device = !raw.header.hDevice.is_null();
    let raw_left_ctrl = keyboard.MakeCode == LEFT_CTRL_MAKE_CODE
        && keyboard.VKey == CONTROL_VKEY
        && (keyboard.Flags & RI_KEY_E0) == 0;
    let physical_rdp_break =
        physical_device && keyboard.MakeCode == BREAK_MAKE_CODE && keyboard.VKey == BREAK_RDP_VKEY;
    let synthetic_window = in_synthetic_window();

    if raw_left_ctrl {
        if synthetic_window {
            return Ok(());
        }

        let active = active_window();
        let now = now_ms();
        if is_down {
            begin_lctrl_candidate(&active, now, "raw_lctrl_down");
        } else {
            finish_lctrl_candidate(&active, now, "raw_lctrl_tap");
        }
        return Ok(());
    }

    if is_down && !synthetic_window {
        let active = active_window();
        cancel_lctrl_candidate(
            &active,
            &format!(
                "raw_make=0x{:03X} raw_vkey=0x{:02X}",
                keyboard.MakeCode, keyboard.VKey
            ),
        );
    }

    if !physical_rdp_break {
        return Ok(());
    }

    let active = active_window();
    let mods = modifier_snapshot();

    if !active.is_target {
        if !is_up {
            log_detail(
                "ignored",
                "break_outside_target",
                &active,
                &format!(
                    "make=0x{:03X} vkey=0x{:02X} mods={}",
                    keyboard.MakeCode,
                    keyboard.VKey,
                    mods.compact()
                ),
            );
        }
        return Ok(());
    }

    let mut action_to_run = None;
    with_state(|state| {
        if is_up {
            state.break_is_down = false;
            return;
        }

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

        if state.lctrl.down && state.lctrl.candidate {
            state.lctrl.candidate = false;
        }

        let intent = classify_break_intent(mods);
        match intent {
            BreakIntent::PreviousWord => {
                log_intent(
                    "break_previous_word",
                    "raw_break",
                    &active,
                    &format!("mods={}", mods.compact()),
                );
                action_to_run = Some(BreakIntent::PreviousWord);
            }
            BreakIntent::ConvertSelectionLayout => {
                log_intent(
                    "convert_selection_layout",
                    "raw_shift_break",
                    &active,
                    &format!("mods={}", mods.compact()),
                );
                action_to_run = Some(BreakIntent::ConvertSelectionLayout);
            }
            BreakIntent::SwapSelectionCase => {
                log_intent(
                    "swap_selection_case",
                    "raw_alt_break",
                    &active,
                    &format!("mods={}", mods.compact()),
                );
                action_to_run = Some(BreakIntent::SwapSelectionCase);
            }
            BreakIntent::UnmappedChord => log_detail(
                "ignored",
                "break_unmapped_chord",
                &active,
                &format!("mods={}", mods.compact()),
            ),
        }
    });

    if let Some(intent) = action_to_run {
        start_break_action(intent, &active);
    }

    Ok(())
}

fn begin_lctrl_candidate(active: &ActiveWindow, now: u128, source: &str) {
    with_state(|state| {
        if !state.lctrl.down {
            state.lctrl.down = true;
            state.lctrl.candidate = active.is_target;
            state.lctrl.down_ms = now;
            state.lctrl.started_in_target = active.is_target;
            if active.is_target {
                log_detail("state", "lctrl_down_candidate", active, source);
            }
        }
    });
}

fn finish_lctrl_candidate(active: &ActiveWindow, now: u128, source: &str) {
    let mut should_toggle_layout = false;

    with_state(|state| {
        let elapsed = now.saturating_sub(state.lctrl.down_ms);
        let should_switch = state.lctrl.down
            && state.lctrl.candidate
            && state.lctrl.started_in_target
            && active.is_target
            && (LEFT_CTRL_TAP_MIN_MS..=LEFT_CTRL_TAP_MAX_MS).contains(&elapsed);

        if should_switch {
            log_intent(
                "switch_layout_left_ctrl",
                source,
                active,
                &format!("elapsed_ms={elapsed}"),
            );
            should_toggle_layout = true;
        } else if state.lctrl.down && state.lctrl.started_in_target {
            log_detail(
                "state",
                "lctrl_not_clean_tap",
                active,
                &format!(
                    "source={source} candidate={} elapsed_ms={elapsed} up_target={}",
                    state.lctrl.candidate, active.is_target
                ),
            );
        }

        state.lctrl = LeftCtrlState::default();
    });

    if should_toggle_layout {
        if lctrl_toggle_enabled() {
            toggle_layout_via_helper(active);
        } else {
            log_detail(
                "layout",
                "layout_toggle_disabled",
                active,
                "set RUSTY_WIN_RDP_ENABLE_LCTRL_TOGGLE=1 after false-positive testing",
            );
        }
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

fn classify_break_intent(mods: Modifiers) -> BreakIntent {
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

#[derive(Clone, Copy)]
enum TransformMode {
    Layout,
    Case,
}

struct ActionReport {
    mode: &'static str,
    chars: usize,
    changed: bool,
    target_layout: Option<LayoutTarget>,
    elapsed_ms: u128,
}

fn start_break_action(intent: BreakIntent, active: &ActiveWindow) {
    if ACTION_IN_PROGRESS.swap(true, Ordering::SeqCst) {
        log_detail(
            "action",
            "break_action_ignored_busy",
            active,
            "previous action is still running",
        );
        return;
    }

    let active = active.clone();
    thread::spawn(move || {
        run_break_action(intent, &active);
        with_state(|state| {
            state.break_is_down = false;
        });
        ACTION_IN_PROGRESS.store(false, Ordering::SeqCst);
    });
}

fn run_break_action(intent: BreakIntent, active: &ActiveWindow) {
    let modifier_release_timeout_ms = match intent {
        BreakIntent::PreviousWord => MODIFIER_RELEASE_TIMEOUT_MS,
        BreakIntent::ConvertSelectionLayout | BreakIntent::SwapSelectionCase => {
            DEFERRED_MODIFIER_RELEASE_TIMEOUT_MS
        }
        BreakIntent::UnmappedChord => MODIFIER_RELEASE_TIMEOUT_MS,
    };

    let result = match intent {
        BreakIntent::PreviousWord => {
            transform_selected_text(TransformMode::Layout, true, modifier_release_timeout_ms)
        }
        BreakIntent::ConvertSelectionLayout => {
            transform_selected_text(TransformMode::Layout, false, modifier_release_timeout_ms)
        }
        BreakIntent::SwapSelectionCase => {
            transform_selected_text(TransformMode::Case, false, modifier_release_timeout_ms)
        }
        BreakIntent::UnmappedChord => return,
    };

    match result {
        Ok(report) => {
            log_detail(
                "action",
                "break_action_ok",
                active,
                &format!(
                    "mode={} chars={} changed={} target_layout={} elapsed_ms={}",
                    report.mode,
                    report.chars,
                    report.changed,
                    report
                        .target_layout
                        .map(|layout| layout.as_str())
                        .unwrap_or("none"),
                    report.elapsed_ms
                ),
            );

            if let Some(layout) = report.target_layout {
                set_layout_via_helper(layout, active);
            }
        }
        Err(err) => log_detail("action", "break_action_failed", active, &err.to_string()),
    }
}

fn transform_selected_text(
    mode: TransformMode,
    select_previous_word: bool,
    modifier_release_timeout_ms: u64,
) -> Result<ActionReport> {
    let started = now_ms();
    if !wait_modifiers_released(modifier_release_timeout_ms) {
        bail!("modifier keys still down after {modifier_release_timeout_ms} ms");
    }

    let saved_text = read_clipboard_unicode_text().context("save clipboard text")?;
    let result = transform_selected_text_inner(mode, select_previous_word, started);
    if let Err(err) = restore_clipboard_text(saved_text) {
        return match result {
            Ok(_) => Err(err).context("restore clipboard text"),
            Err(original) => {
                Err(original).context(format!("also failed to restore clipboard: {err}"))
            }
        };
    }

    result
}

fn transform_selected_text_inner(
    mode: TransformMode,
    select_previous_word: bool,
    started: u128,
) -> Result<ActionReport> {
    if select_previous_word {
        send_select_previous_word().context("select previous word")?;
        sleep(Duration::from_millis(SELECT_PREVIOUS_WORD_DELAY_MS));
    }

    let original = copy_selected_text_with_retry().context("copy selected text")?;
    if original.is_empty() {
        bail!("clipboard text is empty");
    }

    let (transformed, target_layout) = match mode {
        TransformMode::Layout => {
            let (text, target) = convert_keyboard_layout_with_target(&original);
            (text, Some(target))
        }
        TransformMode::Case => (swap_case(&original), None),
    };
    let changed = original != transformed;

    set_clipboard_unicode_text(&transformed).context("set transformed clipboard text")?;
    sleep(Duration::from_millis(CLIPBOARD_SETTLE_MS));
    send_ctrl_chord(VK_V).context("paste transformed text")?;
    sleep(Duration::from_millis(PASTE_SETTLE_MS));

    Ok(ActionReport {
        mode: match mode {
            TransformMode::Layout => "layout",
            TransformMode::Case => "case",
        },
        chars: original.chars().count(),
        changed,
        target_layout: target_layout.filter(|_| changed),
        elapsed_ms: now_ms().saturating_sub(started),
    })
}

#[derive(Clone)]
struct LayoutHelperClient {
    host: String,
    port: u16,
    token: String,
    timeout: Duration,
}

struct LayoutHelperResponse {
    status: u16,
    body: String,
}

impl LayoutHelperClient {
    fn from_env() -> Result<Option<Self>> {
        let config = get_config();

        let (host, port) = if let Ok(url) = std::env::var("RUSTY_WIN_RDP_LAYOUT_HELPER_URL") {
            if url.trim().is_empty() {
                return Ok(None);
            }
            parse_http_base_url(&url)?
        } else if let Some(ref url) = config.helper.url {
            if url.trim().is_empty() {
                return Ok(None);
            }
            parse_http_base_url(url)?
        } else if let Some(ref host) = config.helper.host {
            let port = config.helper.port.unwrap_or(80);
            (host.clone(), port)
        } else {
            return Ok(None);
        };

        let token = if let Ok(token) = std::env::var("RUSTY_WIN_RDP_LAYOUT_HELPER_TOKEN") {
            token
        } else if let Ok(token) = std::env::var("UBUNTU_LAYOUT_HELPER_TOKEN") {
            token
        } else if let Some(ref token) = config.helper.token {
            token.clone()
        } else {
            bail!("layout helper token is required (set RUSTY_WIN_RDP_LAYOUT_HELPER_TOKEN or in config)");
        };

        if token.trim().is_empty() {
            bail!("layout helper token is empty");
        }

        let timeout_ms = if let Ok(raw) = std::env::var("RUSTY_WIN_RDP_LAYOUT_HELPER_TIMEOUT_MS") {
            raw.parse::<u64>()
                .context("failed to parse RUSTY_WIN_RDP_LAYOUT_HELPER_TIMEOUT_MS")?
        } else if let Some(ms) = config.helper.timeout_ms {
            ms
        } else {
            DEFAULT_LAYOUT_HELPER_TIMEOUT_MS
        };

        Ok(Some(Self {
            host,
            port,
            token,
            timeout: Duration::from_millis(timeout_ms),
        }))
    }

    fn post_layout(&self, layout: LayoutTarget) -> Result<LayoutHelperResponse> {
        self.post(&format!("/layout/{}", layout.as_str()))
    }

    fn post_toggle(&self) -> Result<LayoutHelperResponse> {
        self.post("/layout/toggle")
    }

    fn post(&self, path: &str) -> Result<LayoutHelperResponse> {
        let address = format!("{}:{}", self.host, self.port);
        let mut addrs: Vec<_> = address
            .to_socket_addrs()
            .with_context(|| format!("resolve layout helper address {address}"))?
            .collect();

        if addrs.is_empty() {
            bail!("no socket addresses resolved for {address}");
        }

        // Prioritize IPv4 addresses to avoid timeouts on unconfigured/link-local IPv6 interfaces
        addrs.sort_by_key(|addr| !addr.is_ipv4());

        let mut stream = None;
        let mut last_err = None;

        for addr in &addrs {
            match TcpStream::connect_timeout(addr, self.timeout) {
                Ok(s) => {
                    stream = Some(s);
                    break;
                }
                Err(e) => {
                    last_err = Some(e);
                }
            }
        }

        let mut stream = match stream {
            Some(s) => s,
            None => {
                let err_msg = last_err
                    .map(|e| e.to_string())
                    .unwrap_or_else(|| "no addresses connected".to_string());
                bail!(
                    "connect layout helper failed (tried {} addresses): {err_msg}",
                    addrs.len()
                );
            }
        };

        stream.set_read_timeout(Some(self.timeout)).ok();
        stream.set_write_timeout(Some(self.timeout)).ok();

        let host_header = format!("{}:{}", self.host, self.port);
        let request = format!(
            "POST {path} HTTP/1.1\r\n\
             Host: {host_header}\r\n\
             Authorization: Bearer {}\r\n\
             Content-Length: 0\r\n\
             Connection: close\r\n\
             \r\n",
            self.token
        );

        stream
            .write_all(request.as_bytes())
            .context("write layout helper request")?;

        let mut raw = String::new();
        stream
            .read_to_string(&mut raw)
            .context("read layout helper response")?;
        parse_http_response(&raw)
    }
}

fn layout_helper() -> Option<&'static LayoutHelperClient> {
    LAYOUT_HELPER
        .get_or_init(|| match LayoutHelperClient::from_env() {
            Ok(client) => client,
            Err(err) => {
                eprintln!("{} | layout_helper_config_error | {err}", stamp());
                None
            }
        })
        .as_ref()
}

fn layout_helper_startup_message() -> String {
    match layout_helper() {
        Some(client) => format!(
            "layout helper: enabled at http://{}:{}",
            client.host, client.port
        ),
        None => {
            "layout helper: disabled; set RUSTY_WIN_RDP_LAYOUT_HELPER_URL and token".to_string()
        }
    }
}

fn set_layout_via_helper(layout: LayoutTarget, active: &ActiveWindow) {
    if let Some(tx) = LAYOUT_QUEUE.get() {
        let _ = tx.send(LayoutRequest::Set(layout, active.clone()));
    }
}

fn toggle_layout_via_helper(active: &ActiveWindow) {
    if let Some(tx) = LAYOUT_QUEUE.get() {
        let _ = tx.send(LayoutRequest::Toggle(active.clone()));
    }
}

fn set_layout_via_helper_sync(layout: LayoutTarget, active: &ActiveWindow) {
    let Some(client) = layout_helper() else {
        log_detail(
            "layout",
            "layout_set_skipped",
            active,
            &format!("target={} reason=helper_disabled", layout.as_str()),
        );
        return;
    };

    match client.post_layout(layout) {
        Ok(response) if (200..300).contains(&response.status) => log_detail(
            "layout",
            "layout_set_ok",
            active,
            &format!(
                "target={} status={} body={}",
                layout.as_str(),
                response.status,
                compact_http_body(&response.body)
            ),
        ),
        Ok(response) => log_detail(
            "layout",
            "layout_set_failed",
            active,
            &format!(
                "target={} status={} body={}",
                layout.as_str(),
                response.status,
                compact_http_body(&response.body)
            ),
        ),
        Err(err) => log_detail(
            "layout",
            "layout_set_failed",
            active,
            &format!("target={} error={err}", layout.as_str()),
        ),
    }
}

fn toggle_layout_via_helper_sync(active: &ActiveWindow) {
    let Some(client) = layout_helper() else {
        log_detail(
            "layout",
            "layout_toggle_skipped",
            active,
            "reason=helper_disabled",
        );
        return;
    };

    match client.post_toggle() {
        Ok(response) if (200..300).contains(&response.status) => log_detail(
            "layout",
            "layout_toggle_ok",
            active,
            &format!(
                "status={} body={}",
                response.status,
                compact_http_body(&response.body)
            ),
        ),
        Ok(response) => log_detail(
            "layout",
            "layout_toggle_failed",
            active,
            &format!(
                "status={} body={}",
                response.status,
                compact_http_body(&response.body)
            ),
        ),
        Err(err) => log_detail("layout", "layout_toggle_failed", active, &err.to_string()),
    }
}

fn lctrl_toggle_enabled() -> bool {
    if let Ok(raw) = std::env::var("RUSTY_WIN_RDP_ENABLE_LCTRL_TOGGLE") {
        return matches!(
            raw.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        );
    }
    if let Some(flag) = get_config().daemon.enable_lctrl_toggle {
        return flag;
    }
    true // По умолчанию включено
}

fn parse_http_base_url(url: &str) -> Result<(String, u16)> {
    let stripped = url
        .trim()
        .strip_prefix("http://")
        .context("only http:// layout helper URLs are supported")?;
    let authority = stripped.split('/').next().unwrap_or(stripped);
    if authority.is_empty() {
        bail!("layout helper URL host is empty");
    }

    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if !host.is_empty() => {
            let port = port
                .parse::<u16>()
                .with_context(|| format!("invalid layout helper port in {url}"))?;
            (host.to_string(), port)
        }
        _ => (authority.to_string(), 80),
    };

    Ok((host, port))
}

fn parse_http_response(raw: &str) -> Result<LayoutHelperResponse> {
    let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((raw, ""));
    let status_line = head.lines().next().context("missing HTTP status line")?;
    let mut parts = status_line.split_whitespace();
    let _version = parts.next().context("missing HTTP version")?;
    let status = parts
        .next()
        .context("missing HTTP status code")?
        .parse::<u16>()
        .context("invalid HTTP status code")?;

    Ok(LayoutHelperResponse {
        status,
        body: body.to_string(),
    })
}

fn compact_http_body(body: &str) -> String {
    let compact = body
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect::<String>();
    if compact.chars().count() > 240 {
        format!("{}...", compact.chars().take(240).collect::<String>())
    } else {
        compact
    }
}

fn copy_selected_text_with_retry() -> Result<String> {
    for attempt in 1..=COPY_RETRY_COUNT {
        clear_clipboard()
            .with_context(|| format!("clear clipboard before copy attempt {attempt}"))?;
        send_ctrl_chord(VK_C).with_context(|| format!("send Ctrl+C attempt {attempt}"))?;

        if let Some(text) = wait_clipboard_text(COPY_TIMEOUT_MS)? {
            if !text.is_empty() {
                return Ok(text);
            }
        }
    }

    bail!("clipboard text did not arrive after {COPY_RETRY_COUNT} attempts")
}

fn wait_clipboard_text(timeout_ms: u64) -> Result<Option<String>> {
    let deadline = now_ms().saturating_add(timeout_ms as u128);

    while now_ms() <= deadline {
        if let Some(text) = read_clipboard_unicode_text()? {
            return Ok(Some(text));
        }
        sleep(Duration::from_millis(CLIPBOARD_RETRY_MS));
    }

    Ok(None)
}

fn restore_clipboard_text(saved_text: Option<String>) -> Result<()> {
    match saved_text {
        Some(text) => set_clipboard_unicode_text(&text),
        None => clear_clipboard(),
    }
}

fn wait_modifiers_released(timeout_ms: u64) -> bool {
    let deadline = now_ms().saturating_add(timeout_ms as u128);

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

fn send_select_previous_word() -> Result<()> {
    send_key_down(VK_LCONTROL)?;
    send_key_down(VK_LSHIFT)?;
    send_key_tap(VK_LEFT)?;
    send_key_up(VK_LSHIFT)?;
    send_key_up(VK_LCONTROL)?;
    Ok(())
}

fn send_ctrl_chord(key: VIRTUAL_KEY) -> Result<()> {
    send_key_down(VK_LCONTROL)?;
    send_key_tap(key)?;
    send_key_up(VK_LCONTROL)?;
    Ok(())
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

fn mark_synthetic_window(duration_ms: u64) {
    let until = now_ms().saturating_add(duration_ms as u128) as u64;
    SYNTHETIC_UNTIL_MS.store(until, Ordering::SeqCst);
}

fn in_synthetic_window() -> bool {
    let until = SYNTHETIC_UNTIL_MS.load(Ordering::SeqCst) as u128;
    until != 0 && now_ms() <= until
}

fn read_clipboard_unicode_text() -> Result<Option<String>> {
    let _guard = ClipboardGuard::open()?;
    unsafe {
        if IsClipboardFormatAvailable(CF_UNICODETEXT) == 0 {
            return Ok(None);
        }

        let handle = GetClipboardData(CF_UNICODETEXT);
        if handle.is_null() {
            bail!(
                "GetClipboardData(CF_UNICODETEXT) failed: {}",
                GetLastError()
            );
        }

        let size_bytes = GlobalSize(handle as HGLOBAL);
        let ptr = GlobalLock(handle as HGLOBAL) as *const u16;
        if ptr.is_null() {
            bail!("GlobalLock clipboard text failed: {}", GetLastError());
        }

        let max_units = size_bytes / std::mem::size_of::<u16>();
        let slice = std::slice::from_raw_parts(ptr, max_units);
        let len = slice
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(max_units);
        let text = String::from_utf16_lossy(&slice[..len]);
        GlobalUnlock(handle as HGLOBAL);
        Ok(Some(text))
    }
}

fn set_clipboard_unicode_text(text: &str) -> Result<()> {
    let mut utf16: Vec<u16> = text.encode_utf16().collect();
    utf16.push(0);
    let bytes = utf16.len() * std::mem::size_of::<u16>();

    let _guard = ClipboardGuard::open()?;
    unsafe {
        if EmptyClipboard() == 0 {
            bail!("EmptyClipboard failed: {}", GetLastError());
        }

        let hmem = GlobalAlloc(GMEM_MOVEABLE, bytes);
        if hmem.is_null() {
            bail!("GlobalAlloc clipboard text failed: {}", GetLastError());
        }

        let ptr = GlobalLock(hmem) as *mut u16;
        if ptr.is_null() {
            GlobalFree(hmem);
            bail!("GlobalLock new clipboard text failed: {}", GetLastError());
        }

        std::ptr::copy_nonoverlapping(utf16.as_ptr(), ptr, utf16.len());
        GlobalUnlock(hmem);

        if SetClipboardData(CF_UNICODETEXT, hmem).is_null() {
            GlobalFree(hmem);
            bail!(
                "SetClipboardData(CF_UNICODETEXT) failed: {}",
                GetLastError()
            );
        }
    }

    Ok(())
}

fn clear_clipboard() -> Result<()> {
    let _guard = ClipboardGuard::open()?;
    unsafe {
        if EmptyClipboard() == 0 {
            bail!("EmptyClipboard failed: {}", GetLastError());
        }
    }
    Ok(())
}

struct ClipboardGuard;

impl ClipboardGuard {
    fn open() -> Result<Self> {
        let deadline = now_ms().saturating_add(500);
        loop {
            if unsafe { OpenClipboard(null_mut()) } != 0 {
                return Ok(Self);
            }

            if now_ms() > deadline {
                bail!("OpenClipboard failed: {}", unsafe { GetLastError() });
            }

            sleep(Duration::from_millis(CLIPBOARD_RETRY_MS));
        }
    }
}

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        unsafe {
            CloseClipboard();
        }
    }
}

fn with_state(f: impl FnOnce(&mut DaemonState)) {
    let lock = STATE.get().expect("state initialized");
    let mut state = lock.lock().expect("state lock poisoned");
    f(&mut state);
}

fn log_intent(action: &str, source: &str, active: &ActiveWindow, details: &str) {
    log_line("intent", action, source, active, details);
}

fn log_detail(kind: &str, action: &str, active: &ActiveWindow, details: &str) {
    log_line(kind, action, "", active, details);
}

fn log_line(kind: &str, action: &str, source: &str, active: &ActiveWindow, details: &str) {
    let source_part = if source.is_empty() {
        String::new()
    } else {
        format!(" source={source}")
    };
    let detail_part = if details.is_empty() {
        String::new()
    } else {
        format!(" {details}")
    };

    println!(
        "{} | {} | {} | {}{}{} active=pid={} proc=\"{}\" title=\"{}\"",
        stamp(),
        next_id(),
        kind,
        action,
        source_part,
        detail_part,
        active.pid,
        active.process,
        active.title
    );
}

fn next_id() -> u64 {
    EVENT_ID.fetch_add(1, Ordering::SeqCst)
}

fn stamp() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    format!("{:>10}.{:03}", now.as_secs(), now.subsec_millis())
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

unsafe fn modifier_snapshot() -> Modifiers {
    Modifiers {
        left_shift: is_key_down(VK_LSHIFT),
        right_shift: is_key_down(VK_RSHIFT),
        shift: is_key_down(VK_SHIFT),
        left_ctrl: is_key_down(VK_LCONTROL),
        right_ctrl: is_key_down(VK_RCONTROL),
        ctrl: is_key_down(VK_CONTROL),
        left_alt: is_key_down(VK_LMENU),
        right_alt: is_key_down(VK_RMENU),
        alt: is_key_down(VK_MENU),
    }
}

unsafe fn is_key_down(vk: u16) -> bool {
    (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0
}

impl Modifiers {
    fn compact(self) -> String {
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

fn bit(value: bool) -> u8 {
    if value {
        1
    } else {
        0
    }
}

unsafe fn active_window() -> ActiveWindow {
    let hwnd = GetForegroundWindow();
    if hwnd.is_null() {
        return ActiveWindow {
            pid: 0,
            process: "none".to_string(),
            title: String::new(),
            is_target: false,
        };
    }

    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, &mut pid);

    let title = window_title(hwnd);
    let process_path = process_path(pid).unwrap_or_else(|| format!("pid:{pid}"));
    let process = trim_path(&process_path);
    let is_target = is_target_rdp_window(&process, &title);

    ActiveWindow {
        pid,
        process,
        title,
        is_target,
    }
}

fn is_target_rdp_window(process: &str, title: &str) -> bool {
    if !process.eq_ignore_ascii_case("mstsc.exe") {
        return false;
    }

    let title_lower = title.to_ascii_lowercase();
    if title_lower.contains("ubuntu") || title_lower.contains(":3389") {
        return true;
    }

    if let Ok(extra) = std::env::var("RUSTY_WIN_RDP_TITLE_EXTRA") {
        let extra_lower = extra.trim().to_lowercase();
        if !extra_lower.is_empty() && title_lower.contains(&extra_lower) {
            return true;
        }
    } else if let Some(ref extra) = get_config().daemon.title_extra {
        let extra_lower = extra.trim().to_lowercase();
        if !extra_lower.is_empty() && title_lower.contains(&extra_lower) {
            return true;
        }
    }

    false
}

unsafe fn window_title(hwnd: HWND) -> String {
    let len = GetWindowTextLengthW(hwnd);
    if len <= 0 {
        return String::new();
    }

    let mut buf = vec![0u16; len as usize + 1];
    let copied = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
    String::from_utf16_lossy(&buf[..copied as usize])
}

unsafe fn process_path(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }

    let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
    if handle.is_null() {
        return None;
    }

    let mut buf = vec![0u16; MAX_PATH as usize * 4];
    let mut size = buf.len() as u32;
    let ok = QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut size);
    CloseHandle(handle);

    if ok == 0 || size == 0 {
        None
    } else {
        Some(String::from_utf16_lossy(&buf[..size as usize]))
    }
}

fn trim_path(path: &str) -> String {
    path.rsplit(['\\', '/']).next().unwrap_or(path).to_string()
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_en_to_ru_keyboard_layout() {
        assert_eq!(
            convert_keyboard_layout("ghbdtn"),
            "\u{043F}\u{0440}\u{0438}\u{0432}\u{0435}\u{0442}"
        );
    }

    #[test]
    fn reports_target_layout_after_keyboard_conversion() {
        let (ru_text, ru_target) = convert_keyboard_layout_with_target("ghbdtn");
        assert_eq!(ru_text, "\u{043F}\u{0440}\u{0438}\u{0432}\u{0435}\u{0442}");
        assert_eq!(ru_target, LayoutTarget::Ru);

        let (en_text, en_target) =
            convert_keyboard_layout_with_target("\u{0440}\u{0443}\u{0434}\u{0434}\u{0449}");
        assert_eq!(en_text, "hello");
        assert_eq!(en_target, LayoutTarget::En);
    }

    #[test]
    fn converts_ru_to_en_keyboard_layout() {
        assert_eq!(
            convert_keyboard_layout("\u{0440}\u{0443}\u{0434}\u{0434}\u{0449}"),
            "hello"
        );
    }

    #[test]
    fn swaps_case_for_latin_and_cyrillic() {
        assert_eq!(swap_case("Ab\u{0412}\u{0433}1"), "aB\u{0432}\u{0413}1");
    }

    #[test]
    fn parses_layout_helper_http_url() {
        assert_eq!(
            parse_http_base_url("http://127.0.0.1:8765").unwrap(),
            ("127.0.0.1".to_string(), 8765)
        );
        assert_eq!(
            parse_http_base_url("http://ubuntu-host").unwrap(),
            ("ubuntu-host".to_string(), 80)
        );
        assert!(parse_http_base_url("https://ubuntu-host:8765").is_err());
    }

    #[test]
    fn parses_layout_helper_http_response() {
        let response = parse_http_response(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{\"ok\":true}",
        )
        .unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(response.body, "{\"ok\":true}");
    }
}
