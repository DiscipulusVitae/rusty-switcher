use std::sync::atomic::Ordering;
use std::thread;
use std::thread::sleep;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber;

use crate::clipboard::{
    clear_clipboard, read_clipboard_unicode_text, restore_clipboard_text,
    set_clipboard_unicode_text, wait_clipboard_text, COPY_TIMEOUT_MS,
};
use crate::config::{
    active_actions_enabled, active_copy_method, copy_methods, copy_probe_enabled,
    notebook_previous_word_action_enabled, previous_word_probe_enabled,
};
use crate::input_state::with_state;
use crate::keyboard::{
    collapse_selection_to_word_end, modifier_snapshot, send_copy_chord, send_ctrl_chord,
    send_select_previous_word, wait_modifiers_released, DELETE_KEY, MODIFIER_RELEASE_TIMEOUT_MS,
    PASTE_KEY,
};
use crate::layout::set_active_window_layout;
use crate::logging::log_detail;
use crate::transforms::{
    convert_keyboard_layout_with_target, swap_case, trim_previous_word_copy, LayoutTarget,
};
use crate::types::{ActiveWindow, BreakIntent, CopyMethod};
use crate::util::{bit, now_ms};
use crate::ACTION_IN_PROGRESS;

const SELECT_PREVIOUS_WORD_DELAY_MS: u64 = 35;
const PASTE_SETTLE_MS: u64 = 100;

pub(crate) fn run_diagnostic_action(intent: BreakIntent, active: &ActiveWindow) {
    if active_actions_enabled() {
        if intent == BreakIntent::UnmappedChord {
            return;
        }

        if let Some(reason) = selected_text_action_disabled(intent, active) {
            log_detail(
                "action",
                "local_action_skipped_unsupported_target",
                active,
                &format!("intent={} reason={reason}", intent.as_str()),
            );
            with_state(|state| {
                state.break_is_down = false;
                state.pending_break_intent = None;
            });
            return;
        }

        if intent == BreakIntent::PreviousWord
            && is_vscode_notebook(active)
            && !notebook_previous_word_action_enabled()
        {
            log_detail(
                "action",
                "local_action_skipped_unsafe_notebook_break",
                active,
                "VS Code notebook previous-word backend is disabled; set RUSTY_WIN_LOCAL_NOTEBOOK_BREAK=1 to probe it",
            );
            with_state(|state| {
                state.break_is_down = false;
                state.pending_break_intent = None;
            });
            return;
        }

        if ACTION_IN_PROGRESS.swap(true, Ordering::SeqCst) {
            log_detail(
                "action",
                "local_action_ignored_busy",
                active,
                "previous local action is still running",
            );
            return;
        }

        let active = active.clone();
        thread::spawn(move || run_local_action_worker(intent, active));
        return;
    }

    match intent {
        BreakIntent::UnmappedChord => return,
        BreakIntent::PreviousWord => {
            if !(copy_probe_enabled() && previous_word_probe_enabled()) {
                log_detail(
                    "probe",
                    "previous_word_probe_skipped",
                    active,
                    "enable -CopyProbe -PreviousWordProbe to measure selection/copy",
                );
                return;
            }
        }
        BreakIntent::ConvertSelectionLayout | BreakIntent::SwapSelectionCase => {
            if !copy_probe_enabled() {
                log_detail(
                    "probe",
                    "copy_probe_skipped",
                    active,
                    "enable -CopyProbe to measure selected-text copy",
                );
                return;
            }
        }
    }

    if ACTION_IN_PROGRESS.swap(true, Ordering::SeqCst) {
        log_detail(
            "probe",
            "diagnostic_ignored_busy",
            active,
            "previous diagnostic action is still running",
        );
        return;
    }

    let active = active.clone();
    thread::spawn(move || run_diagnostic_action_worker(intent, active));
}

