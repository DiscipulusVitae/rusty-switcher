//! Детерминированные модульные тесты для FragmentPostprocessor (fragment_postprocessor).

use super::*;
use crate::focused_text::context::{
    FocusedTextContext, FocusedTextSnapshot, ProcessIdentity, UnavailableReason,
};
use std::time::{Duration, SystemTime};

fn make_test_context(before: &str, after: &str, has_selection: bool) -> FocusedTextContext {
    FocusedTextContext {
        target_identity: "PID:1000:test_target".to_string(),
        source_identity: "ROLE:79:test_entry".to_string(),
        process_identity: ProcessIdentity::new(1000, Some(1000)),
        text_before_caret: before.to_string(),
        text_after_caret: after.to_string(),
        caret_offset: before.chars().count(),
        selection_range: if has_selection { Some(0..5) } else { None },
        focus_epoch: 1,
        observed_at: SystemTime::now(),
        read_at: SystemTime::now(),
        freshness: Duration::from_millis(5),
    }
}

// ----------------------------------------------------------------------------
// 1. Тесты классификации границ контекста (Context boundaries)
// ----------------------------------------------------------------------------

#[test]
fn test_boundary_empty_and_whitespace() {
    assert_eq!(
        FragmentPostprocessor::classify_boundary("", false),
        ContextBoundary::SentenceStart
    );
    assert_eq!(
        FragmentPostprocessor::classify_boundary("   ", false),
        ContextBoundary::SentenceStart
    );
    assert_eq!(
        FragmentPostprocessor::classify_boundary("\t\t", false),
        ContextBoundary::SentenceStart
    );
    assert_eq!(
        FragmentPostprocessor::classify_boundary("  \t \n ", false),
        ContextBoundary::SentenceStart
    );
}

#[test]
fn test_boundary_newline_and_paragraph() {
    assert_eq!(
        FragmentPostprocessor::classify_boundary("Предыдущая строка\n", false),
        ContextBoundary::SentenceStart
    );
    assert_eq!(
        FragmentPostprocessor::classify_boundary("Предыдущая строка\n   ", false),
        ContextBoundary::SentenceStart
    );
    assert_eq!(
        FragmentPostprocessor::classify_boundary("Предыдущая строка\r\n", false),
        ContextBoundary::SentenceStart
    );
    assert_eq!(
        FragmentPostprocessor::classify_boundary("Параграф 1\n\n", false),
        ContextBoundary::SentenceStart
    );
}

#[test]
fn test_boundary_terminal_punctuation() {
    // Точка
    assert_eq!(
        FragmentPostprocessor::classify_boundary("Первое предложение.", false),
        ContextBoundary::SentenceStart
    );
    assert_eq!(
        FragmentPostprocessor::classify_boundary("Первое предложение. ", false),
        ContextBoundary::SentenceStart
    );
    assert_eq!(
        FragmentPostprocessor::classify_boundary("Первое предложение.\t", false),
        ContextBoundary::SentenceStart
    );

    // Вопросительный знак
    assert_eq!(
        FragmentPostprocessor::classify_boundary("Вопрос?", false),
        ContextBoundary::SentenceStart
    );
    assert_eq!(
        FragmentPostprocessor::classify_boundary("Вопрос? ", false),
        ContextBoundary::SentenceStart
    );

    // Восклицательный знак
    assert_eq!(
        FragmentPostprocessor::classify_boundary("Внимание!", false),
        ContextBoundary::SentenceStart
    );
    assert_eq!(
        FragmentPostprocessor::classify_boundary("Внимание! ", false),
        ContextBoundary::SentenceStart
    );

    // Многоточие Unicode и ASCII
    assert_eq!(
        FragmentPostprocessor::classify_boundary("Продолжение следует…", false),
        ContextBoundary::SentenceStart
    );
    assert_eq!(
        FragmentPostprocessor::classify_boundary("Продолжение следует… ", false),
        ContextBoundary::SentenceStart
    );
    assert_eq!(
        FragmentPostprocessor::classify_boundary("Продолжение следует...", false),
        ContextBoundary::SentenceStart
    );
    assert_eq!(
        FragmentPostprocessor::classify_boundary("Продолжение следует... ", false),
        ContextBoundary::SentenceStart
    );
}

