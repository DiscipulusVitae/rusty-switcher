//! Детерминированный context-aware postprocessor для SMART-фрагментов (fragment_postprocessor).
//!
//! # Назначение
//! Преобразует SMART-кандидат распознавания Gemini Live непосредственно перед
//! существующим Rusty Voice delivery (X11 SafeInserter / Wayland IBus) для
//! консервативного продолжения уже набранного пользователем предложения.
//!
//! # Инварианты безопасности и конфиденциальности
//! 1. Pure & Deterministic: преобразование не зависит от внешнего состояния, сети или случайности.
//! 2. Zero Vocabulary Duplication: не создаёт второй источник истины для словаря.
//! 3. Fail-Closed / Byte-For-Byte Fallback: при любой неопределённости, недоступности контекста,
//!    смене эпохи, активном выделении или неподходящей структуре кандидата результат
//!    строго совпадает с исходной строкой byte-for-byte.
//! 4. Strict Privacy: полезная нагрузка (пользовательский текст, фрагменты контекста, хэши)
//!    никогда не логируется в отчёты или системный журнал. Допустимы только структурные метки.
//! 5. Conservative Boundary Rules:
//!    - SentenceStart: пустой/пробельный контекст, граница строки/абзаца, терминальная
//!      пунктуация (`.`, `?`, `!`, `…`, `...`) с возможными закрывающими кавычками/скобками.
//!    - Continuation: надёжное наличие лексического текста (буквы/цифры) или однозначной
//!      нетерминальной пунктуации (`,`, `;`, `:`, `—`, `–`), строго без перехода на новую строку.
//!    - Ambiguous: любые спецсимволы, открывающие скобки, активное выделение, неясная структура.
//! 6. Conservative Candidate Transformations:
//!    - Удаление ровно одной конечной ASCII `.`; символы `?`, `!`, `…`, многоточия `..`, `...`
//!      и внутренняя пунктуация строго сохраняются.
//!    - Строчный регистр (lowercase) применяется исключительно к первому узкому ordinary
//!      title-cased лексическому токену. ALL CAPS, акронимы, mixed/camel/Pascal case, цифры,
//!      идентификаторы и технические токены (`project-marker` и аналоги) строго сохраняются.
//!    - Пробелы не триммятся и не нормализуются.

use crate::focused_text::context::{FocusedTextContext, FocusedTextSnapshot};
use serde::{Deserialize, Serialize};

#[cfg(test)]
mod tests;

/// Классификация границы контекста перед кареткой.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ContextBoundary {
    /// Начало нового предложения (пустой ввод, новая строка или терминальная пунктуация).
    SentenceStart,
    /// Продолжение существующего предложения (лексический текст или нетерминальная пунктуация).
    Continuation,
    /// Неопределённый контекст (спецсимволы, активное выделение, нестандартная структура).
    Ambiguous,
}

impl ContextBoundary {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::SentenceStart => "SentenceStart",
            Self::Continuation => "Continuation",
            Self::Ambiguous => "Ambiguous",
        }
    }
}

/// Причина отклонения постобработки фрагмента.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeclineReason {
    /// Постобработка отключена конфигурацией.
    Disabled,
    /// Кандидат пуст или состоит только из пробелов.
    EmptyCandidate,
    /// Кандидат содержит переводы строк (многострочный ввод).
    MultilineCandidate,
    /// Кандидат содержит несколько предложений или внутреннюю терминальную пунктуацию.
    MultipleSentencesOrInternalPunctuation,
    /// Непонятная или сложная структура кандидата (списки, цитаты, несбалансированные скобки).
    ConfusingStructure,
    /// Контекст перед кареткой классифицирован как начало предложения.
    SentenceStartContext,
    /// Контекст перед кареткой классифицирован как неопределённый.
    AmbiguousContext,
    /// В поле ввода активно выделение текста.
    ActiveSelection,
    /// Контекст текста недоступен (ошибка или отсутствие snapshot).
    UnavailableContext,
}

