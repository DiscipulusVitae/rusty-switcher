use crate::clipboard::{ClipboardBackend, ClipboardError, MultiMimeClipboardGuard};
use crate::focus_guard::{check_focus_match, emit_focus_mismatch_notification, FocusProvider};
use crate::injection::{InjectionError, PasteInjector};
use std::time::Duration;

pub const DEFAULT_PASTE_SETTLE: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InsertionOutcome {
    SkippedEmptyTranscript,
    FocusMismatch {
        expected: String,
        actual: String,
    },
    Success {
        action_id: String,
        restored_mimes: usize,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum InsertionError {
    #[error("Ошибка проверки фокуса: {0}")]
    FocusCheckFailed(String),
    #[error("Ошибка снапшота clipboard: {0}")]
    SnapshotFailed(#[from] ClipboardError),
    #[error("Ошибка эмуляции paste: {error}")]
    InjectionFailed {
        error: InjectionError,
        restoration_error: Option<ClipboardError>,
    },
    #[error("Ошибка восстановления исходного clipboard: {0}")]
    RestorationFailed(ClipboardError),
}

pub struct SafeInserter<F: FocusProvider, I: PasteInjector, C: ClipboardBackend> {
    focus_provider: F,
    injector: I,
    clipboard: C,
    paste_settle: Duration,
}

impl<F: FocusProvider, I: PasteInjector, C: ClipboardBackend> SafeInserter<F, I, C> {
    pub fn new(focus_provider: F, injector: I, clipboard: C) -> Self {
        Self::with_settle(focus_provider, injector, clipboard, DEFAULT_PASTE_SETTLE)
    }

    pub fn with_settle(
        focus_provider: F,
        injector: I,
        clipboard: C,
        paste_settle: Duration,
    ) -> Self {
        Self {
            focus_provider,
            injector,
            clipboard,
            paste_settle,
        }
    }

    /// Ordering:
    /// focus check -> snapshot -> temporary offer -> InjectPaste -> restore
    pub fn insert(
        &self,
        initial_focus: &str,
        transcript: &str,
        action_id: &str,
    ) -> Result<InsertionOutcome, InsertionError> {
        // 1. Пустой/whitespace-only transcript не меняет clipboard и не вызывает InjectPaste.
        let trimmed = transcript.trim();
        if trimmed.is_empty() {
            return Ok(InsertionOutcome::SkippedEmptyTranscript);
        }

        // 2. Focus check непосредственно перед temporary clipboard mutation / paste.
        let current_focus = self
            .focus_provider
            .get_focus_identity()
            .map_err(|e| InsertionError::FocusCheckFailed(e.to_string()))?;

        if !check_focus_match(initial_focus, &current_focus) {
            emit_focus_mismatch_notification();
            // Mismatch: transcript удаляется из RAM (drop), clipboard не мутирован.
            return Ok(InsertionOutcome::FocusMismatch {
                expected: initial_focus.to_string(),
                actual: current_focus,
            });
        }

        // 3. Snapshot текущего clipboard offer (fail closed, только в RAM).
        let snapshot = self
            .clipboard
            .snapshot()
            .map_err(InsertionError::SnapshotFailed)?;
        let mime_count = snapshot.mime_types().len();

        // 4. Temporary offer под защитой RAII guard
        let mut guard = MultiMimeClipboardGuard::new(&self.clipboard, snapshot);
        self.clipboard
            .offer_text(trimmed)
            .map_err(InsertionError::SnapshotFailed)?;

        // 5. InjectPaste через D-Bus InjectionServer
        if let Err(inject_err) = self.injector.inject_paste(action_id) {
            let restore_err = guard.restore().err();
            return Err(InsertionError::InjectionFailed {
                error: inject_err,
                restoration_error: restore_err,
            });
        }

        // 6. Bounded settle delay
        if self.paste_settle > Duration::ZERO {
            std::thread::sleep(self.paste_settle);
        }

        // 7. Восстановление исходного multi-MIME offer
        guard.restore().map_err(InsertionError::RestorationFailed)?;

        Ok(InsertionOutcome::Success {
            action_id: action_id.to_string(),
            restored_mimes: mime_count,
        })
    }
}