#[test]
fn test_boundary_closing_punctuation_after_terminal() {
    // Кавычки после точки
    assert_eq!(
        FragmentPostprocessor::classify_boundary("Цитата.» ", false),
        ContextBoundary::SentenceStart
    );
    assert_eq!(
        FragmentPostprocessor::classify_boundary("Цитата.\" ", false),
        ContextBoundary::SentenceStart
    );
    assert_eq!(
        FragmentPostprocessor::classify_boundary("Цитата.' ", false),
        ContextBoundary::SentenceStart
    );
    assert_eq!(
        FragmentPostprocessor::classify_boundary("Цитата.” ", false),
        ContextBoundary::SentenceStart
    );
    assert_eq!(
        FragmentPostprocessor::classify_boundary("Цитата.’ ", false),
        ContextBoundary::SentenceStart
    );

    // Скобки после терминальной пунктуации
    assert_eq!(
        FragmentPostprocessor::classify_boundary("Предложение.) ", false),
        ContextBoundary::SentenceStart
    );
    assert_eq!(
        FragmentPostprocessor::classify_boundary("Вопрос?) ", false),
        ContextBoundary::SentenceStart
    );
    assert_eq!(
        FragmentPostprocessor::classify_boundary("Восклицание!) ", false),
        ContextBoundary::SentenceStart
    );
    assert_eq!(
        FragmentPostprocessor::classify_boundary("В скобках.] ", false),
        ContextBoundary::SentenceStart
    );
    assert_eq!(
        FragmentPostprocessor::classify_boundary("«Цитата». ", false),
        ContextBoundary::SentenceStart
    );
}

#[test]
fn test_boundary_lexical_continuation() {
    // Буквенный текст на русском и английском
    assert_eq!(
        FragmentPostprocessor::classify_boundary("Нужно проверить ещё ", false),
        ContextBoundary::Continuation
    );
    assert_eq!(
        FragmentPostprocessor::classify_boundary("Нужно проверить ещё", false),
        ContextBoundary::Continuation
    );
    assert_eq!(
        FragmentPostprocessor::classify_boundary("We need to check ", false),
        ContextBoundary::Continuation
    );
    assert_eq!(
        FragmentPostprocessor::classify_boundary("We need to check", false),
        ContextBoundary::Continuation
    );

    // Цифровой текст
    assert_eq!(
        FragmentPostprocessor::classify_boundary("Параметр 42 ", false),
        ContextBoundary::Continuation
    );
    assert_eq!(
        FragmentPostprocessor::classify_boundary("Версия 3", false),
        ContextBoundary::Continuation
    );
}

#[test]
fn test_boundary_non_terminal_punctuation() {
    // Запятая, точка с запятой, двоеточие, тире
    assert_eq!(
        FragmentPostprocessor::classify_boundary("Нужно проверить, ", false),
        ContextBoundary::Continuation
    );
    assert_eq!(
        FragmentPostprocessor::classify_boundary("Первая часть; ", false),
        ContextBoundary::Continuation
    );
    assert_eq!(
        FragmentPostprocessor::classify_boundary("Список параметров: ", false),
        ContextBoundary::Continuation
    );
    assert_eq!(
        FragmentPostprocessor::classify_boundary("Мысль — ", false),
        ContextBoundary::Continuation
    );
    assert_eq!(
        FragmentPostprocessor::classify_boundary("Диапазон – ", false),
        ContextBoundary::Continuation
    );
    assert_eq!(
        FragmentPostprocessor::classify_boundary("Префикс- ", false),
        ContextBoundary::Continuation
    );
}

