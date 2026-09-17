//! Детерминированные модульные тесты примитива FocusedTextAcquisition (focused_text).

use crate::focused_text::acquisition::FocusedTextAcquisition;
use crate::focused_text::adapter::{ActiveSourceState, MockAtspiTextAdapter};
use crate::focused_text::context::{
    slice_by_char_indices, ProcessIdentity, SourceIdentity, TargetSpec, UnavailableReason,
    MAX_AFTER_CARET_CHARS, MAX_BEFORE_CARET_CHARS,
};
use std::time::SystemTime;

fn make_test_source(
    pid: u32,
    role: u32,
    name: &str,
    is_focused: bool,
    epoch: u64,
) -> ActiveSourceState {
    ActiveSourceState {
        identity: SourceIdentity::new(pid, role, name, None),
        process_identity: ProcessIdentity::new(pid, Some(1000)),
        is_focused,
        has_text_iface: true,
        focus_epoch: epoch,
        observed_at: SystemTime::now(),
    }
}

// ----------------------------------------------------------------------------
// 1. Bounded before/after slicing, caret start/end/middle и empty field
// ----------------------------------------------------------------------------

#[test]
fn test_bounded_slicing_empty_field() {
    let mock = MockAtspiTextAdapter::new();
    let source = make_test_source(1234, 79, "test_input", true, 1);
    mock.set_active_source(Some(source));
    mock.set_text_content("", 0, None);

    let acquisition = FocusedTextAcquisition::with_uid(mock, Some(1000));
    let snapshot = acquisition.acquire_snapshot(&TargetSpec::new(1234).with_uid(1000));

    assert!(snapshot.is_available());
    let ctx = snapshot.context().unwrap();
    assert_eq!(ctx.text_before_caret, "");
    assert_eq!(ctx.text_after_caret, "");
    assert_eq!(ctx.caret_offset, 0);
    assert!(ctx.is_empty());
}

#[test]
fn test_bounded_slicing_caret_at_start() {
    let mock = MockAtspiTextAdapter::new();
    let source = make_test_source(1234, 79, "test_input", true, 1);
    mock.set_active_source(Some(source));
    mock.set_text_content("Hello world from start", 0, None);

    let acquisition = FocusedTextAcquisition::with_uid(mock, Some(1000));
    let snapshot = acquisition.acquire_snapshot(&TargetSpec::new(1234).with_uid(1000));

    assert!(snapshot.is_available());
    let ctx = snapshot.context().unwrap();
    assert_eq!(ctx.text_before_caret, "");
    assert_eq!(ctx.text_after_caret, "Hello world from start");
    assert_eq!(ctx.caret_offset, 0);
    assert_eq!(ctx.before_char_count(), 0);
    assert_eq!(ctx.after_char_count(), 22);
}

#[test]
fn test_bounded_slicing_caret_at_end() {
    let mock = MockAtspiTextAdapter::new();
    let source = make_test_source(1234, 79, "test_input", true, 1);
    mock.set_active_source(Some(source));
    mock.set_text_content("Hello world from end", 20, None);

    let acquisition = FocusedTextAcquisition::with_uid(mock, Some(1000));
    let snapshot = acquisition.acquire_snapshot(&TargetSpec::new(1234).with_uid(1000));

    assert!(snapshot.is_available());
    let ctx = snapshot.context().unwrap();
    assert_eq!(ctx.text_before_caret, "Hello world from end");
    assert_eq!(ctx.text_after_caret, "");
    assert_eq!(ctx.caret_offset, 20);
    assert_eq!(ctx.before_char_count(), 20);
    assert_eq!(ctx.after_char_count(), 0);
}

