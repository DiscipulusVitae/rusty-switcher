use super::atoms::X11Atoms;
use super::manager::{TemporaryClipboardProof, X11ClipboardError, X11ClipboardManager};
use super::target::{
    get_active_target_identity_with_resolver, validate_target_with_fallback,
    ExecutableResolutionErrorKind, ProcExeResolver, RealProcExeResolver, TargetAuthorization,
    TargetClassificationError, X11TargetIdentity, CODEX_EXPECTED_EXECUTABLE,
};
use crate::injection::{InjectionError, PasteInjector};
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use x11rb::connection::Connection;

pub const DEFAULT_PASTE_SETTLE: Duration = Duration::from_millis(200);

/// Максимальное число повторных попыток при гонке владельца clipboard (initial attempt + 2 retries = 3 попытки)
pub const MAX_CLIPBOARD_ACQUISITION_RETRIES: usize = 2;
pub const MAX_CLIPBOARD_ACQUISITION_ATTEMPTS: usize = 1 + MAX_CLIPBOARD_ACQUISITION_RETRIES;

pub fn format_clipboard_race_diagnostic(attempt: usize) -> String {
    format!("rusty-voice-input: clipboard pre-mutation owner race attempt={attempt}")
}

pub fn format_clipboard_resnapshot_diagnostic(attempt: usize) -> String {
    format!("rusty-voice-input: clipboard resnapshot attempt={attempt}")
}

pub fn format_clipboard_acquired_diagnostic(attempt: usize) -> String {
    format!("rusty-voice-input: clipboard transaction acquired attempt={attempt}")
}

pub fn format_clipboard_proof_diagnostic(proof: TemporaryClipboardProof) -> String {
    format!(
        "rusty-voice-input: clipboard ownership proof generation={} owner=0x{:x}",
        proof.generation, proof.owner
    )
}

/// Логирование диагностического маркера гонки владельца clipboard перед временной мутацией (structural diagnostics)
pub fn log_clipboard_race_diagnostic(attempt: usize) {
    eprintln!("{}", format_clipboard_race_diagnostic(attempt));
}

/// Логирование диагностического маркера повторного создания снапшота clipboard
pub fn log_clipboard_resnapshot_diagnostic(attempt: usize) {
    eprintln!("{}", format_clipboard_resnapshot_diagnostic(attempt));
}

/// Логирование диагностического маркера успешного захвата clipboard transaction
pub fn log_clipboard_acquired_diagnostic(attempt: usize) {
    eprintln!("{}", format_clipboard_acquired_diagnostic(attempt));
}