#[test]
fn test_boundary_ambiguous_punctuation_and_symbols() {
    assert_eq!(
        FragmentPostprocessor::classify_boundary("Символ @ ", false),
        ContextBoundary::Ambiguous
    );
    assert_eq!(
        FragmentPostprocessor::classify_boundary("Хэштег # ", false),
        ContextBoundary::Ambiguous
    );
    assert_eq!(
        FragmentPostprocessor::classify_boundary("Путь / ", false),
        ContextBoundary::Ambiguous
    );
    assert_eq!(
        FragmentPostprocessor::classify_boundary("Открывающая скобка ( ", false),
        ContextBoundary::Ambiguous
    );
    assert_eq!(
        FragmentPostprocessor::classify_boundary("Диапазон 1.. ", false),
        ContextBoundary::Ambiguous
    );
}

#[test]
fn test_boundary_active_selection_is_ambiguous() {
    // При наличии выделения результат строго Ambiguous независимо от текста
    assert_eq!(
        FragmentPostprocessor::classify_boundary("Нужно проверить ещё ", true),
        ContextBoundary::Ambiguous
    );
    assert_eq!(
        FragmentPostprocessor::classify_boundary("Первое предложение. ", true),
        ContextBoundary::Ambiguous
    );
    assert_eq!(
        FragmentPostprocessor::classify_boundary("", true),
        ContextBoundary::Ambiguous
    );
}

// ----------------------------------------------------------------------------
// 2. Тесты трансформаций в confident continuation
// ----------------------------------------------------------------------------

#[test]
fn test_controlled_case_1_continuation_transformation() {
    // Controlled case 1 из постановки задачи:
    // `Нужно проверить ещё ` + `Один параметр.` → `Нужно проверить ещё один параметр`
    let processor = FragmentPostprocessor::new();
    let ctx = make_test_context("Нужно проверить ещё ", "", false);

    let (result, outcome) = processor.process_with_context("Один параметр.", Some(&ctx));

    assert_eq!(result, "один параметр");
    assert!(outcome.is_applied());
    assert_eq!(
        outcome,
        PostprocessOutcome::Applied {
            boundary: ContextBoundary::Continuation,
            removed_trailing_period: true,
            lowercased_initial_token: true,
        }
    );
}

#[test]
fn test_controlled_case_2_sentence_start_exact_fallback() {
    // Controlled case 2 из постановки задачи:
    // `Первое предложение. ` + `Один параметр.` → `Первое предложение. Один параметр.`
    let processor = FragmentPostprocessor::new();
    let ctx = make_test_context("Первое предложение. ", "", false);

    let (result, outcome) = processor.process_with_context("Один параметр.", Some(&ctx));

    assert_eq!(result, "Один параметр.");
    assert!(!outcome.is_applied());
    assert_eq!(
        outcome,
        PostprocessOutcome::Declined {
            boundary: ContextBoundary::SentenceStart,
            reason: DeclineReason::SentenceStartContext,
        }
    );
}