fn run_diagnostic_action_worker(intent: BreakIntent, active: ActiveWindow) {
    let select_previous_word = intent == BreakIntent::PreviousWord;
    let wait_started = now_ms();
    let modifiers_released = wait_modifiers_released();
    let wait_modifiers_ms = now_ms().saturating_sub(wait_started);

    if !modifiers_released {
        let mods = unsafe { modifier_snapshot() };
        log_detail(
            "probe",
            "copy_probe_failed",
            &active,
            &format!(
                "intent={} modifiers did not release within {MODIFIER_RELEASE_TIMEOUT_MS} ms final_mods={}",
                intent.as_str(),
                mods.compact()
            ),
        );
        with_state(|state| {
            state.break_is_down = false;
        });
        ACTION_IN_PROGRESS.store(false, Ordering::SeqCst);
        return;
    }

    let methods = copy_methods();
    for method in methods {
        match probe_copy(method, select_previous_word, wait_modifiers_ms) {
            Ok(report) => log_detail(
                "probe",
                "copy_probe_ok",
                &active,
                &format!(
                    "intent={} method={} chars={} empty={} changed_seq={} timings_ms=wait_modifiers:{},select_previous:{},clear:{},send:{},wait_clipboard:{},restore:{},total:{} seq=start:{},clear:{},copy:{},restore:{}",
                    intent.as_str(),
                    method.as_str(),
                    report.chars,
                    bit(report.empty),
                    bit(report.changed_sequence),
                    report.wait_modifiers_ms,
                    report.select_previous_ms,
                    report.clear_ms,
                    report.send_ms,
                    report.wait_clipboard_ms,
                    report.restore_ms,
                    report.total_ms,
                    report.seq_start,
                    report.seq_after_clear,
                    report.seq_after_copy,
                    report.seq_after_restore
                ),
            ),
            Err(err) => log_detail(
                "probe",
                "copy_probe_failed",
                &active,
                &format!(
                    "intent={} method={} {err}",
                    intent.as_str(),
                    method.as_str()
                ),
            ),
        }
    }

    with_state(|state| {
        state.break_is_down = false;
    });
    ACTION_IN_PROGRESS.store(false, Ordering::SeqCst);
}

fn run_local_action_worker(intent: BreakIntent, active: ActiveWindow) {
    let started = now_ms();
    let mode = match intent {
        BreakIntent::PreviousWord | BreakIntent::ConvertSelectionLayout => TransformMode::Layout,
        BreakIntent::SwapSelectionCase => TransformMode::Case,
        BreakIntent::UnmappedChord => {
            ACTION_IN_PROGRESS.store(false, Ordering::SeqCst);
            return;
        }
    };

    let method = active_copy_method();
    let result = transform_and_paste(
        mode,
        intent == BreakIntent::PreviousWord,
        method,
        started,
        &active,
    );

    with_state(|state| {
        state.break_is_down = false;
    });
    ACTION_IN_PROGRESS.store(false, Ordering::SeqCst);

    match result {
        Ok(report) => log_detail(
            "action",
            "local_action_ok",
            &active,
            &format!(
                "intent={} method={} mode={} chars={} changed={} target_layout={} layout_set={} timings_ms=wait_modifiers:{},select_previous:{},clear:{},send_copy:{},wait_clipboard:{},set_clipboard:{},paste:{},delete_original:{},layout_set:{},alt_cleanup:{},restore:{},total:{}",
                intent.as_str(),
                method.as_str(),
                report.mode,
                report.chars,
                bit(report.changed),
                report
                    .target_layout
                    .map(|layout| layout.as_str())
                    .unwrap_or("none"),
                report.layout_set,
                report.wait_modifiers_ms,
                report.select_previous_ms,
                report.clear_ms,
                report.send_copy_ms,
                report.wait_clipboard_ms,
                report.set_clipboard_ms,
                report.paste_ms,
                report.delete_original_ms,
                report.layout_set_ms,
                report.alt_cleanup_ms,
                report.restore_ms,
                report.total_ms
            ),
        ),
        Err(err) => log_detail(
            "action",
            "local_action_failed",
            &active,
            &format!(
                "intent={} method={} {err}",
                intent.as_str(),
                method.as_str()
            ),
        ),
    }
}

#[derive(Clone, Copy)]
enum TransformMode {
    Layout,
    Case,
}

struct LocalActionReport {
    mode: &'static str,
    chars: usize,
    changed: bool,
    target_layout: Option<LayoutTarget>,
    wait_modifiers_ms: u128,
    select_previous_ms: u128,
    clear_ms: u128,
    send_copy_ms: u128,
    wait_clipboard_ms: u128,
    set_clipboard_ms: u128,
    paste_ms: u128,
    delete_original_ms: u128,
    layout_set_ms: u128,
    alt_cleanup_ms: u128,
    restore_ms: u128,
    total_ms: u128,
    layout_set: String,
}

fn transform_and_paste(
    mode: TransformMode,
    select_previous_word: bool,
    method: CopyMethod,
    started: u128,
    active: &ActiveWindow,
) -> Result<LocalActionReport> {
    let saved_text = read_clipboard_unicode_text().context("save clipboard text")?;
    let result = transform_and_paste_inner(mode, select_previous_word, method, started, active);

    let restore_started = now_ms();
    let restore_result = restore_clipboard_text(saved_text);
    let restore_ms = now_ms().saturating_sub(restore_started);

    match (result, restore_result) {
        (Ok(mut report), Ok(())) => {
            report.restore_ms = restore_ms;
            Ok(report)
        }
        (Ok(_), Err(err)) => Err(err).context("restore clipboard text"),
        (Err(original), Ok(())) => Err(original),
        (Err(original), Err(restore)) => {
            Err(original).context(format!("also failed to restore clipboard: {restore}"))
        }
    }
}