/// Структурный результат выполнения постобработки фрагмента (без полезной нагрузки).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PostprocessOutcome {
    /// Постобработка успешно применена к кандидату.
    Applied {
        boundary: ContextBoundary,
        removed_trailing_period: bool,
        lowercased_initial_token: bool,
    },
    /// Постобработка консервативно отклонена с возвратом точного оригинала byte-for-byte.
    Declined {
        boundary: ContextBoundary,
        reason: DeclineReason,
    },
    /// Контекст был недоступен, возврат точного оригинала byte-for-byte.
    Unavailable { reason: String },
}

impl PostprocessOutcome {
    pub fn is_applied(&self) -> bool {
        matches!(self, Self::Applied { .. })
    }
}

/// Детерминированный context-aware postprocessor фрагментов речи.
#[derive(Debug, Clone, Default)]
pub struct FragmentPostprocessor;

impl FragmentPostprocessor {
    pub fn new() -> Self {
        Self
    }

    /// Классифицирует контекст текста непосредственно перед кареткой.
    pub fn classify_boundary(text_before_caret: &str, has_selection: bool) -> ContextBoundary {
        // 1. Если активно выделение — вставка может заменить выделенный текст или изменить каретку
        if has_selection {
            return ContextBoundary::Ambiguous;
        }

        // 2. Пустой контекст или только пробелы/переводы строк -> начало предложения
        if text_before_caret.is_empty() || text_before_caret.trim().is_empty() {
            return ContextBoundary::SentenceStart;
        }

        // 3. Проверка границы строки/абзаца: если после последнего \n или \r только пробелы
        if let Some(last_nl_idx) = text_before_caret.rfind(['\n', '\r']) {
            let after_nl = &text_before_caret[last_nl_idx + 1..];
            if after_nl.trim().is_empty() {
                return ContextBoundary::SentenceStart;
            }
        }

        // 4. Отсекаем завершающие горизонтальные пробелы и табуляции на текущей строке
        let trimmed = text_before_caret.trim_end_matches([' ', '\t']);
        if trimmed.is_empty() {
            return ContextBoundary::SentenceStart;
        }

        // 5. Проверяем терминальную пунктуацию с возможными закрывающими кавычками и скобками
        // Закрывающие кавычки: ', ", ”, ’, »
        // Закрывающие скобки: ), ], }, >
        let before_closing =
            trimmed.trim_end_matches(['\'', '"', '”', '’', '»', ')', ']', '}', '>']);
        if before_closing.is_empty() {
            return ContextBoundary::Ambiguous;
        }

        if before_closing.ends_with('?')
            || before_closing.ends_with('!')
            || before_closing.ends_with('…')
            || before_closing.ends_with("...")
        {
            return ContextBoundary::SentenceStart;
        }

        if before_closing.ends_with('.') {
            // Если перед точкой ещё одна точка (..), это не обычная точка предложения
            if before_closing.ends_with("..") && !before_closing.ends_with("...") {
                return ContextBoundary::Ambiguous;
            }
            return ContextBoundary::SentenceStart;
        }

        // 6. Проверяем однозначную нетерминальную пунктуацию (comma, semicolon, colon, dashes)
        if trimmed.ends_with(',')
            || trimmed.ends_with(';')
            || trimmed.ends_with(':')
            || trimmed.ends_with('—')
            || trimmed.ends_with('–')
        {
            return ContextBoundary::Continuation;
        }
        if trimmed.ends_with('-') && !trimmed.ends_with("--") {
            return ContextBoundary::Continuation;
        }

        // 7. Проверяем strong evidence лексического текста (буквы или цифры)
        if let Some(last_char) = trimmed.chars().last() {
            if last_char.is_alphabetic() || last_char.is_numeric() {
                return ContextBoundary::Continuation;
            }
        }

        // 8. Все остальные символы (@, #, $, %, ^, &, *, /, \, |, <, _, открывающие скобки)
        ContextBoundary::Ambiguous
    }