#[test]
fn test_terminal_period_rules() {
    let processor = FragmentPostprocessor::new();

    // Одиночная ASCII точка удаляется
    let (res, outcome) = processor.process_candidate("Параметр.", ContextBoundary::Continuation);
    assert_eq!(res, "параметр");
    assert_eq!(
        outcome,
        PostprocessOutcome::Applied {
            boundary: ContextBoundary::Continuation,
            removed_trailing_period: true,
            lowercased_initial_token: true,
        }
    );

    // Вопросительный знак сохраняется
    let (res, outcome) = processor.process_candidate("Параметр?", ContextBoundary::Continuation);
    assert_eq!(res, "параметр?");
    assert_eq!(
        outcome,
        PostprocessOutcome::Applied {
            boundary: ContextBoundary::Continuation,
            removed_trailing_period: false,
            lowercased_initial_token: true,
        }
    );

    // Восклицательный знак сохраняется
    let (res, outcome) = processor.process_candidate("Параметр!", ContextBoundary::Continuation);
    assert_eq!(res, "параметр!");
    assert_eq!(
        outcome,
        PostprocessOutcome::Applied {
            boundary: ContextBoundary::Continuation,
            removed_trailing_period: false,
            lowercased_initial_token: true,
        }
    );

    // Многоточие Unicode сохраняется
    let (res, outcome) = processor.process_candidate("Параметр…", ContextBoundary::Continuation);
    assert_eq!(res, "параметр…");
    assert_eq!(
        outcome,
        PostprocessOutcome::Applied {
            boundary: ContextBoundary::Continuation,
            removed_trailing_period: false,
            lowercased_initial_token: true,
        }
    );

    // Трёхточие ASCII сохраняется
    let (res, outcome) = processor.process_candidate("Параметр...", ContextBoundary::Continuation);
    assert_eq!(res, "параметр...");
    assert_eq!(
        outcome,
        PostprocessOutcome::Applied {
            boundary: ContextBoundary::Continuation,
            removed_trailing_period: false,
            lowercased_initial_token: true,
        }
    );

    // Двухточие сохраняется
    let (res, outcome) = processor.process_candidate("Параметр..", ContextBoundary::Continuation);
    assert_eq!(res, "параметр..");
    assert_eq!(
        outcome,
        PostprocessOutcome::Applied {
            boundary: ContextBoundary::Continuation,
            removed_trailing_period: false,
            lowercased_initial_token: true,
        }
    );
}

#[test]
fn test_unicode_ordinary_casing() {
    let processor = FragmentPostprocessor::new();

    // Русский язык
    let (res, _) = processor.process_candidate("Один параметр.", ContextBoundary::Continuation);
    assert_eq!(res, "один параметр");

    // Английский язык
    let (res, _) = processor.process_candidate("One parameter.", ContextBoundary::Continuation);
    assert_eq!(res, "one parameter");

    // Греческий язык
    let (res, _) = processor.process_candidate("Ένα παράμετρος.", ContextBoundary::Continuation);
    assert_eq!(res, "ένα παράμετρος");
}

#[test]
fn test_all_caps_and_acronym_preservation() {
    let processor = FragmentPostprocessor::new();

    // ALL CAPS / Акронимы сохраняются без lowercasing
    let (res, _) = processor.process_candidate("NASA launched.", ContextBoundary::Continuation);
    assert_eq!(res, "NASA launched");

    let (res, _) = processor.process_candidate("USA and UK.", ContextBoundary::Continuation);
    assert_eq!(res, "USA and UK");

    let (res, _) = processor.process_candidate("API endpoint.", ContextBoundary::Continuation);
    assert_eq!(res, "API endpoint");

    let (res, _) = processor.process_candidate("ВВП вырос.", ContextBoundary::Continuation);
    assert_eq!(res, "ВВП вырос");

    let (res, _) = processor.process_candidate("OK.", ContextBoundary::Continuation);
    assert_eq!(res, "OK");

    let (res, _) = processor.process_candidate("ID value.", ContextBoundary::Continuation);
    assert_eq!(res, "ID value");
}

#[test]
fn test_mixed_camel_pascal_case_preservation() {
    let processor = FragmentPostprocessor::new();

    // PascalCase
    let (res, _) =
        processor.process_candidate("ExampleDesktop answered.", ContextBoundary::Continuation);
    assert_eq!(res, "ExampleDesktop answered");

    let (res, _) =
        processor.process_candidate("PascalCase identifier.", ContextBoundary::Continuation);
    assert_eq!(res, "PascalCase identifier");

    let (res, _) = processor.process_candidate("McDonald system.", ContextBoundary::Continuation);
    assert_eq!(res, "McDonald system");

    // camelCase
    let (res, _) = processor.process_candidate("iPhone 15.", ContextBoundary::Continuation);
    assert_eq!(res, "iPhone 15");

    let (res, _) = processor.process_candidate("eBay store.", ContextBoundary::Continuation);
    assert_eq!(res, "eBay store");
}