fn transform_and_paste_inner(
    mode: TransformMode,
    select_previous_word: bool,
    method: CopyMethod,
    started: u128,
    active: &ActiveWindow,
) -> Result<LocalActionReport> {
    let wait_started = now_ms();
    if !wait_modifiers_released() {
        let mods = unsafe { modifier_snapshot() };
        bail!(
            "modifiers did not release within {MODIFIER_RELEASE_TIMEOUT_MS} ms final_mods={}",
            mods.compact()
        );
    }
    let wait_modifiers_ms = now_ms().saturating_sub(wait_started);

    let select_started = now_ms();
    if select_previous_word {
        send_select_previous_word().context("select previous word")?;
        sleep(Duration::from_millis(SELECT_PREVIOUS_WORD_DELAY_MS));
    }
    let select_previous_ms = now_ms().saturating_sub(select_started);

    let clear_started = now_ms();
    clear_clipboard().context("clear clipboard before copy")?;
    let clear_ms = now_ms().saturating_sub(clear_started);

    let copy_started = now_ms();
    send_copy_chord(method).context("send copy chord")?;
    let send_copy_ms = now_ms().saturating_sub(copy_started);

    let wait_started = now_ms();
    let original = wait_clipboard_text(COPY_TIMEOUT_MS)
        .context("wait clipboard text")?
        .context("clipboard text did not arrive")?;
    let wait_clipboard_ms = now_ms().saturating_sub(wait_started);

    if original.is_empty() {
        bail!("copied text is empty");
    }
    if !select_previous_word && looks_like_vscode_empty_selection_line_copy(active, &original) {
        bail!("copied text looks like VS Code empty-selection current-line copy");
    }

    let action_text = if select_previous_word {
        trim_previous_word_copy(&original)
    } else {
        original.clone()
    };

    if action_text.is_empty() {
        if select_previous_word {
            collapse_selection_to_word_end()
                .context("collapse invalid previous-word selection to word end")?;
        }
        bail!("copied action text is empty after normalization");
    }

    let (replacement, target_layout, mode_name) = match mode {
        TransformMode::Layout => {
            let (text, layout) = convert_keyboard_layout_with_target(&action_text);
            (text, Some(layout), "layout")
        }
        TransformMode::Case => (swap_case(&action_text), None, "case"),
    };
    let changed = replacement != action_text;

    let mut set_clipboard_ms = 0;
    let mut paste_ms = 0;
    let mut delete_original_ms = 0;
    let mut layout_set_ms = 0;
    let mut layout_set = "skipped".to_string();
    if changed {
        let set_started = now_ms();
        set_clipboard_unicode_text(&replacement).context("set replacement clipboard text")?;
        set_clipboard_ms = now_ms().saturating_sub(set_started);

        if select_previous_word {
            let delete_started = now_ms();
            send_ctrl_chord(DELETE_KEY).context("delete original word before paste")?;
            delete_original_ms = now_ms().saturating_sub(delete_started);
        }

        let paste_started = now_ms();
        send_ctrl_chord(PASTE_KEY).context("send Ctrl+V")?;
        sleep(Duration::from_millis(PASTE_SETTLE_MS));
        paste_ms = now_ms().saturating_sub(paste_started);

        if let Some(layout) = target_layout {
            let layout_started = now_ms();
            match set_active_window_layout(active, layout) {
                Ok(()) => {
                    layout_set = "ok".to_string();
                }
                Err(err) => {
                    layout_set = format!("failed:{err}");
                }
            }
            layout_set_ms = now_ms().saturating_sub(layout_started);
        }
    }

    Ok(LocalActionReport {
        mode: mode_name,
        chars: action_text.chars().count(),
        changed,
        target_layout: if changed { target_layout } else { None },
        wait_modifiers_ms,
        select_previous_ms,
        clear_ms,
        send_copy_ms,
        wait_clipboard_ms,
        set_clipboard_ms,
        paste_ms,
        delete_original_ms,
        layout_set_ms,
        alt_cleanup_ms: 0,
        restore_ms: 0,
        total_ms: now_ms().saturating_sub(started),
        layout_set,
    })
}

struct CopyProbeReport {
    chars: usize,
    empty: bool,
    changed_sequence: bool,
    wait_modifiers_ms: u128,
    select_previous_ms: u128,
    clear_ms: u128,
    send_ms: u128,
    wait_clipboard_ms: u128,
    restore_ms: u128,
    total_ms: u128,
    seq_start: u32,
    seq_after_clear: u32,
    seq_after_copy: u32,
    seq_after_restore: u32,
}

