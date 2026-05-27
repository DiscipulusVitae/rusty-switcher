use std::sync::atomic::Ordering;
use std::sync::{Mutex, OnceLock};
use std::thread;

use anyhow::{bail, Context, Result};

use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyState, MapVirtualKeyExW, ToUnicodeEx, HKL, MAPVK_VK_TO_VSC, VK_BACK,
    VK_CAPITAL, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LCONTROL, VK_LEFT,
    VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU, VK_NEXT, VK_PRIOR, VK_RCONTROL, VK_RETURN, VK_RIGHT,
    VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};

use crate::active_window::active_window;
use crate::config::{active_actions_enabled, typed_retype_method, typed_text_logging_enabled};
use crate::keyboard::{
    modifier_snapshot, send_backspaces, send_physical_text, send_unicode_text,
    wait_modifiers_released, MODIFIER_RELEASE_TIMEOUT_MS,
};
use crate::layout::{effective_layout_snapshot, load_layout_hkl, set_active_window_layout};
use crate::logging::log_detail;
use crate::transforms::convert_keyboard_layout_with_target;
use crate::types::{ActiveWindow, BreakIntent, Modifiers, TypedRetypeMethod};
use crate::util::{bit, now_ms};
use crate::ACTION_IN_PROGRESS;

const MAX_WORD_CHARS: usize = 80;
const TO_UNICODE_NO_STATE_CHANGE: u32 = 4;

static TYPED_STATE: OnceLock<Mutex<TypedBufferState>> = OnceLock::new();

#[derive(Default)]
struct TypedBufferState {
    target: Option<TargetKey>,
    current_word: String,
    previous_word: String,
}

#[derive(Clone, PartialEq, Eq)]
struct TargetKey {
    hwnd: usize,
    focus_hwnd: usize,
    pid: u32,
    thread_id: u32,
}

#[derive(Clone)]
struct TypedBreakPlan {
    target: TargetKey,
    word: String,
    replacement: String,
    target_layout: crate::transforms::LayoutTarget,
    erase_chars: usize,
}

struct TypedActionReport {
    chars: usize,
    changed: bool,
    target_layout: crate::transforms::LayoutTarget,
    wait_modifiers_ms: u128,
    layout_set_ms: u128,
    erase_ms: u128,
    retype_ms: u128,
    total_ms: u128,
    method: TypedRetypeMethod,
}

pub(crate) fn init_typed_buffer_state() {
    TYPED_STATE
        .set(Mutex::new(TypedBufferState::default()))
        .ok()
        .expect("typed buffer state initialized once");
}

pub(crate) fn handle_typed_buffer_key_down(
    vk: u16,
    scan_code: u32,
    active: &ActiveWindow,
    mods: Modifiers,
) {
    if !active.is_target {
        return;
    }

    with_typed_state(|state| {
        reset_if_target_changed(state, active);

        if is_ignored_modifier(vk) {
            return;
        }

        if has_text_hostile_modifier(vk, mods) {
            clear_words(state);
            log_buffer_event("typed_buffer_reset", active, "reason=ctrl_alt_chord", state);
            return;
        }

        if vk == VK_BACK {
            state.current_word.pop();
            log_buffer_event("typed_buffer_backspace", active, "", state);
            return;
        }

        if is_destructive_or_navigation(vk) {
            clear_words(state);
            log_buffer_event(
                "typed_buffer_reset",
                active,
                "reason=navigation_or_destructive",
                state,
            );
            return;
        }

        if is_boundary_key(vk) {
            close_current_word(state);
            log_buffer_event(
                "typed_buffer_boundary",
                active,
                &format!("vk=0x{vk:02X}"),
                state,
            );
            return;
        }

        let effective_layout = effective_layout_snapshot(active);
        let Some(text) = (unsafe { key_to_text(vk, scan_code, effective_layout.hkl) }) else {
            return;
        };

        for ch in text.chars() {
            if ch.is_control() || ch.is_whitespace() {
                close_current_word(state);
                log_buffer_event(
                    "typed_buffer_boundary",
                    active,
                    "source=unicode_space",
                    state,
                );
            } else if is_word_char(ch) {
                state.current_word.push(ch);
                trim_current_word(state);
                log_buffer_event(
                    "typed_buffer_push",
                    active,
                    &char_details(ch, active.layout.hkl, effective_layout.hkl),
                    state,
                );
            } else {
                close_current_word(state);
                log_buffer_event(
                    "typed_buffer_punctuation",
                    active,
                    &char_details(ch, active.layout.hkl, effective_layout.hkl),
                    state,
                );
            }
        }
    });
}

