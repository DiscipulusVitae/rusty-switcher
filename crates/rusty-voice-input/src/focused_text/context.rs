//! Типы данных и структуры контекста сфокусированного текста.
//!
//! # Политика конфиденциальности и безопасности:
//! - Содержимое текста (`text_before_caret`, `text_after_caret`) никогда не выводится в `Debug` или `Display`.
//! - Структура `FocusedTextContext` не реализует `Hash` для предотвращения несанкционированного хэширования полезной нагрузки.
//! - Смещения каретки и выделения измеряются в accessibility characters (Unicode codepoints),
//!   а срезы строк в Rust выполняются строго по границам UTF-8 скалярных значений через [`slice_by_char_indices`].

use serde::{Deserialize, Serialize};
use std::fmt;
use std::ops::Range;
use std::time::{Duration, SystemTime};

/// Максимальное количество символов accessibility до каретки.
pub const MAX_BEFORE_CARET_CHARS: usize = 256;

/// Максимальное количество символов accessibility после каретки.
pub const MAX_AFTER_CARET_CHARS: usize = 128;

/// Идентификатор процесса, владеющего доступным объектом.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessIdentity {
    /// Идентификатор процесса (PID).
    pub pid: u32,
    /// Идентификатор пользователя (UID), если доступен.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uid: Option<u32>,
}

impl ProcessIdentity {
    pub fn new(pid: u32, uid: Option<u32>) -> Self {
        Self { pid, uid }
    }
}

/// Структурная идентичность источника AT-SPI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceIdentity {
    /// Идентификатор процесса (PID).
    pub pid: u32,
    /// Роль AT-SPI (например, ROLE_ENTRY, ROLE_TEXT, ROLE_PARAGRAPH).
    pub role: u32,
    /// Человекочитаемое имя или метка доступного элемента.
    pub name: String,
    /// D-Bus object path источника, если доступен.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_path: Option<String>,
}

impl SourceIdentity {
    pub fn new(pid: u32, role: u32, name: impl Into<String>, object_path: Option<String>) -> Self {
        Self {
            pid,
            role,
            name: name.into(),
            object_path,
        }
    }
}

/// Спецификация ожидаемого целевого окна/процесса для валидации фокуса.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetSpec {
    /// Ожидаемый PID целевого приложения.
    pub expected_pid: u32,
    /// Ожидаемый UID (для проверки изоляции пользователя).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_uid: Option<u32>,
    /// Подстрока ожидаемого имени/метки доступного элемента (опционально).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_name_substring: Option<String>,
    /// Ожидаемый класс окна (wm_class), если применим.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_wm_class: Option<String>,
}

impl TargetSpec {
    pub fn new(expected_pid: u32) -> Self {
        Self {
            expected_pid,
            expected_uid: None,
            expected_name_substring: None,
            expected_wm_class: None,
        }
    }

    pub fn with_uid(mut self, uid: u32) -> Self {
        self.expected_uid = Some(uid);
        self
    }

    pub fn with_name_substring(mut self, name_sub: impl Into<String>) -> Self {
        self.expected_name_substring = Some(name_sub.into());
        self
    }

    pub fn with_wm_class(mut self, wm_class: impl Into<String>) -> Self {
        self.expected_wm_class = Some(wm_class.into());
        self
    }
}

/// Сырое чтение текста из источника AT-SPI (внутренняя структура адаптера).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawTextReading {
    /// Ограниченный текст перед кареткой (не более 256 символов).
    pub text_before_caret: String,
    /// Ограниченный текст после каретки (не более 128 символов).
    pub text_after_caret: String,
    /// Смещение каретки в символах accessibility.
    pub caret_offset: usize,
    /// Диапазон выделения в символах accessibility (если выделение активно).
    pub selection_range: Option<Range<usize>>,
    /// Общее количество символов accessibility в редактируемом поле.
    pub total_chars: usize,
}