#[test]
fn test_bounded_slicing_caret_middle_enforces_bounds() {
    let mock = MockAtspiTextAdapter::new();
    let source = make_test_source(1234, 79, "test_input", true, 1);
    mock.set_active_source(Some(source));

    // Создаём длинный текст: 400 символов 'A', затем 300 символов 'B' (всего 700 символов)
    let full_text = format!("{}{}", "A".repeat(400), "B".repeat(300));
    let caret = 400;
    mock.set_text_content(&full_text, caret, None);

    let acquisition = FocusedTextAcquisition::with_uid(mock, Some(1000));
    let snapshot = acquisition.acquire_snapshot(&TargetSpec::new(1234).with_uid(1000));

    assert!(snapshot.is_available());
    let ctx = snapshot.context().unwrap();

    // До каретки должно быть ровно MAX_BEFORE_CARET_CHARS (256)
    assert_eq!(ctx.before_char_count(), MAX_BEFORE_CARET_CHARS);
    assert_eq!(ctx.text_before_caret, "A".repeat(256));

    // После каретки должно быть ровно MAX_AFTER_CARET_CHARS (128)
    assert_eq!(ctx.after_char_count(), MAX_AFTER_CARET_CHARS);
    assert_eq!(ctx.text_after_caret, "B".repeat(128));

    assert_eq!(ctx.caret_offset, 400);
}

// ----------------------------------------------------------------------------
// 2. No selection / selection representation и offset conversion boundary
// ----------------------------------------------------------------------------

#[test]
fn test_selection_representation() {
    let mock = MockAtspiTextAdapter::new();
    let source = make_test_source(1234, 79, "test_input", true, 1);
    mock.set_active_source(Some(source));

    // Вариант 1: нет выделения (None)
    mock.set_text_content("Текст без выделения", 5, None);
    let acquisition = FocusedTextAcquisition::with_uid(mock.clone(), Some(1000));
    let snap1 = acquisition.acquire_snapshot(&TargetSpec::new(1234).with_uid(1000));
    assert!(snap1.is_available());
    assert_eq!(snap1.context().unwrap().selection_range, None);

    // Вариант 2: активное выделение
    mock.set_text_content("Текст с выделением слова", 12, Some(6..18));
    let snap2 = acquisition.acquire_snapshot(&TargetSpec::new(1234).with_uid(1000));
    assert!(snap2.is_available());
    assert_eq!(snap2.context().unwrap().selection_range, Some(6..18));
}

#[test]
fn test_unicode_character_offset_boundary_and_slicing() {
    // Многобайтовые символы: кириллица (2 байта) и emoji (4 байта)
    let s = "Привет, мир! 🚀 Успешный тест.";
    // Индексы символов:
    // 'П' (0), 'р' (1), 'и' (2), 'в' (3), 'е' (4), 'т' (5), ',' (6), ' ' (7),
    // 'м' (8), 'и' (9), 'р' (10), '!' (11), ' ' (12), '🚀' (13), ' ' (14), ...
    assert_eq!(slice_by_char_indices(s, 0, 6), Some("Привет"));
    assert_eq!(slice_by_char_indices(s, 8, 11), Some("мир"));
    assert_eq!(slice_by_char_indices(s, 13, 14), Some("🚀"));
    assert_eq!(slice_by_char_indices(s, 0, 0), Some(""));
    assert_eq!(slice_by_char_indices(s, 100, 105), None);
    assert_eq!(slice_by_char_indices(s, 10, 5), None);

    let mock = MockAtspiTextAdapter::new();
    let source = make_test_source(1234, 79, "test_input", true, 1);
    mock.set_active_source(Some(source));
    // Каретка сразу после emoji 🚀 (индекс 14)
    mock.set_text_content(s, 14, None);

    let acquisition = FocusedTextAcquisition::with_uid(mock, Some(1000));
    let snap = acquisition.acquire_snapshot(&TargetSpec::new(1234).with_uid(1000));

    assert!(snap.is_available());
    let ctx = snap.context().unwrap();
    assert_eq!(ctx.text_before_caret, "Привет, мир! 🚀");
    assert_eq!(ctx.text_after_caret, " Успешный тест.");
    assert_eq!(ctx.caret_offset, 14);
}