pub(crate) fn typed_break_dry_run(intent: BreakIntent, active: &ActiveWindow) {
    if intent != BreakIntent::PreviousWord {
        log_detail(
            "typed",
            "typed_break_ignored",
            active,
            &format!("intent={}", intent.as_str()),
        );
        return;
    }

    with_typed_state(|state| {
        reset_if_target_changed(state, active);

        let word = if state.current_word.is_empty() {
            state.previous_word.clone()
        } else {
            state.current_word.clone()
        };

        if word.is_empty() {
            log_detail("typed", "typed_break_dry_run_empty", active, "word_chars=0");
            return;
        }

        let (candidate, target_layout) = convert_keyboard_layout_with_target(&word);
        let changed = candidate != word;
        let mut details = format!(
            "word_chars={} erase_chars={} changed={} target_layout={} word_shape={} candidate_shape={}",
            word.chars().count(),
            word.chars().count(),
            if changed { 1 } else { 0 },
            target_layout.as_str(),
            text_shape(&word),
            text_shape(&candidate)
        );
        if typed_text_logging_enabled() {
            details.push_str(&format!(
                " word_text=\"{}\" candidate_text=\"{}\"",
                escape_for_log(&word),
                escape_for_log(&candidate)
            ));
        }
        log_detail("typed", "typed_break_dry_run", active, &details);
    });
}

pub(crate) fn handle_typed_break(intent: BreakIntent, active: &ActiveWindow) {
    if !active_actions_enabled() {
        typed_break_dry_run(intent, active);
        return;
    }

    if intent != BreakIntent::PreviousWord {
        log_detail(
            "typed",
            "typed_break_ignored",
            active,
            &format!(
                "intent={} active=1 reason=selected_text_backend_not_in_typed_mode",
                intent.as_str()
            ),
        );
        return;
    }

    if ACTION_IN_PROGRESS.swap(true, Ordering::SeqCst) {
        log_detail(
            "typed_action",
            "typed_action_ignored_busy",
            active,
            "previous typed action is still running",
        );
        return;
    }

    let plan = snapshot_typed_break_plan(active);
    let Some(plan) = plan else {
        ACTION_IN_PROGRESS.store(false, Ordering::SeqCst);
        return;
    };

    let active = active.clone();
    let method = typed_retype_method();
    thread::spawn(move || run_typed_break_worker(active, plan, method));
}

pub(crate) fn reset_typed_buffer_for_event(active: &ActiveWindow, reason: &str) {
    if !active.is_target {
        return;
    }
    with_typed_state(|state| {
        reset_if_target_changed(state, active);
        clear_words(state);
        log_buffer_event(
            "typed_buffer_reset",
            active,
            &format!("reason={reason}"),
            state,
        );
    });
}

fn with_typed_state<T>(f: impl FnOnce(&mut TypedBufferState) -> T) -> T {
    let lock = TYPED_STATE.get().expect("typed buffer state initialized");
    let mut state = lock.lock().expect("typed buffer lock poisoned");
    f(&mut state)
}

fn reset_if_target_changed(state: &mut TypedBufferState, active: &ActiveWindow) {
    let key = target_key(active);

    if state.target.as_ref() != Some(&key) {
        clear_words(state);
        state.target = Some(key);
        log_buffer_event("typed_buffer_reset", active, "reason=target_changed", state);
    }
}