fn probe_copy(
    method: CopyMethod,
    select_previous_word: bool,
    wait_modifiers_ms: u128,
) -> Result<CopyProbeReport> {
    let started = now_ms();
    let seq_start = unsafe { GetClipboardSequenceNumber() };
    let saved_text = read_clipboard_unicode_text().context("save clipboard text")?;

    let select_started = now_ms();
    if select_previous_word {
        send_select_previous_word().context("select previous word")?;
        sleep(Duration::from_millis(SELECT_PREVIOUS_WORD_DELAY_MS));
    }
    let select_previous_ms = now_ms().saturating_sub(select_started);

    let clear_started = now_ms();
    clear_clipboard().context("clear clipboard before copy")?;
    let seq_after_clear = unsafe { GetClipboardSequenceNumber() };
    let clear_ms = now_ms().saturating_sub(clear_started);

    let send_started = now_ms();
    send_copy_chord(method).context("send copy chord")?;
    let send_ms = now_ms().saturating_sub(send_started);

    let wait_started = now_ms();
    let copied = wait_clipboard_text(COPY_TIMEOUT_MS).context("wait clipboard text")?;
    let wait_clipboard_ms = now_ms().saturating_sub(wait_started);
    let seq_after_copy = unsafe { GetClipboardSequenceNumber() };

    let restore_started = now_ms();
    restore_clipboard_text(saved_text).context("restore clipboard text")?;
    let restore_ms = now_ms().saturating_sub(restore_started);
    let seq_after_restore = unsafe { GetClipboardSequenceNumber() };

    let copied_text = copied.unwrap_or_default();
    Ok(CopyProbeReport {
        chars: copied_text.chars().count(),
        empty: copied_text.is_empty(),
        changed_sequence: seq_after_copy != seq_after_clear,
        wait_modifiers_ms,
        select_previous_ms,
        clear_ms,
        send_ms,
        wait_clipboard_ms,
        restore_ms,
        total_ms: now_ms().saturating_sub(started),
        seq_start,
        seq_after_clear,
        seq_after_copy,
        seq_after_restore,
    })
}

fn is_vscode_notebook(active: &ActiveWindow) -> bool {
    active.process.eq_ignore_ascii_case("Code.exe")
        && active.title.to_ascii_lowercase().contains(".ipynb")
}

fn looks_like_vscode_empty_selection_line_copy(active: &ActiveWindow, copied: &str) -> bool {
    active.process.eq_ignore_ascii_case("Code.exe")
        && (copied.ends_with('\n') || copied.ends_with('\r'))
}

fn selected_text_action_disabled(
    intent: BreakIntent,
    active: &ActiveWindow,
) -> Option<&'static str> {
    if intent != BreakIntent::SwapSelectionCase {
        return None;
    }

    if active.process.eq_ignore_ascii_case("Notepad.exe") {
        return Some("alt_break_notepad_menu_mode");
    }

    if active.process.eq_ignore_ascii_case("explorer.exe")
        && active.focus_class.eq_ignore_ascii_case("Edit")
        && active.title == "Выполнить"
    {
        return Some("alt_break_run_dialog_clipboard_unsupported");
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::LayoutSnapshot;

    #[test]
    fn detects_vscode_empty_selection_line_copy_shape() {
        let active = ActiveWindow {
            hwnd: 1,
            focus_hwnd: 1,
            focus_class: String::new(),
            thread_id: 1,
            pid: 1,
            process: "Code.exe".to_string(),
            title: "typed-buffer-smoke.txt - Visual Studio Code".to_string(),
            is_target: true,
            layout: LayoutSnapshot::default(),
        };

        assert!(looks_like_vscode_empty_selection_line_copy(
            &active,
            "current line\r\n"
        ));
        assert!(!looks_like_vscode_empty_selection_line_copy(
            &active,
            "selected text"
        ));
    }

    #[test]
    fn disables_alt_break_for_known_unsupported_targets() {
        let mut active = ActiveWindow {
            hwnd: 1,
            focus_hwnd: 1,
            focus_class: String::new(),
            thread_id: 1,
            pid: 1,
            process: "Notepad.exe".to_string(),
            title: String::new(),
            is_target: true,
            layout: LayoutSnapshot::default(),
        };
        assert_eq!(
            selected_text_action_disabled(BreakIntent::SwapSelectionCase, &active),
            Some("alt_break_notepad_menu_mode")
        );
        assert_eq!(
            selected_text_action_disabled(BreakIntent::ConvertSelectionLayout, &active),
            None
        );

        active.process = "Telegram.exe".to_string();
        assert_eq!(
            selected_text_action_disabled(BreakIntent::SwapSelectionCase, &active),
            None
        );

        active.process = "explorer.exe".to_string();
        active.focus_class = "Edit".to_string();
        active.title = "Выполнить".to_string();
        assert_eq!(
            selected_text_action_disabled(BreakIntent::SwapSelectionCase, &active),
            Some("alt_break_run_dialog_clipboard_unsupported")
        );
    }
}