// ----------------------------------------------------------------------------
// 3. Target PID mismatch и source identity mismatch
// ----------------------------------------------------------------------------

#[test]
fn test_target_pid_mismatch_fails_closed() {
    let mock = MockAtspiTextAdapter::new();
    let source = make_test_source(5678, 79, "test_input", true, 1);
    mock.set_active_source(Some(source));
    mock.set_text_content("Текст", 2, None);

    let acquisition = FocusedTextAcquisition::with_uid(mock, Some(1000));
    // Ожидаем PID 1234, а источник имеет PID 5678
    let snap = acquisition.acquire_snapshot(&TargetSpec::new(1234).with_uid(1000));

    assert!(!snap.is_available());
    assert_eq!(
        snap.unavailable_reason(),
        Some(&UnavailableReason::PidMismatch {
            expected: 1234,
            actual: 5678,
        })
    );
}

#[test]
fn test_target_uid_mismatch_fails_closed() {
    let mock = MockAtspiTextAdapter::new();
    let mut source = make_test_source(1234, 79, "test_input", true, 1);
    source.process_identity.uid = Some(1001); // Другой пользователь
    mock.set_active_source(Some(source));
    mock.set_text_content("Текст", 2, None);

    let acquisition = FocusedTextAcquisition::with_uid(mock, Some(1000));
    let snap = acquisition.acquire_snapshot(&TargetSpec::new(1234).with_uid(1000));

    assert!(!snap.is_available());
    assert_eq!(
        snap.unavailable_reason(),
        Some(&UnavailableReason::UidMismatch {
            expected: 1000,
            actual: 1001,
        })
    );
}

#[test]
fn test_source_name_mismatch_fails_closed() {
    let mock = MockAtspiTextAdapter::new();
    let source = make_test_source(1234, 79, "unexpected_input", true, 1);
    mock.set_active_source(Some(source));
    mock.set_text_content("Текст", 2, None);

    let acquisition = FocusedTextAcquisition::with_uid(mock, Some(1000));
    let target = TargetSpec::new(1234)
        .with_uid(1000)
        .with_name_substring("configured_web_app_fixture");
    let snap = acquisition.acquire_snapshot(&target);

    assert!(!snap.is_available());
    assert_eq!(
        snap.unavailable_reason(),
        Some(&UnavailableReason::TargetMismatch)
    );
}

// ----------------------------------------------------------------------------
// 4. Focus epoch changed before read и during read
// ----------------------------------------------------------------------------

#[test]
fn test_epoch_increment_during_read_fails_closed() {
    let mock = MockAtspiTextAdapter::new();
    let source = make_test_source(1234, 79, "test_input", true, 5);
    mock.set_active_source(Some(source));
    mock.set_text_content("Текст с гонкой фокуса", 5, None);

    // Симулируем гонку фокуса во время чтения
    mock.set_epoch_increment_during_read(true);

    let acquisition = FocusedTextAcquisition::with_uid(mock, Some(1000));
    let snap = acquisition.acquire_snapshot(&TargetSpec::new(1234).with_uid(1000));

    assert!(!snap.is_available());
    assert_eq!(
        snap.unavailable_reason(),
        Some(&UnavailableReason::FocusEpochChanged {
            before: 5,
            after: 6,
        })
    );
}

#[test]
fn test_source_identity_change_during_read_fails_closed() {
    let mock = MockAtspiTextAdapter::new();
    let source = make_test_source(1234, 79, "original_input", true, 5);
    let replacement = make_test_source(1234, 79, "replacement_input", true, 5);
    mock.set_active_source(Some(source));
    mock.set_text_content("Текст с заменой источника", 5, None);
    mock.set_source_change_during_read(Some(replacement));

    let acquisition = FocusedTextAcquisition::with_uid(mock, Some(1000));
    let snap = acquisition.acquire_snapshot(&TargetSpec::new(1234).with_uid(1000));

    assert_eq!(
        snap.unavailable_reason(),
        Some(&UnavailableReason::SourceIdentityChanged)
    );
}