pub fn log_clipboard_proof_diagnostic(proof: TemporaryClipboardProof) {
    eprintln!("{}", format_clipboard_proof_diagnostic(proof));
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum X11InsertionOutcome {
    SkippedEmptyTranscript,
    UnsupportedTarget {
        reason: String,
        category: Option<ExecutableResolutionErrorKind>,
    },
    FocusMismatch {
        expected: String,
        actual: String,
    },
    Success {
        action_id: String,
        restored_mimes: usize,
    },
}

impl X11InsertionOutcome {
    pub fn resolution_category(&self) -> Option<ExecutableResolutionErrorKind> {
        match self {
            Self::UnsupportedTarget { category, .. } => *category,
            _ => None,
        }
    }

    pub fn unsupported_reason(&self) -> Option<&str> {
        match self {
            Self::UnsupportedTarget { reason, .. } => Some(reason.as_str()),
            _ => None,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum X11InsertionError {
    #[error("Target classification error: {0}")]
    TargetClassification(#[from] TargetClassificationError),
    #[error("X11 clipboard error: {0}")]
    Clipboard(#[from] X11ClipboardError),
    #[error("Injection paste failed: {error}")]
    InjectionFailed {
        error: InjectionError,
        restoration_error: Option<X11ClipboardError>,
    },
    #[error("X11 clipboard ownership proof failed before paste: {error}")]
    OwnershipProofFailed {
        error: X11ClipboardError,
        restoration_error: Option<X11ClipboardError>,
    },
    #[error("X11 connection error: {0}")]
    Connection(String),
}

pub struct X11SafeInserter<I: PasteInjector, R: ProcExeResolver = RealProcExeResolver> {
    display_name: Option<String>,
    manager: Arc<X11ClipboardManager>,
    injector: I,
    allowed_executable: Option<String>,
    paste_settle: Duration,
    fallback_wm_class: Option<(String, String)>,
    resolver: R,
}

impl<I: PasteInjector> X11SafeInserter<I, RealProcExeResolver> {
    pub fn new(display_name: Option<&str>, manager: Arc<X11ClipboardManager>, injector: I) -> Self {
        Self::with_details(display_name, manager, injector, None, DEFAULT_PASTE_SETTLE)
    }

    pub fn with_details(
        display_name: Option<&str>,
        manager: Arc<X11ClipboardManager>,
        injector: I,
        allowed_executable: Option<&str>,
        paste_settle: Duration,
    ) -> Self {
        Self::with_fallback_and_resolver(
            display_name,
            manager,
            injector,
            allowed_executable,
            paste_settle,
            None,
            RealProcExeResolver,
        )
    }

    pub fn with_fallback(
        display_name: Option<&str>,
        manager: Arc<X11ClipboardManager>,
        injector: I,
        allowed_executable: Option<&str>,
        paste_settle: Duration,
        fallback_wm_class: Option<(&str, &str)>,
    ) -> Self {
        Self::with_fallback_and_resolver(
            display_name,
            manager,
            injector,
            allowed_executable,
            paste_settle,
            fallback_wm_class,
            RealProcExeResolver,
        )
    }
}

impl<I: PasteInjector, R: ProcExeResolver> X11SafeInserter<I, R> {
    pub fn with_resolver(
        display_name: Option<&str>,
        manager: Arc<X11ClipboardManager>,
        injector: I,
        allowed_executable: Option<&str>,
        paste_settle: Duration,
        resolver: R,
    ) -> Self {
        Self::with_fallback_and_resolver(
            display_name,
            manager,
            injector,
            allowed_executable,
            paste_settle,
            None,
            resolver,
        )
    }

    pub fn with_fallback_and_resolver(
        display_name: Option<&str>,
        manager: Arc<X11ClipboardManager>,
        injector: I,
        allowed_executable: Option<&str>,
        paste_settle: Duration,
        fallback_wm_class: Option<(&str, &str)>,
        resolver: R,
    ) -> Self {
        Self {
            display_name: display_name.map(str::to_string),
            manager,
            injector,
            allowed_executable: allowed_executable.map(str::to_string),
            paste_settle,
            fallback_wm_class: fallback_wm_class
                .map(|(inst, cls)| (inst.to_string(), cls.to_string())),
            resolver,
        }
    }

    pub fn insert(
        &self,
        expected_target: Option<&X11TargetIdentity>,
        transcript: &str,
        action_id: &str,
    ) -> Result<X11InsertionOutcome, X11InsertionError> {
        // 1. Пустой или пробельный transcript пропускается без изменений clipboard
        let trimmed = transcript.trim();
        if trimmed.is_empty() {
            return Ok(X11InsertionOutcome::SkippedEmptyTranscript);
        }

        // Подключаемся к X11 для проверки фокуса и structural target identity
        let (conn, screen_num) = x11rb::connect(self.display_name.as_deref())
            .map_err(|e| X11InsertionError::Connection(e.to_string()))?;
        let atoms = X11Atoms::intern_all(&conn)
            .map_err(|e| X11InsertionError::Connection(e.to_string()))?;
        let root = conn.setup().roots[screen_num].root;

        // 2. До clipboard mutation определяем focused X11 target и проверяем структурную identity
        let current_target = match get_active_target_identity_with_resolver(
            &conn,
            root,
            &atoms,
            &self.resolver,
        ) {
            Ok(Some(target)) => target,
            Ok(None) => {
                return Ok(X11InsertionOutcome::UnsupportedTarget {
                    reason: "X11 identity отсутствует: native Wayland или нет активного окна (unsupported target for MVP, no mutation)".into(),
                    category: None,
                });
            }
            Err(TargetClassificationError::IdentityMismatch { expected, actual }) => {
                crate::focus_guard::emit_focus_mismatch_notification();
                return Ok(X11InsertionOutcome::FocusMismatch { expected, actual });
            }
            Err(TargetClassificationError::NoX11Identity) => {
                return Ok(X11InsertionOutcome::UnsupportedTarget {
                    reason: "X11 identity отсутствует: native Wayland или нет активного окна (unsupported target for MVP, no mutation)".into(),
                    category: None,
                });
            }
            Err(TargetClassificationError::UnsupportedTarget(reason)) => {
                return Ok(X11InsertionOutcome::UnsupportedTarget {
                    reason,
                    category: None,
                });
            }
            Err(e) => return Err(e.into()),
        };
        let initial_target = current_target;

        // Валидация executable и fallback (по умолчанию Codex /usr/lib/example-desktop/ExampleDesktop)
        let allowed = self
            .allowed_executable
            .as_deref()
            .unwrap_or(CODEX_EXPECTED_EXECUTABLE);
        let fallback_wm = self
            .fallback_wm_class
            .as_ref()
            .map(|(inst, cls)| (inst.as_str(), cls.as_str()));

        let auth_outcome = match validate_target_with_fallback(
            &initial_target,
            Some(allowed),
            fallback_wm,
            expected_target,
            &self.resolver,
        ) {
            Ok(outcome) => outcome,
            Err(TargetClassificationError::IdentityMismatch { expected, actual }) => {
                crate::focus_guard::emit_focus_mismatch_notification();
                return Ok(X11InsertionOutcome::FocusMismatch { expected, actual });
            }
            Err(e) => {
                return Ok(X11InsertionOutcome::UnsupportedTarget {
                    reason: format!("{e}"),
                    category: initial_target.resolution_error,
                });
            }
        };

        if auth_outcome == TargetAuthorization::ExactExecutable {
            if let Some(expected) = expected_target {
                if !initial_target.matches_identity(expected) {
                    crate::focus_guard::emit_focus_mismatch_notification();
                    return Ok(X11InsertionOutcome::FocusMismatch {
                        expected: expected.summary(),
                        actual: initial_target.summary(),
                    });
                }
            }
        }

        // 3. Pre-mutation clipboard transaction loop:
        // revalidate target -> snapshot -> revalidate target -> offer temporary text
        // При RaceDetected: bounded retry (до MAX_CLIPBOARD_ACQUISITION_RETRIES повторов)
        let mut attempt = 1;
        let snapshot = loop {
            if attempt > 1 {
                // Повторно подтверждаем тот же target/focus перед fresh snapshot
                if let Some(outcome) = revalidate_target_identity(
                    &conn,
                    root,
                    &atoms,
                    &self.resolver,
                    &initial_target,
                    auth_outcome,
                    "target focus lost before resnapshot (no mutation)",
                )? {
                    return Ok(outcome);
                }
            }

            // Snapshot всех transferable CLIPBOARD targets в RAM (fail-closed)
            let current_snapshot = self.manager.snapshot()?;

            // Revalidate target непосредственно перед temporary ownership и paste
            if let Some(outcome) = revalidate_target_identity(
                &conn,
                root,
                &atoms,
                &self.resolver,
                &initial_target,
                auth_outcome,
                "target focus lost during snapshot (no mutation)",
            )? {
                return Ok(outcome);
            }

            // Стать owner временных text targets (с проверкой race по snapshot_owner)
            match self.manager.offer_temporary_text_with_attempt(
                trimmed,
                current_snapshot.source_owner,
                attempt,
            ) {
                Ok(()) => {
                    log_clipboard_acquired_diagnostic(attempt);
                    break current_snapshot;
                }
                Err(X11ClipboardError::RaceDetected) => {
                    log_clipboard_race_diagnostic(attempt);
                    if attempt >= MAX_CLIPBOARD_ACQUISITION_ATTEMPTS {
                        return Err(X11ClipboardError::RaceDetected.into());
                    }
                    attempt += 1;
                    log_clipboard_resnapshot_diagnostic(attempt);
                }
                Err(e) => {
                    return Err(e.into());
                }
            }
        };

        let target_count = snapshot.targets.len();

        // 4. Свежая manager-owned проверка непосредственно перед InjectPaste.
        // При сомнении — fail-closed: Ctrl+V не отправляется.
        let proof = match self.manager.prove_temporary_text_current() {
            Ok(proof) => proof,
            Err(error) => {
                let restoration_error = self.manager.restore_snapshot(snapshot).err();
                return Err(X11InsertionError::OwnershipProofFailed {
                    error,
                    restoration_error,
                });
            }
        };
        log_clipboard_proof_diagnostic(proof);

        // 5. Вызвать существующий InjectionServer.InjectPaste
        if let Err(inject_err) = self.injector.inject_paste(action_id) {
            let restore_res = self.manager.restore_snapshot(snapshot);
            return Err(X11InsertionError::InjectionFailed {
                error: inject_err,
                restoration_error: restore_res.err(),
            });
        }

        // 6. Bounded settle delay
        if self.paste_settle > Duration::ZERO {
            thread::sleep(self.paste_settle);
        }

        // 7. Восстановить исходный snapshot и обслуживать restored formats
        self.manager.restore_snapshot(snapshot)?;

        Ok(X11InsertionOutcome::Success {
            action_id: action_id.to_string(),
            restored_mimes: target_count,
        })
    }
}

fn revalidate_target_identity<C: Connection, R: ProcExeResolver>(
    conn: &C,
    root: u32,
    atoms: &X11Atoms,
    resolver: &R,
    initial_target: &X11TargetIdentity,
    auth_outcome: TargetAuthorization,
    loss_reason: &str,
) -> Result<Option<X11InsertionOutcome>, X11InsertionError> {
    let revalidated_target =
        match get_active_target_identity_with_resolver(conn, root, atoms, resolver) {
            Ok(Some(target)) => target,
            Ok(None) => {
                return Ok(Some(X11InsertionOutcome::UnsupportedTarget {
                    reason: loss_reason.into(),
                    category: None,
                }));
            }
            Err(TargetClassificationError::IdentityMismatch { expected, actual }) => {
                crate::focus_guard::emit_focus_mismatch_notification();
                return Ok(Some(X11InsertionOutcome::FocusMismatch {
                    expected,
                    actual,
                }));
            }
            Err(TargetClassificationError::NoX11Identity) => {
                return Ok(Some(X11InsertionOutcome::UnsupportedTarget {
                    reason: loss_reason.into(),
                    category: None,
                }));
            }
            Err(TargetClassificationError::UnsupportedTarget(reason)) => {
                return Ok(Some(X11InsertionOutcome::UnsupportedTarget {
                    reason,
                    category: None,
                }));
            }
            Err(e) => return Err(e.into()),
        };

    // Revalidation check: target identity не должна измениться
    let revalidation_matches = match auth_outcome {
        TargetAuthorization::ExactExecutable => revalidated_target.matches_identity(initial_target),
        TargetAuthorization::StructuralFallback => {
            revalidated_target.matches_structural(initial_target)
                && revalidated_target.resolution_error == initial_target.resolution_error
                && match initial_target.pid {
                    Some(pid) => {
                        let proc_uid = resolver.get_proc_uid(pid).ok();
                        let daemon_uid = resolver.get_daemon_uid().ok();
                        proc_uid.is_some() && proc_uid == daemon_uid
                    }
                    None => false,
                }
        }
    };

    if !revalidation_matches {
        crate::focus_guard::emit_focus_mismatch_notification();
        return Ok(Some(X11InsertionOutcome::FocusMismatch {
            expected: initial_target.summary(),
            actual: revalidated_target.summary(),
        }));
    }

    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_clipboard_acquisition_retry_constants() {
        assert_eq!(MAX_CLIPBOARD_ACQUISITION_RETRIES, 2);
        assert_eq!(MAX_CLIPBOARD_ACQUISITION_ATTEMPTS, 3);
    }

    #[test]
    fn test_clipboard_diagnostic_formatting() {
        let race_str = format_clipboard_race_diagnostic(1);
        assert!(race_str.contains("clipboard pre-mutation owner race attempt=1"));

        let resnap_str = format_clipboard_resnapshot_diagnostic(2);
        assert!(resnap_str.contains("clipboard resnapshot attempt=2"));

        let acq_str = format_clipboard_acquired_diagnostic(2);
        assert!(acq_str.contains("clipboard transaction acquired attempt=2"));

        let proof_str = format_clipboard_proof_diagnostic(TemporaryClipboardProof {
            owner: 0x1200001,
            generation: 7,
        });
        assert!(proof_str.contains("clipboard ownership proof generation=7 owner=0x1200001"));

        // Проверяем отсутствие payload, audio, mime, transcript
        for s in [&race_str, &resnap_str, &acq_str, &proof_str] {
            assert!(!s.contains("payload"));
            assert!(!s.contains("audio"));
            assert!(!s.contains("mime"));
            assert!(!s.contains("transcript"));
            assert!(!s.contains("token"));
        }
    }
}