#[test]
fn test_code_identifier_and_technical_token_preservation() {
    let processor = FragmentPostprocessor::new();

    // project-marker и технические дефисные токены
    let (res, _) =
        processor.process_candidate("project-marker updated.", ContextBoundary::Continuation);
    assert_eq!(res, "project-marker updated");

    let (res, _) =
        processor.process_candidate("project-marker created.", ContextBoundary::Continuation);
    assert_eq!(res, "project-marker created");

    let (res, _) = processor.process_candidate("--flag passed.", ContextBoundary::Continuation);
    assert_eq!(res, "--flag passed");

    let (res, _) = processor.process_candidate("foo_bar called.", ContextBoundary::Continuation);
    assert_eq!(res, "foo_bar called");
}

#[test]
fn test_digits_preservation() {
    let processor = FragmentPostprocessor::new();

    let (res, _) = processor.process_candidate("3D model.", ContextBoundary::Continuation);
    assert_eq!(res, "3D model");

    let (res, _) = processor.process_candidate("42 answers.", ContextBoundary::Continuation);
    assert_eq!(res, "42 answers");

    let (res, _) = processor.process_candidate("1st place.", ContextBoundary::Continuation);
    assert_eq!(res, "1st place");
}

#[test]
fn test_decimal_point_inside_number_allowed() {
    let processor = FragmentPostprocessor::new();

    // Число 2.0 внутри кандидата допустимо
    let (res, outcome) = processor.process_candidate("Версия 2.0.", ContextBoundary::Continuation);
    assert_eq!(res, "версия 2.0");
    assert!(outcome.is_applied());
}

#[test]
fn test_multiline_candidate_decline() {
    let processor = FragmentPostprocessor::new();

    let original = "Первая строка.\nВторая строка.";
    let (res, outcome) = processor.process_candidate(original, ContextBoundary::Continuation);
    assert_eq!(res.as_bytes(), original.as_bytes());
    assert_eq!(
        outcome,
        PostprocessOutcome::Declined {
            boundary: ContextBoundary::Continuation,
            reason: DeclineReason::MultilineCandidate,
        }
    );
}

#[test]
fn test_multi_sentence_candidate_decline() {
    let processor = FragmentPostprocessor::new();

    // Несколько предложений с внутренней точкой
    let original = "Первое предложение. Второе предложение.";
    let (res, outcome) = processor.process_candidate(original, ContextBoundary::Continuation);
    assert_eq!(res.as_bytes(), original.as_bytes());
    assert_eq!(
        outcome,
        PostprocessOutcome::Declined {
            boundary: ContextBoundary::Continuation,
            reason: DeclineReason::MultipleSentencesOrInternalPunctuation,
        }
    );

    // Внутренний вопросительный знак
    let original2 = "Что это? Ничего.";
    let (res2, outcome2) = processor.process_candidate(original2, ContextBoundary::Continuation);
    assert_eq!(res2.as_bytes(), original2.as_bytes());
    assert_eq!(
        outcome2,
        PostprocessOutcome::Declined {
            boundary: ContextBoundary::Continuation,
            reason: DeclineReason::MultipleSentencesOrInternalPunctuation,
        }
    );

    // Внутренний восклицательный знак
    let original3 = "Стой! Погоди.";
    let (res3, outcome3) = processor.process_candidate(original3, ContextBoundary::Continuation);
    assert_eq!(res3.as_bytes(), original3.as_bytes());
    assert_eq!(
        outcome3,
        PostprocessOutcome::Declined {
            boundary: ContextBoundary::Continuation,
            reason: DeclineReason::MultipleSentencesOrInternalPunctuation,
        }
    );
}