// ----------------------------------------------------------------------------
// 5. Source lost focus during read
// ----------------------------------------------------------------------------

#[test]
fn test_source_initially_unfocused_fails_closed() {
    let mock = MockAtspiTextAdapter::new();
    let source = make_test_source(1234, 79, "test_input", false, 1); // is_focused = false
    mock.set_active_source(Some(source));
    mock.set_text_content("Текст", 2, None);

    let acquisition = FocusedTextAcquisition::with_uid(mock, Some(1000));
    let snap = acquisition.acquire_snapshot(&TargetSpec::new(1234).with_uid(1000));

    assert!(!snap.is_available());
    assert_eq!(
        snap.unavailable_reason(),
        Some(&UnavailableReason::SourceNotFocused)
    );
}

#[test]
fn test_source_lost_focus_during_read_fails_closed() {
    let mock = MockAtspiTextAdapter::new();
    let source = make_test_source(1234, 79, "test_input", true, 1);
    mock.set_active_source(Some(source));
    mock.set_text_content("Текст", 2, None);

    // Потеря фокуса во время чтения (post-read check)
    mock.set_focus_lost_during_read(true);

    let acquisition = FocusedTextAcquisition::with_uid(mock, Some(1000));
    let snap = acquisition.acquire_snapshot(&TargetSpec::new(1234).with_uid(1000));

    assert!(!snap.is_available());
    assert_eq!(
        snap.unavailable_reason(),
        Some(&UnavailableReason::SourceNotFocused)
    );
}

// ----------------------------------------------------------------------------
// 6. Missing Text interface и read failure
// ----------------------------------------------------------------------------

#[test]
fn test_missing_text_interface_fails_closed() {
    let mock = MockAtspiTextAdapter::new();
    let mut source = make_test_source(1234, 79, "test_input", true, 1);
    source.has_text_iface = false;
    mock.set_active_source(Some(source));
    mock.set_has_text_interface(false);

    let acquisition = FocusedTextAcquisition::with_uid(mock, Some(1000));
    let snap = acquisition.acquire_snapshot(&TargetSpec::new(1234).with_uid(1000));

    assert!(!snap.is_available());
    assert_eq!(
        snap.unavailable_reason(),
        Some(&UnavailableReason::TextInterfaceMissing)
    );
}

#[test]
fn test_read_failure_fails_closed() {
    let mock = MockAtspiTextAdapter::new();
    let source = make_test_source(1234, 79, "test_input", true, 1);
    mock.set_active_source(Some(source));
    mock.set_simulate_read_error(Some(UnavailableReason::ReadFailed));

    let acquisition = FocusedTextAcquisition::with_uid(mock, Some(1000));
    let snap = acquisition.acquire_snapshot(&TargetSpec::new(1234).with_uid(1000));

    assert!(!snap.is_available());
    assert_eq!(
        snap.unavailable_reason(),
        Some(&UnavailableReason::ReadFailed)
    );
}

#[test]
fn test_no_active_source_fails_closed() {
    let mock = MockAtspiTextAdapter::new();
    mock.set_active_source(None);

    let acquisition = FocusedTextAcquisition::with_uid(mock, Some(1000));
    let snap = acquisition.acquire_snapshot(&TargetSpec::new(1234).with_uid(1000));

    assert!(!snap.is_available());
    assert_eq!(
        snap.unavailable_reason(),
        Some(&UnavailableReason::NoActiveSource)
    );
}

// ----------------------------------------------------------------------------
// 7. Payload не появляется в logs/errors
// ----------------------------------------------------------------------------

