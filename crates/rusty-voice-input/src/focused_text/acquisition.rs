//! Основной примитив получения снимка сфокусированного текста (FocusedTextAcquisition).
//!
//! Обеспечивает строгое соблюдение safety constraints:
//! 1. Первичный источник получается только из активного live AT-SPI listener (`event.source`).
//! 2. Никаких глобальных обходов дерева доступности (zero tree crawl).
//! 3. Свежее чтение в момент запроса (кэш событий хранит только структурную идентичность).
//! 4. Ограниченный объём чтения (bounded reads: до 256 символов до каретки, до 128 после).
//! 5. Двухфазная валидация (immediate pre-read и post-read validation):
//!    - совпадение сессии / пользователя;
//!    - совпадение целевого PID;
//!    - стабильность идентичности источника;
//!    - наличие фокуса на источнике до и после чтения;
//!    - неизменность эпохи фокуса (focus epoch guard).
//! 6. При любом несоответствии или гонке возвращается `Unavailable(reason)`,
//!    полезная нагрузка никогда не логируется, не хэшируется и не сохраняется на диск.

use crate::focused_text::adapter::AtspiTextAdapter;
use crate::focused_text::context::{
    FocusedTextContext, FocusedTextSnapshot, TargetSpec, UnavailableReason, MAX_AFTER_CARET_CHARS,
    MAX_BEFORE_CARET_CHARS,
};
use std::time::{Duration, SystemTime};

/// Примитив сбора контекста сфокусированного текста.
pub struct FocusedTextAcquisition<A: AtspiTextAdapter> {
    adapter: A,
    current_uid: Option<u32>,
}

impl<A: AtspiTextAdapter> FocusedTextAcquisition<A> {
    /// Создаёт новый экземпляр примитива с заданным адаптером.
    pub fn new(adapter: A) -> Self {
        let current_uid = Self::detect_current_uid();
        Self {
            adapter,
            current_uid,
        }
    }

    /// Создаёт экземпляр с явно заданным UID для тестирования изоляции пользователя.
    pub fn with_uid(adapter: A, current_uid: Option<u32>) -> Self {
        Self {
            adapter,
            current_uid,
        }
    }

    /// Возвращает ссылку на используемый адаптер.
    pub fn adapter(&self) -> &A {
        &self.adapter
    }

    /// Выполняет получение снимка сфокусированного текста с полной двухфазной валидацией.
    pub fn acquire_snapshot(&self, target: &TargetSpec) -> FocusedTextSnapshot {
        // --- 1. Immediate pre-read validation ---

        // 1.1. Получение активного источника из live event listener
        let active_state = match self.adapter.get_active_source() {
            Ok(Some(s)) => s,
            Ok(None) => return FocusedTextSnapshot::Unavailable(UnavailableReason::NoActiveSource),
            Err(e) => return FocusedTextSnapshot::Unavailable(e),
        };

        // 1.2. Проверка наличия фокуса у источника
        if !active_state.is_focused {
            return FocusedTextSnapshot::Unavailable(UnavailableReason::SourceNotFocused);
        }

        // 1.3. Проверка наличия интерфейса Text
        if !active_state.has_text_iface {
            return FocusedTextSnapshot::Unavailable(UnavailableReason::TextInterfaceMissing);
        }

        // 1.4. Проверка совпадения PID с ожидаемой целью
        if active_state.identity.pid != target.expected_pid {
            return FocusedTextSnapshot::Unavailable(UnavailableReason::PidMismatch {
                expected: target.expected_pid,
                actual: active_state.identity.pid,
            });
        }

        // 1.5. Проверка совпадения UID (изоляция сессии/пользователя)
        let expected_uid = target.expected_uid.or(self.current_uid);
        if let (Some(exp_uid), Some(act_uid)) = (expected_uid, active_state.process_identity.uid) {
            if exp_uid != act_uid {
                return FocusedTextSnapshot::Unavailable(UnavailableReason::UidMismatch {
                    expected: exp_uid,
                    actual: act_uid,
                });
            }
        }

        // 1.6. Проверка ожидаемой подстроки имени/метки источника (если задана)
        if let Some(ref name_sub) = target.expected_name_substring {
            if !active_state.identity.name.contains(name_sub) {
                return FocusedTextSnapshot::Unavailable(UnavailableReason::TargetMismatch);
            }
        }

        // Фиксация эпохи фокуса и времени наблюдения перед чтением
        let epoch_before = active_state.focus_epoch;
        let observed_at = active_state.observed_at;

        // --- 2. Fresh read ---

        // Вызов ограниченного чтения текста через proven unbound Atspi.Text путь
        let reading = match self.adapter.read_text_context(
            &active_state.identity,
            MAX_BEFORE_CARET_CHARS,
            MAX_AFTER_CARET_CHARS,
        ) {
            Ok(r) => r,
            Err(e) => return FocusedTextSnapshot::Unavailable(e),
        };

        // --- 3. Immediate post-read validation ---

        // 3.1. Проверка, что источник сохраняет фокус после чтения
        let still_focused = match self.adapter.validate_source_focus(&active_state.identity) {
            Ok(f) => f,
            Err(e) => return FocusedTextSnapshot::Unavailable(e),
        };
        if !still_focused {
            return FocusedTextSnapshot::Unavailable(UnavailableReason::SourceNotFocused);
        }

        // 3.2. Проверка, что эпоха фокуса не изменилась во время чтения (защита от гонок)
        let epoch_after = self.adapter.current_epoch();
        if epoch_after != epoch_before {
            return FocusedTextSnapshot::Unavailable(UnavailableReason::FocusEpochChanged {
                before: epoch_before,
                after: epoch_after,
            });
        }

        // 3.3. Проверка, что активный источник по-прежнему идентичен (защита от смены источника)
        let current_active = match self.adapter.get_active_source() {
            Ok(Some(source)) => source,
            Ok(None) => return FocusedTextSnapshot::Unavailable(UnavailableReason::NoActiveSource),
            Err(_) => {
                return FocusedTextSnapshot::Unavailable(UnavailableReason::AdapterUnavailable)
            }
        };
        if current_active.identity != active_state.identity
            || current_active.process_identity != active_state.process_identity
            || !current_active.is_focused
        {
            return FocusedTextSnapshot::Unavailable(UnavailableReason::SourceIdentityChanged);
        }

        // --- 4. Bounded snapshot construction ---

        let read_at = SystemTime::now();
        let freshness = read_at
            .duration_since(observed_at)
            .unwrap_or(Duration::ZERO);

        let target_identity = format!(
            "PID:{}:{}",
            active_state.identity.pid, active_state.identity.name
        );
        let source_identity = format!(
            "ROLE:{}:{}",
            active_state.identity.role, active_state.identity.name
        );

        FocusedTextSnapshot::Available(FocusedTextContext {
            target_identity,
            source_identity,
            process_identity: active_state.process_identity,
            text_before_caret: reading.text_before_caret,
            text_after_caret: reading.text_after_caret,
            caret_offset: reading.caret_offset,
            selection_range: reading.selection_range,
            focus_epoch: epoch_before,
            observed_at,
            read_at,
            freshness,
        })
    }

    fn detect_current_uid() -> Option<u32> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            std::fs::metadata("/proc/self").map(|m| m.uid()).ok()
        }
        #[cfg(not(unix))]
        {
            None
        }
    }
}