/// Неизменяемый снимок контекста текста в сфокусированном редактируемом элементе.
///
/// Внимание к конфиденциальности: реализация `Debug` намеренно скрывает текст
/// и отображает только длины строк (`text_before_chars`, `text_after_chars`),
/// смещение каретки и метаданные валидации.
#[derive(Clone, PartialEq, Eq)]
pub struct FocusedTextContext {
    /// Идентичность цели (приложения / окна).
    pub target_identity: String,
    /// Идентичность источника AT-SPI (роль, имя, путь).
    pub source_identity: String,
    /// Идентичность процесса (PID, UID).
    pub process_identity: ProcessIdentity,
    /// Ограниченный текст до каретки (до 256 символов accessibility).
    pub text_before_caret: String,
    /// Ограниченный текст после каретки (до 128 символов accessibility).
    pub text_after_caret: String,
    /// Смещение каретки в символах accessibility (Unicode codepoints).
    pub caret_offset: usize,
    /// Диапазон текущего выделения (start..end в символах accessibility), если есть.
    pub selection_range: Option<Range<usize>>,
    /// Эпоха фокуса на момент чтения (монотонный счётчик переключений фокуса).
    pub focus_epoch: u64,
    /// Время наблюдения события AT-SPI.
    pub observed_at: SystemTime,
    /// Время непосредственного чтения текста.
    pub read_at: SystemTime,
    /// Время между фиксацией события и чтением (свежесть).
    pub freshness: Duration,
}

impl FocusedTextContext {
    /// Возвращает длину текста до каретки в символах (Unicode scalar values).
    pub fn before_char_count(&self) -> usize {
        self.text_before_caret.chars().count()
    }

    /// Возвращает длину текста после каретки в символах (Unicode scalar values).
    pub fn after_char_count(&self) -> usize {
        self.text_after_caret.chars().count()
    }

    /// Проверяет, пусто ли поле ввода (нет текста ни до, ни после каретки).
    pub fn is_empty(&self) -> bool {
        self.text_before_caret.is_empty() && self.text_after_caret.is_empty()
    }
}

impl fmt::Debug for FocusedTextContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FocusedTextContext")
            .field("target_identity", &self.target_identity)
            .field("source_identity", &self.source_identity)
            .field("process_identity", &self.process_identity)
            .field("text_before_chars", &self.before_char_count())
            .field("text_after_chars", &self.after_char_count())
            .field("caret_offset", &self.caret_offset)
            .field("selection_range", &self.selection_range)
            .field("focus_epoch", &self.focus_epoch)
            .field("observed_at", &self.observed_at)
            .field("read_at", &self.read_at)
            .field("freshness", &self.freshness)
            .finish()
    }
}

impl fmt::Display for FocusedTextContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "FocusedTextContext(pid={}, epoch={}, caret={}, before_chars={}, after_chars={}, freshness_ms={})",
            self.process_identity.pid,
            self.focus_epoch,
            self.caret_offset,
            self.before_char_count(),
            self.after_char_count(),
            self.freshness.as_millis()
        )
    }
}

/// Причина недоступности контекста сфокусированного текста.
///
/// Ни один из вариантов не содержит и не логирует пользовательский текст.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum UnavailableReason {
    /// Активный источник событий AT-SPI отсутствует.
    NoActiveSource,
    /// Несовпадение идентичности цели (ожидаемая и фактическая).
    TargetMismatch,
    /// Несовпадение PID процесса (ожидаемый и фактический).
    PidMismatch { expected: u32, actual: u32 },
    /// Несовпадение UID пользователя (ожидаемый и фактический).
    UidMismatch { expected: u32, actual: u32 },
    /// Источник не имеет состояния сфокусированности (FOCUSED).
    SourceNotFocused,
    /// Эпоха фокуса изменилась во время или непосредственно перед чтением.
    FocusEpochChanged { before: u64, after: u64 },
    /// Идентичность источника изменилась во время чтения.
    SourceIdentityChanged,
    /// Источник не предоставляет интерфейс `Atspi.Text`.
    TextInterfaceMissing,
    /// Ошибка при вызове методов интерфейса чтения текста.
    ReadFailed,
    /// Событие фокуса устарело по времени.
    StaleObservation { observed_ms: u64, read_ms: u64 },
    /// Некорректное смещение каретки (выходит за границы текста).
    InvalidCaretOffset { offset: usize, total_chars: usize },
    /// Адаптер недоступен (например, IPC сокет отключен или не запущен).
    AdapterUnavailable,
}