#[test]
fn test_privacy_contract_no_payload_in_debug_or_display() {
    let secret = "canary-user-text";
    let mock = MockAtspiTextAdapter::new();
    let source = make_test_source(1234, 79, "confidential_field", true, 1);
    mock.set_active_source(Some(source));
    mock.set_text_content(secret, 6, None);

    let acquisition = FocusedTextAcquisition::with_uid(mock, Some(1000));
    let snapshot = acquisition.acquire_snapshot(&TargetSpec::new(1234).with_uid(1000));

    assert!(snapshot.is_available());
    let ctx = snapshot.context().unwrap();

    // Проверка Display
    let display_str = format!("{ctx}");
    assert!(
        !display_str.contains(secret),
        "Payload must NOT be exposed in Display: {display_str}"
    );
    assert!(display_str.contains("before_chars=6"));

    // Проверка Debug
    let debug_str = format!("{ctx:?}");
    assert!(
        !debug_str.contains(secret),
        "Payload must NOT be exposed in Debug: {debug_str}"
    );
    assert!(debug_str.contains("text_before_chars: 6"));
    assert!(debug_str.contains("text_after_chars:"));

    // Проверка Debug для UnavailableReason
    let reasons = [
        UnavailableReason::NoActiveSource,
        UnavailableReason::SourceNotFocused,
        UnavailableReason::TextInterfaceMissing,
        UnavailableReason::ReadFailed,
        UnavailableReason::PidMismatch {
            expected: 1,
            actual: 2,
        },
    ];
    for r in &reasons {
        let r_debug = format!("{r:?}");
        let r_display = format!("{r}");
        assert!(!r_debug.contains(secret));
        assert!(!r_display.contains(secret));
    }
}

// ----------------------------------------------------------------------------
// 8. Отсутствие hidden global scan и отсутствие product consumer hookup
// ----------------------------------------------------------------------------

#[test]
fn test_no_hidden_global_scan_and_only_focused_source_inspected() {
    let mock = MockAtspiTextAdapter::new();
    let source = make_test_source(1234, 79, "test_input", true, 1);
    mock.set_active_source(Some(source));
    mock.set_text_content("Some text", 4, None);

    let acquisition = FocusedTextAcquisition::with_uid(mock.clone(), Some(1000));
    let snap = acquisition.acquire_snapshot(&TargetSpec::new(1234).with_uid(1000));

    assert!(snap.is_available());
    // Адаптер гарантирует отсутствие глобального сканирования дерева
    assert!(!mock.was_global_scan_attempted());
}

#[test]
fn test_focus_epoch_tracking_before_read() {
    let mock = MockAtspiTextAdapter::new();
    let source1 = make_test_source(1234, 79, "test_input", true, 10);
    mock.set_active_source(Some(source1));
    mock.set_text_content("Текст", 2, None);

    let acquisition = FocusedTextAcquisition::with_uid(mock.clone(), Some(1000));
    let snap1 = acquisition.acquire_snapshot(&TargetSpec::new(1234).with_uid(1000));
    assert!(snap1.is_available());
    assert_eq!(snap1.context().unwrap().focus_epoch, 10);

    // Фокус переключился и вернулся (эпоха увеличилась до 12)
    let source2 = make_test_source(1234, 79, "test_input", true, 12);
    mock.set_active_source(Some(source2));
    mock.set_text_content("Новый текст", 5, None);

    let snap2 = acquisition.acquire_snapshot(&TargetSpec::new(1234).with_uid(1000));
    assert!(snap2.is_available());
    assert_eq!(snap2.context().unwrap().focus_epoch, 12);
}

#[test]
fn test_no_product_consumer_hookup_isolation() {
    // Проверяем изоляцию: primitive не должен быть подключен к Gemini/IBus/voice delivery
    let ibus_source = include_str!("../ibus/backend.rs");
    let gemini_source = include_str!("../lib.rs");

    // IBus backend не должен импортировать FocusedTextAcquisition
    assert!(!ibus_source.contains("FocusedTextAcquisition"));
    assert!(!ibus_source.contains("FocusedTextContext"));

    // Gemini Live / Audio / SafeInserter не должны вызывать FocusedTextAcquisition
    assert!(!gemini_source.contains("acquire_snapshot"));
}