    /// Проверяет пригодность кандидата для постобработки продолжения предложения.
    pub fn validate_candidate(candidate: &str) -> Result<(), DeclineReason> {
        // Кандидат не должен быть пустым
        if candidate.is_empty() || candidate.trim().is_empty() {
            return Err(DeclineReason::EmptyCandidate);
        }

        // Single-line constraint: без переводов строк
        if candidate.contains('\n') || candidate.contains('\r') {
            return Err(DeclineReason::MultilineCandidate);
        }

        let trimmed_start = candidate.trim_start();

        // Проверка структурных маркеров списков и цитат
        if trimmed_start.starts_with("- ")
            || trimmed_start.starts_with("* ")
            || trimmed_start.starts_with("+ ")
            || trimmed_start.starts_with("# ")
            || trimmed_start.starts_with("```")
            || trimmed_start.starts_with("> ")
        {
            return Err(DeclineReason::ConfusingStructure);
        }

        // Проверка нумерованных списков ("1. ")
        if let Some((num, _)) = trimmed_start.split_once(". ") {
            if !num.is_empty() && num.chars().all(|c| c.is_ascii_digit()) {
                return Err(DeclineReason::ConfusingStructure);
            }
        }

        // Управляющие символы кроме пробела и табуляции
        if candidate.chars().any(|c| c.is_control() && c != '\t') {
            return Err(DeclineReason::ConfusingStructure);
        }

        // Баланс парных скобок
        if candidate.matches('(').count() != candidate.matches(')').count()
            || candidate.matches('[').count() != candidate.matches(']').count()
            || candidate.matches('{').count() != candidate.matches('}').count()
        {
            return Err(DeclineReason::ConfusingStructure);
        }

        // Проверка на несколько предложений и внутреннюю терминальную пунктуацию (. ? ! … ...)
        let tail_len = if candidate.ends_with("...") {
            3
        } else if candidate.ends_with("..") {
            2
        } else if candidate.ends_with('.')
            || candidate.ends_with('?')
            || candidate.ends_with('!')
            || candidate.ends_with('…')
        {
            candidate.chars().last().map(|c| c.len_utf8()).unwrap_or(0)
        } else {
            0
        };

        let prefix = &candidate[..candidate.len().saturating_sub(tail_len)];

        // Запрет внутренних ?, !, … и ...
        if prefix.contains('?')
            || prefix.contains('!')
            || prefix.contains('…')
            || prefix.contains("...")
        {
            return Err(DeclineReason::MultipleSentencesOrInternalPunctuation);
        }

        // Запрет внутренних точек, кроме десятичных разделителей между цифрами (например "2.0")
        if prefix.contains('.') {
            let bytes = prefix.as_bytes();
            for i in 0..bytes.len() {
                if bytes[i] == b'.' {
                    let prev_digit = i > 0 && bytes[i - 1].is_ascii_digit();
                    let next_digit = i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit();
                    if !(prev_digit && next_digit) {
                        return Err(DeclineReason::MultipleSentencesOrInternalPunctuation);
                    }
                }
            }
        }

        Ok(())
    }

    /// Проверяет, является ли токен узким обычным title-cased словом.
    ///
    /// Критерии ordinary title-cased:
    /// - Состоит строго из буквенных символов (`char::is_alphabetic`).
    /// - Длина не менее 2 символов.
    /// - Первый символ — в верхнем регистре (`first.is_uppercase()`).
    /// - Все последующие символы — в нижнем регистре (`rest.all(is_lowercase)`).
    /// - Не содержит дефисов, подчёркиваний, цифр, технических знаков (`project-marker`).
    /// - Не является ALL CAPS или акронимом ("USA", "NASA", "API", "ВВП", "OK").
    /// - Не является mixed/camel/Pascal case ("ExampleDesktop", "McDonald", "PascalCase").
    pub fn is_ordinary_title_cased(token: &str) -> bool {
        if token.chars().count() < 2 {
            return false;
        }

        // Все символы должны быть буквами (никаких цифр, дефисов, подчёркиваний)
        if !token.chars().all(|c| c.is_alphabetic()) {
            return false;
        }

        let mut chars = token.chars();
        let first = chars.next().unwrap();
        if !first.is_uppercase() {
            return false;
        }

        // Все последующие символы должны быть строго в нижнем регистре
        chars.all(|c| c.is_lowercase())
    }

    /// Выполняет чистую постобработку кандидата на основе снимка сфокусированного текста.
    ///
    /// При любой неопределённости или отсутствии snapshot возвращается точный оригинал byte-for-byte.
    pub fn process(
        &self,
        candidate: &str,
        snapshot: &FocusedTextSnapshot,
    ) -> (String, PostprocessOutcome) {
        match snapshot {
            FocusedTextSnapshot::Available(ctx) => self.process_with_context(candidate, Some(ctx)),
            FocusedTextSnapshot::Unavailable(reason) => (
                candidate.to_string(),
                PostprocessOutcome::Unavailable {
                    reason: reason.to_string(),
                },
            ),
        }
    }