fn snapshot_typed_break_plan(active: &ActiveWindow) -> Option<TypedBreakPlan> {
    with_typed_state(|state| {
        reset_if_target_changed(state, active);

        if state.current_word.is_empty() {
            log_detail(
                "typed_action",
                "typed_action_skipped_after_boundary",
                active,
                &format!(
                    "current_chars=0 previous_chars={} reason=active_mvp_requires_current_word",
                    state.previous_word.chars().count()
                ),
            );
            return None;
        }

        let word = state.current_word.clone();
        let (replacement, target_layout) = convert_keyboard_layout_with_target(&word);
        let changed = replacement != word;
        let details = format!(
            "word_chars={} erase_chars={} changed={} target_layout={} word_shape={} candidate_shape={}",
            word.chars().count(),
            word.chars().count(),
            bit(changed),
            target_layout.as_str(),
            text_shape(&word),
            text_shape(&replacement)
        );

        if !changed {
            log_detail(
                "typed_action",
                "typed_action_skipped_no_change",
                active,
                &details,
            );
            return None;
        }

        log_detail("typed_action", "typed_action_planned", active, &details);
        Some(TypedBreakPlan {
            target: target_key(active),
            erase_chars: word.chars().count(),
            word,
            replacement,
            target_layout,
        })
    })
}

fn run_typed_break_worker(active: ActiveWindow, plan: TypedBreakPlan, method: TypedRetypeMethod) {
    let result = run_typed_break_inner(&active, &plan, method);

    match result {
        Ok(report) => {
            apply_typed_break_success(&active, &plan);
            log_detail(
                "typed_action",
                "typed_action_ok",
                &active,
                &format!(
                    "method={} chars={} changed={} target_layout={} timings_ms=wait_modifiers:{},layout_set:{},erase:{},retype:{},total:{}",
                    report.method.as_str(),
                    report.chars,
                    bit(report.changed),
                    report.target_layout.as_str(),
                    report.wait_modifiers_ms,
                    report.layout_set_ms,
                    report.erase_ms,
                    report.retype_ms,
                    report.total_ms
                ),
            );
        }
        Err(err) => log_detail(
            "typed_action",
            "typed_action_failed",
            &active,
            &format!("method={} {err}", method.as_str()),
        ),
    }

    ACTION_IN_PROGRESS.store(false, Ordering::SeqCst);
}

fn run_typed_break_inner(
    active: &ActiveWindow,
    plan: &TypedBreakPlan,
    method: TypedRetypeMethod,
) -> Result<TypedActionReport> {
    let started = now_ms();
    let wait_started = now_ms();
    if !wait_modifiers_released() {
        let mods = unsafe { modifier_snapshot() };
        bail!(
            "modifiers did not release within {MODIFIER_RELEASE_TIMEOUT_MS} ms final_mods={}",
            mods.compact()
        );
    }
    let wait_modifiers_ms = now_ms().saturating_sub(wait_started);

    let current_active = unsafe { active_window() };
    if !current_active.is_target || target_key(&current_active) != plan.target {
        bail!("foreground target changed before typed action");
    }

    let layout_started = now_ms();
    set_active_window_layout(active, plan.target_layout).context("set target layout")?;
    let hkl = if method == TypedRetypeMethod::Physical {
        Some(
            load_layout_hkl(plan.target_layout)
                .context("load target layout for physical retype")?,
        )
    } else {
        None
    };
    let layout_set_ms = now_ms().saturating_sub(layout_started);

    let erase_started = now_ms();
    send_backspaces(plan.erase_chars).context("erase typed word with Backspace")?;
    let erase_ms = now_ms().saturating_sub(erase_started);

    let retype_started = now_ms();
    match method {
        TypedRetypeMethod::Unicode => {
            send_unicode_text(&plan.replacement).context("retype replacement as Unicode")?;
        }
        TypedRetypeMethod::Physical => {
            send_physical_text(
                &plan.replacement,
                hkl.expect("physical method loaded target HKL"),
            )
            .context("retype replacement as physical keys")?;
        }
    }
    let retype_ms = now_ms().saturating_sub(retype_started);

    Ok(TypedActionReport {
        chars: plan.word.chars().count(),
        changed: plan.replacement != plan.word,
        target_layout: plan.target_layout,
        wait_modifiers_ms,
        layout_set_ms,
        erase_ms,
        retype_ms,
        total_ms: now_ms().saturating_sub(started),
        method,
    })
}