#[test]
fn test_confusing_structure_decline() {
    let processor = FragmentPostprocessor::new();

    // Маркированные и нумерованные списки
    let orig_bullet = "- Первый пункт.";
    let (res, outcome) = processor.process_candidate(orig_bullet, ContextBoundary::Continuation);
    assert_eq!(res.as_bytes(), orig_bullet.as_bytes());
    assert_eq!(
        outcome,
        PostprocessOutcome::Declined {
            boundary: ContextBoundary::Continuation,
            reason: DeclineReason::ConfusingStructure,
        }
    );

    let orig_num = "1. Первый пункт.";
    let (res, outcome) = processor.process_candidate(orig_num, ContextBoundary::Continuation);
    assert_eq!(res.as_bytes(), orig_num.as_bytes());
    assert_eq!(
        outcome,
        PostprocessOutcome::Declined {
            boundary: ContextBoundary::Continuation,
            reason: DeclineReason::ConfusingStructure,
        }
    );

    // Несбалансированные скобки
    let orig_paren = "Незакрытая скобка (пример.";
    let (res, outcome) = processor.process_candidate(orig_paren, ContextBoundary::Continuation);
    assert_eq!(res.as_bytes(), orig_paren.as_bytes());
    assert_eq!(
        outcome,
        PostprocessOutcome::Declined {
            boundary: ContextBoundary::Continuation,
            reason: DeclineReason::ConfusingStructure,
        }
    );
}

// ----------------------------------------------------------------------------
// 3. Тесты fallback и unavailable / mismatch / race semantics
// ----------------------------------------------------------------------------

#[test]
fn test_snapshot_unavailable_fallback_byte_for_byte() {
    let processor = FragmentPostprocessor::new();

    let candidate = "Один параметр.";
    let snap_pid_mismatch = FocusedTextSnapshot::Unavailable(UnavailableReason::PidMismatch {
        expected: 1000,
        actual: 2000,
    });
    let (res1, outcome1) = processor.process(candidate, &snap_pid_mismatch);
    assert_eq!(res1.as_bytes(), candidate.as_bytes());
    assert_eq!(
        outcome1,
        PostprocessOutcome::Unavailable {
            reason: "PID mismatch: expected 1000, got 2000".to_string(),
        }
    );

    let snap_epoch = FocusedTextSnapshot::Unavailable(UnavailableReason::FocusEpochChanged {
        before: 1,
        after: 2,
    });
    let (res2, outcome2) = processor.process(candidate, &snap_epoch);
    assert_eq!(res2.as_bytes(), candidate.as_bytes());
    assert_eq!(
        outcome2,
        PostprocessOutcome::Unavailable {
            reason: "focus epoch changed during read: before=1, after=2".to_string(),
        }
    );

    let snap_not_focused = FocusedTextSnapshot::Unavailable(UnavailableReason::SourceNotFocused);
    let (res3, outcome3) = processor.process(candidate, &snap_not_focused);
    assert_eq!(res3.as_bytes(), candidate.as_bytes());
    assert_eq!(
        outcome3,
        PostprocessOutcome::Unavailable {
            reason: "source is not focused".to_string(),
        }
    );
}

#[test]
fn test_no_whitespace_trimming_or_normalization() {
    let processor = FragmentPostprocessor::new();

    // Ведущие пробелы должны сохраниться точно
    let candidate = "   Один параметр.";
    let (res, outcome) = processor.process_candidate(candidate, ContextBoundary::Continuation);
    assert_eq!(res, "   один параметр");
    assert!(outcome.is_applied());

    // Завершающие пробелы при отсутствии завершающей точки сохраняются
    let candidate_ws = "   Один параметр   ";
    let (res_ws, outcome_ws) =
        processor.process_candidate(candidate_ws, ContextBoundary::Continuation);
    assert_eq!(res_ws, "   один параметр   ");
    assert!(outcome_ws.is_applied());
}