impl fmt::Display for UnavailableReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoActiveSource => write!(f, "no active AT-SPI source"),
            Self::TargetMismatch => write!(f, "target identity mismatch"),
            Self::PidMismatch { expected, actual } => {
                write!(f, "PID mismatch: expected {expected}, got {actual}")
            }
            Self::UidMismatch { expected, actual } => {
                write!(f, "UID mismatch: expected {expected}, got {actual}")
            }
            Self::SourceNotFocused => write!(f, "source is not focused"),
            Self::FocusEpochChanged { before, after } => {
                write!(
                    f,
                    "focus epoch changed during read: before={before}, after={after}"
                )
            }
            Self::SourceIdentityChanged => write!(f, "source identity changed"),
            Self::TextInterfaceMissing => write!(f, "source missing Atspi.Text interface"),
            Self::ReadFailed => write!(f, "AT-SPI text read failed"),
            Self::StaleObservation {
                observed_ms,
                read_ms,
            } => {
                write!(
                    f,
                    "stale observation: observed={observed_ms}ms, read={read_ms}ms"
                )
            }
            Self::InvalidCaretOffset {
                offset,
                total_chars,
            } => {
                write!(
                    f,
                    "invalid caret offset {offset} for total characters {total_chars}"
                )
            }
            Self::AdapterUnavailable => write!(f, "AT-SPI adapter unavailable"),
        }
    }
}

/// Результат получения контекста текста: доступен снимок или причина недоступности.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FocusedTextSnapshot {
    /// Контекст успешно получен и верифицирован.
    Available(FocusedTextContext),
    /// Контекст недоступен с указанием структурной причины.
    Unavailable(UnavailableReason),
}

impl FocusedTextSnapshot {
    /// Проверяет, доступен ли снимок контекста.
    pub fn is_available(&self) -> bool {
        matches!(self, Self::Available(_))
    }

    /// Возвращает ссылку на контекст, если он доступен.
    pub fn context(&self) -> Option<&FocusedTextContext> {
        match self {
            Self::Available(ctx) => Some(ctx),
            Self::Unavailable(_) => None,
        }
    }

    /// Возвращает причину недоступности, если контекст недоступен.
    pub fn unavailable_reason(&self) -> Option<&UnavailableReason> {
        match self {
            Self::Available(_) => None,
            Self::Unavailable(reason) => Some(reason),
        }
    }
}

/// Вычисляет срез строки по границам accessibility character offsets (Unicode scalar values / codepoints).
///
/// В AT-SPI смещения измеряются в accessibility characters (Unicode codepoints),
/// в то время как срезы строк в Rust `&str[start..end]` требуют UTF-8 байтовых смещений.
/// Данная функция гарантирует, что срез выполняется строго по границам UTF-8 символов,
/// предотвращая панику при работе с многобайтовыми символами (кириллица, emoji и др.).
pub fn slice_by_char_indices(s: &str, char_start: usize, char_end: usize) -> Option<&str> {
    if char_start > char_end {
        return None;
    }
    let mut byte_start = None;
    let mut byte_end = None;
    let mut current_char_idx = 0;

    if char_start == 0 {
        byte_start = Some(0);
    }
    if char_end == 0 {
        byte_end = Some(0);
    }

    for (byte_idx, _) in s.char_indices() {
        if current_char_idx == char_start {
            byte_start = Some(byte_idx);
        }
        if current_char_idx == char_end {
            byte_end = Some(byte_idx);
            break;
        }
        current_char_idx += 1;
    }

    if byte_start.is_none() && current_char_idx == char_start {
        byte_start = Some(s.len());
    }
    if byte_end.is_none() && current_char_idx == char_end {
        byte_end = Some(s.len());
    }

    match (byte_start, byte_end) {
        (Some(start), Some(end)) if start <= end && end <= s.len() => Some(&s[start..end]),
        _ => None,
    }
}