fn apply_typed_break_success(active: &ActiveWindow, plan: &TypedBreakPlan) {
    with_typed_state(|state| {
        if state.target.as_ref() != Some(&plan.target) {
            clear_words(state);
            log_buffer_event(
                "typed_buffer_reset",
                active,
                "reason=target_changed_during_typed_action",
                state,
            );
            return;
        }

        if state.current_word == plan.word {
            clear_words(state);
            log_buffer_event(
                "typed_buffer_reset",
                active,
                "reason=typed_action_success",
                state,
            );
        } else {
            clear_words(state);
            log_buffer_event(
                "typed_buffer_reset",
                active,
                "reason=word_changed_during_typed_action",
                state,
            );
        }
    });
}

fn target_key(active: &ActiveWindow) -> TargetKey {
    TargetKey {
        hwnd: active.hwnd,
        focus_hwnd: active.focus_hwnd,
        pid: active.pid,
        thread_id: active.thread_id,
    }
}

fn clear_words(state: &mut TypedBufferState) {
    state.current_word.clear();
    state.previous_word.clear();
}

fn close_current_word(state: &mut TypedBufferState) {
    if !state.current_word.is_empty() {
        state.previous_word = state.current_word.clone();
        state.current_word.clear();
    }
}

fn trim_current_word(state: &mut TypedBufferState) {
    let count = state.current_word.chars().count();
    if count <= MAX_WORD_CHARS {
        return;
    }
    let trimmed: String = state
        .current_word
        .chars()
        .skip(count - MAX_WORD_CHARS)
        .collect();
    state.current_word = trimmed;
}

unsafe fn key_to_text(vk: u16, scan_code: u32, hkl_value: usize) -> Option<String> {
    if hkl_value == 0 {
        return None;
    }

    let hkl = hkl_value as HKL;
    let scan = if scan_code != 0 {
        scan_code
    } else {
        unsafe { MapVirtualKeyExW(vk as u32, MAPVK_VK_TO_VSC, hkl) }
    };

    let mut key_state = [0u8; 256];
    set_async_key_state(&mut key_state, VK_SHIFT);
    set_async_key_state(&mut key_state, VK_LSHIFT);
    set_async_key_state(&mut key_state, VK_RSHIFT);
    set_async_key_state(&mut key_state, VK_CONTROL);
    set_async_key_state(&mut key_state, VK_LCONTROL);
    set_async_key_state(&mut key_state, VK_RCONTROL);
    set_async_key_state(&mut key_state, VK_MENU);
    set_async_key_state(&mut key_state, VK_LMENU);
    set_async_key_state(&mut key_state, VK_RMENU);
    if unsafe { GetKeyState(VK_CAPITAL as i32) } & 0x0001 != 0 {
        key_state[VK_CAPITAL as usize] = 0x01;
    }

    let mut buffer = [0u16; 8];
    let result = unsafe {
        ToUnicodeEx(
            vk as u32,
            scan,
            key_state.as_ptr(),
            buffer.as_mut_ptr(),
            buffer.len() as i32,
            TO_UNICODE_NO_STATE_CHANGE,
            hkl,
        )
    };

    if result <= 0 {
        return None;
    }

    let len = result as usize;
    Some(String::from_utf16_lossy(&buffer[..len.min(buffer.len())]))
}

fn set_async_key_state(key_state: &mut [u8; 256], vk: u16) {
    let down = unsafe { GetAsyncKeyState(vk as i32) } as u16 & 0x8000 != 0;
    if down {
        key_state[vk as usize] = 0x80;
    }
}

fn has_text_hostile_modifier(vk: u16, mods: Modifiers) -> bool {
    if is_ignored_modifier(vk) {
        return false;
    }
    mods.ctrl || mods.alt
}

