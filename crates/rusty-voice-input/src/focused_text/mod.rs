//! Модуль FocusedTextContext (focused_text).
//!
//! Reusable read-only acquisition primitive поверх live AT-SPI событий:
//! ```text
//! focused editable → live AT-SPI source → identity/focus validation
//! → bounded text around caret → immutable FocusedTextContext snapshot
//! ```
//!
//! # Safety & Privacy Contract:
//! - Первичное получение источника только через активный live event loop (`event.source`).
//! - Никаких глобальных обходов дерева доступности (zero tree scan).
//! - Использование proven unbound `Atspi.Text` доступа без GI method-shadowing trap.
//! - Свежее чтение в момент запроса, кэш событий хранит только структурную идентичность.
//! - Bounded reads: не более 256 символов accessibility до каретки и 128 после.
//! - Текст полезной нагрузки никогда не логируется, не хэшируется и не сохраняется на диск.
//! - Двухфазная валидация: до и после чтения (PID, UID, focus state, focus epoch guard).
//! - Любое несовпадение или состояние гонки возвращает `Unavailable(reason)`.

pub mod acquisition;
pub mod adapter;
pub mod context;

#[cfg(test)]
mod tests;

pub use acquisition::FocusedTextAcquisition;
pub use adapter::{
    ActiveSourceState, AtspiTextAdapter, LiveAtspiTextAdapter, MockAtspiTextAdapter,
    DEFAULT_ATSPI_SOCKET_PATH,
};
pub use context::{
    slice_by_char_indices, FocusedTextContext, FocusedTextSnapshot, ProcessIdentity,
    RawTextReading, SourceIdentity, TargetSpec, UnavailableReason, MAX_AFTER_CARET_CHARS,
    MAX_BEFORE_CARET_CHARS,
};