    /// Выполняет чистую постобработку кандидата с явно переданным контекстом.
    pub fn process_with_context(
        &self,
        candidate: &str,
        context: Option<&FocusedTextContext>,
    ) -> (String, PostprocessOutcome) {
        let Some(ctx) = context else {
            return (
                candidate.to_string(),
                PostprocessOutcome::Unavailable {
                    reason: "no_context".to_string(),
                },
            );
        };

        let has_selection = ctx.selection_range.is_some();
        let boundary = Self::classify_boundary(&ctx.text_before_caret, has_selection);

        self.process_candidate(candidate, boundary)
    }

    /// Выполняет чистую постобработку кандидата для заданной границы контекста.
    pub fn process_candidate(
        &self,
        candidate: &str,
        boundary: ContextBoundary,
    ) -> (String, PostprocessOutcome) {
        match boundary {
            ContextBoundary::SentenceStart => (
                candidate.to_string(),
                PostprocessOutcome::Declined {
                    boundary,
                    reason: DeclineReason::SentenceStartContext,
                },
            ),
            ContextBoundary::Ambiguous => (
                candidate.to_string(),
                PostprocessOutcome::Declined {
                    boundary,
                    reason: DeclineReason::AmbiguousContext,
                },
            ),
            ContextBoundary::Continuation => {
                if let Err(reason) = Self::validate_candidate(candidate) {
                    return (
                        candidate.to_string(),
                        PostprocessOutcome::Declined { boundary, reason },
                    );
                }

                // 1. Проверка на удаление ровно одной конечной ASCII '.'
                let ends_with_single_ascii_dot =
                    candidate.ends_with('.') && !candidate.ends_with("..") && candidate.len() > 1;

                // 2. Поиск начального лексического токена с сохранением ведущих пробелов
                let leading_ws_len = candidate
                    .chars()
                    .take_while(|c| c.is_whitespace())
                    .map(|c| c.len_utf8())
                    .sum();
                let non_ws = &candidate[leading_ws_len..];

                // Первый токен должен быть обычным lexical token. Разрешаем только
                // sentence-terminal punctuation в конце всего кандидата; punctuation
                // внутри первого токена (например `Один, параметр`) делает casing
                // неоднозначным и сохраняет исходную строку.
                let first_chunk = non_ws.split_whitespace().next().unwrap_or("");
                let first_chunk_without_terminal =
                    first_chunk.trim_end_matches(['.', '?', '!', '…']);
                let is_terminal_suffix = first_chunk.len() != first_chunk_without_terminal.len()
                    && non_ws == first_chunk;
                let is_title_cased = (first_chunk == first_chunk_without_terminal
                    || is_terminal_suffix)
                    && Self::is_ordinary_title_cased(first_chunk_without_terminal);

                if !ends_with_single_ascii_dot && !is_title_cased {
                    // Никаких преобразований не требуется — возвращаем оригинал
                    return (
                        candidate.to_string(),
                        PostprocessOutcome::Declined {
                            boundary,
                            reason: DeclineReason::SentenceStartContext,
                        },
                    );
                }

                // Выполняем преобразование
                let mut transformed = String::with_capacity(candidate.len());

                // Добавляем ведущие пробелы без изменений
                transformed.push_str(&candidate[..leading_ws_len]);

                if is_title_cased {
                    let mut chars = non_ws.chars();
                    if let Some(first) = chars.next() {
                        for lower_char in first.to_lowercase() {
                            transformed.push(lower_char);
                        }
                        transformed.push_str(chars.as_str());
                    }
                } else {
                    transformed.push_str(non_ws);
                }

                if ends_with_single_ascii_dot {
                    // Удаляем ровно одну конечную ASCII точку
                    if transformed.ends_with('.') {
                        transformed.pop();
                    }
                }

                (
                    transformed,
                    PostprocessOutcome::Applied {
                        boundary,
                        removed_trailing_period: ends_with_single_ascii_dot,
                        lowercased_initial_token: is_title_cased,
                    },
                )
            }
        }
    }
}