fn is_ignored_modifier(vk: u16) -> bool {
    matches!(
        vk,
        VK_SHIFT
            | VK_LSHIFT
            | VK_RSHIFT
            | VK_CONTROL
            | VK_LCONTROL
            | VK_RCONTROL
            | VK_MENU
            | VK_LMENU
            | VK_RMENU
            | VK_CAPITAL
            | VK_LWIN
            | VK_RWIN
    )
}

fn is_destructive_or_navigation(vk: u16) -> bool {
    matches!(
        vk,
        VK_DELETE
            | VK_LEFT
            | VK_RIGHT
            | VK_UP
            | VK_DOWN
            | VK_HOME
            | VK_END
            | VK_PRIOR
            | VK_NEXT
            | VK_ESCAPE
    )
}

fn is_boundary_key(vk: u16) -> bool {
    matches!(vk, VK_SPACE | VK_RETURN | VK_TAB)
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric()
        || matches!(
            ch,
            '`' | '~'
                | '['
                | '{'
                | ']'
                | '}'
                | ';'
                | ':'
                | '\''
                | '"'
                | ','
                | '<'
                | '.'
                | '>'
                | '/'
                | '?'
        )
}

fn log_buffer_event(action: &str, active: &ActiveWindow, prefix: &str, state: &TypedBufferState) {
    let mut details = String::new();
    if !prefix.is_empty() {
        details.push_str(prefix);
        details.push(' ');
    }
    details.push_str(&format!(
        "current_chars={} previous_chars={} current_shape={} previous_shape={}",
        state.current_word.chars().count(),
        state.previous_word.chars().count(),
        text_shape(&state.current_word),
        text_shape(&state.previous_word)
    ));
    if typed_text_logging_enabled() {
        details.push_str(&format!(
            " current_text=\"{}\" previous_text=\"{}\"",
            escape_for_log(&state.current_word),
            escape_for_log(&state.previous_word)
        ));
    }
    log_detail("typed", action, active, &details);
}

fn char_details(ch: char, raw_hkl: usize, effective_hkl: usize) -> String {
    let mut details = format!("char_class={} char_u=U+{:04X}", char_class(ch), ch as u32);
    if raw_hkl != effective_hkl {
        details.push_str(&format!(" effective_hkl=0x{effective_hkl:X}"));
    }
    details
}

fn char_class(ch: char) -> &'static str {
    if ch.is_ascii_alphabetic() {
        "latin"
    } else if is_cyrillic(ch) {
        "cyrillic"
    } else if ch.is_ascii_digit() {
        "digit"
    } else if is_word_char(ch) {
        "layout_punct"
    } else {
        "punct"
    }
}

fn text_shape(text: &str) -> String {
    let mut latin = 0usize;
    let mut cyrillic = 0usize;
    let mut digit = 0usize;
    let mut layout_punct = 0usize;
    let mut other = 0usize;
    for ch in text.chars() {
        if ch.is_ascii_alphabetic() {
            latin += 1;
        } else if is_cyrillic(ch) {
            cyrillic += 1;
        } else if ch.is_ascii_digit() {
            digit += 1;
        } else if is_word_char(ch) {
            layout_punct += 1;
        } else {
            other += 1;
        }
    }
    format!("lat:{latin},cyr:{cyrillic},dig:{digit},map:{layout_punct},other:{other}")
}

fn is_cyrillic(ch: char) -> bool {
    let code = ch as u32;
    (0x410..=0x44F).contains(&code) || code == 0x401 || code == 0x451
}

fn escape_for_log(text: &str) -> String {
    text.chars()
        .flat_map(|ch| ch.escape_default())
        .collect::<String>()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_char_keeps_layout_punctuation() {
        for ch in ['`', '[', ']', ';', '\'', ',', '.', '/'] {
            assert!(is_word_char(ch));
        }
        assert!(is_word_char('a'));
        assert!(is_word_char('\u{044F}'));
        assert!(!is_word_char('!'));
    }

    #[test]
    fn shape_counts_character_classes() {
        assert_eq!(
            text_shape("ab\u{044F}1,"),
            "lat:2,cyr:1,dig:1,map:1,other:0"
        );
    }
}
