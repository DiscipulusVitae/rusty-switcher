use super::client::{IBusClient, IBusClientError, SocketIBusClient};
use super::target::{
    authorize_wayland_target_with_fallback, WaylandTargetAuthorization, WaylandTargetIdentity,
};
use crate::focus_guard::{emit_focus_mismatch_notification, FocusProvider};
use crate::x11::target::{ProcExeResolver, RealProcExeResolver};
use crate::IBusConfig;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IBusStructuralTimings {
    pub activation_duration: Duration,
    pub focus_in_duration: Duration,
    pub commit_duration: Duration,
    pub restore_duration: Duration,
    pub total_duration: Duration,
}

pub fn format_ibus_timing_diagnostic(timings: &IBusStructuralTimings) -> String {
    format!(
        "rusty-voice-input: ibus structural timings: activation_ms={} focus_in_ms={} commit_ms={} restore_ms={} total_ms={}",
        timings.activation_duration.as_millis(),
        timings.focus_in_duration.as_millis(),
        timings.commit_duration.as_millis(),
        timings.restore_duration.as_millis(),
        timings.total_duration.as_millis(),
    )
}

pub fn log_ibus_structural_timings(timings: &IBusStructuralTimings) {
    eprintln!("{}", format_ibus_timing_diagnostic(timings));
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IBusDeliveryOutcome {
    SkippedEmptyTranscript,
    UnsupportedTarget {
        reason: String,
    },
    FocusMismatch {
        expected: String,
        actual: String,
    },
    StaleFocusRejected {
        reason: String,
    },
    Success {
        committed_chars: usize,
        timings: IBusStructuralTimings,
    },
}

impl IBusDeliveryOutcome {
    pub fn is_success(&self) -> bool {
        matches!(self, Self::Success { .. })
    }

    pub fn unsupported_reason(&self) -> Option<&str> {
        match self {
            Self::UnsupportedTarget { reason } => Some(reason.as_str()),
            _ => None,
        }
    }
}

pub fn derive_operation_id(session_id: u64) -> String {
    format!("op-{session_id}")
}

fn current_epoch_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum IBusDeliveryError {
    #[error("Target classification error: {0}")]
    TargetClassification(String),
    #[error("IBus engine IPC error: {0}")]
    Ipc(String),
    #[error("IBus activation timeout: {0}")]
    ActivationTimeout(String),
    #[error("IBus focus-in timeout: {0}")]
    FocusInTimeout(String),
    #[error("IBus commit failed: {0}")]
    CommitFailed(String),
    #[error("IBus commit timeout: {0}")]
    CommitTimeout(String),
    #[error("IBus restore error: {0}")]
    RestoreFailed(String),
    #[error("IBus restore timeout: {0}")]
    RestoreTimeout(String),
    #[error("Focus lost before commit (fail-closed): {0}")]
    FocusLost(String),
}

pub struct IBusDeliveryBackend<
    C: IBusClient = SocketIBusClient,
    F: FocusProvider = crate::DbusFocusProvider,
    R: ProcExeResolver = RealProcExeResolver,
> {
    client: C,
    focus_provider: F,
    config: IBusConfig,
    resolver: R,
}

impl<C: IBusClient, F: FocusProvider> IBusDeliveryBackend<C, F, RealProcExeResolver> {
    pub fn new(client: C, focus_provider: F, config: IBusConfig) -> Self {
        Self {
            client,
            focus_provider,
            config,
            resolver: RealProcExeResolver,
        }
    }
}

impl<C: IBusClient, F: FocusProvider, R: ProcExeResolver> IBusDeliveryBackend<C, F, R> {
    pub fn new_with_resolver(
        client: C,
        focus_provider: F,
        config: IBusConfig,
        resolver: R,
    ) -> Self {
        Self {
            client,
            focus_provider,
            config,
            resolver,
        }
    }

    pub fn client(&self) -> &C {
        &self.client
    }

    pub fn focus_provider(&self) -> &F {
        &self.focus_provider
    }

    pub fn config(&self) -> &IBusConfig {
        &self.config
    }

    pub fn resolver(&self) -> &R {
        &self.resolver
    }

    /// Выполняет доставку семантического текста через IBus engine с соблюдением Safety contract:
    /// 1. Пустой/пробельный транскрипт пропускается без обращений к IBus.
    /// 2. Авторизация target: Chrome/Chromium strictly fail-closed, Electron/VS Code только в proven family.
    /// 3. Фиксация предыдущего global engine для гарантированного отката (rollback).
    /// 4. Переключение global engine на Rusty engine.
    /// 5. Ожидание focus_in / enable на активном целевом окне с bounded timeout.
    /// 6. Pre-commit structural focus/epoch guard: при stale, focus loss или смене target — fail-closed rollback.
    /// 7. Вызов bounded commit helper `COMMIT_WITH_EXPECTED_STATE`.
    /// 8. Восстановление исходного global engine во всех исходах (success/failure/timeout rollback).
    /// 9. Логирование только structural/timing diagnostics (без payload, transcript, audio, clipboard).
    fn restore_with_trace(
        &self,
        op_id: &str,
        previous_engine: &str,
    ) -> (Result<(), IBusClientError>, Duration) {
        eprintln!(
            "rusty-voice-input: ibus_restore_begin op_id={op_id} restore_engine={previous_engine} ts={}",
            current_epoch_ms()
        );
        let t_restore_start = Instant::now();
        let restore_res = self.client.restore_engine(previous_engine);
        let restore_duration = t_restore_start.elapsed();

        match &restore_res {
            Ok(()) => {
                eprintln!(
                    "rusty-voice-input: ibus_restore_end op_id={op_id} status=success restore_engine={previous_engine} duration_ms={} ts={}",
                    restore_duration.as_millis(),
                    current_epoch_ms()
                );
            }
            Err(IBusClientError::Timeout(t)) => {
                eprintln!(
                    "rusty-voice-input: ibus_restore_end op_id={op_id} status=timeout restore_engine={previous_engine} error={t} duration_ms={} ts={}",
                    restore_duration.as_millis(),
                    current_epoch_ms()
                );
            }
            Err(e) => {
                eprintln!(
                    "rusty-voice-input: ibus_restore_end op_id={op_id} status=failure restore_engine={previous_engine} error={e} duration_ms={} ts={}",
                    restore_duration.as_millis(),
                    current_epoch_ms()
                );
            }
        }
        (restore_res, restore_duration)
    }

    /// Выполняет доставку семантического текста через IBus engine с соблюдением Safety contract:
    /// 1. Пустой/пробельный транскрипт пропускается без обращений к IBus.
    /// 2. Авторизация target: Chrome/Chromium strictly fail-closed, Electron/VS Code только в proven family.
    /// 3. Фиксация предыдущего global engine для гарантированного отката (rollback).
    /// 4. Переключение global engine на Rusty engine.
    /// 5. Ожидание focus_in / enable на активном целевом окне с bounded timeout.
    /// 6. Pre-commit structural focus/epoch guard: при stale, focus loss или смене target — fail-closed rollback.
    /// 7. Вызов bounded commit helper `COMMIT_WITH_EXPECTED_STATE` / `COMMIT_CORRELATED`.
    /// 8. Восстановление исходного global engine во всех исходах (success/failure/timeout rollback).
    /// 9. Логирование только structural/timing diagnostics (без payload, transcript, audio, clipboard).
    pub fn deliver(
        &self,
        expected_target: Option<&WaylandTargetIdentity>,
        transcript: &str,
    ) -> Result<IBusDeliveryOutcome, IBusDeliveryError> {
        self.deliver_with_operation(expected_target, transcript, None)
    }

    pub fn deliver_with_operation(
        &self,
        expected_target: Option<&WaylandTargetIdentity>,
        transcript: &str,
        operation_id: Option<&str>,
    ) -> Result<IBusDeliveryOutcome, IBusDeliveryError> {
        let default_op_id = derive_operation_id(1);
        let op_id = operation_id.unwrap_or(&default_op_id);

        // 1. Пустой / пробельный транскрипт пропускается без вызова IBus
        let trimmed = transcript.trim();
        if trimmed.is_empty() {
            return Ok(IBusDeliveryOutcome::SkippedEmptyTranscript);
        }

        // 2. Авторизация целевого окна native Wayland
        let target = match expected_target {
            Some(t) => t,
            None => {
                return Ok(IBusDeliveryOutcome::UnsupportedTarget {
                    reason:
                        "missing expected target identity for native Wayland delivery (fail-closed)"
                            .into(),
                });
            }
        };

        let policy = self.config.prompt_desk_pwa_policy();
        match authorize_wayland_target_with_fallback(
            target,
            &policy,
            expected_target,
            Some(&self.resolver),
        ) {
            WaylandTargetAuthorization::Authorized { .. } => {}
            WaylandTargetAuthorization::RejectedChrome { reason }
            | WaylandTargetAuthorization::RejectedUnauthorizedFamily { reason }
            | WaylandTargetAuthorization::RejectedMissingIdentity { reason } => {
                return Ok(IBusDeliveryOutcome::UnsupportedTarget { reason });
            }
        }

        // 3. Focus guard check до активации engine
        let current_focus = self
            .focus_provider
            .get_focus_identity()
            .map_err(|e| IBusDeliveryError::FocusLost(e.to_string()))?;

        let parsed_current = WaylandTargetIdentity::parse(&current_focus, &self.resolver);
        let initial_match = parsed_current
            .as_ref()
            .map(|p| p.matches_target(target))
            .unwrap_or(false);

        if !initial_match {
            emit_focus_mismatch_notification();
            return Ok(IBusDeliveryOutcome::FocusMismatch {
                expected: target.summary(),
                actual: current_focus,
            });
        }

        if policy.matches_target(target)
            || target.is_google_chrome_family()
            || target.is_codex_desktop()
            || target.is_telegram_desktop()
        {
            let cur_p = parsed_current.as_ref().unwrap();
            if policy.matches_target(target) && !policy.matches_target(cur_p) {
                emit_focus_mismatch_notification();
                return Ok(IBusDeliveryOutcome::FocusMismatch {
                    expected: target.summary(),
                    actual: current_focus,
                });
            }
            if target.is_google_chrome_family() && !cur_p.is_google_chrome_family() {
                emit_focus_mismatch_notification();
                return Ok(IBusDeliveryOutcome::FocusMismatch {
                    expected: target.summary(),
                    actual: current_focus,
                });
            }
            if target.is_codex_desktop() && !cur_p.is_codex_desktop() {
                emit_focus_mismatch_notification();
                return Ok(IBusDeliveryOutcome::FocusMismatch {
                    expected: target.summary(),
                    actual: current_focus,
                });
            }
            if target.is_telegram_desktop() && !cur_p.is_telegram_desktop() {
                emit_focus_mismatch_notification();
                return Ok(IBusDeliveryOutcome::FocusMismatch {
                    expected: target.summary(),
                    actual: current_focus,
                });
            }
            let cur_auth = authorize_wayland_target_with_fallback(
                cur_p,
                &policy,
                expected_target,
                Some(&self.resolver),
            );
            if !cur_auth.is_authorized() {
                emit_focus_mismatch_notification();
                return Ok(IBusDeliveryOutcome::FocusMismatch {
                    expected: target.summary(),
                    actual: format!(
                        "{} ({})",
                        current_focus,
                        cur_auth
                            .rejection_reason()
                            .unwrap_or("pre-activation authorization failed")
                    ),
                });
            }
        }

        eprintln!(
            "rusty-voice-input: ibus_delivery_request_begin op_id={op_id} target={} length={} ts={}",
            target.summary(),
            trimmed.chars().count(),
            current_epoch_ms()
        );

        // 4. Запоминаем текущий global engine для обязательного отката (rollback)
        let previous_engine = self
            .client
            .get_current_engine()
            .unwrap_or_else(|_| self.config.restore_engine.clone());

        let t_total_start = Instant::now();

        // 5. Engine activation / global switch
        eprintln!(
            "rusty-voice-input: ibus_activation_begin op_id={op_id} current_engine={previous_engine} target_engine={} ts={}",
            self.config.engine_name,
            current_epoch_ms()
        );
        let t_act_start = Instant::now();
        let act_res = self.client.activate();
        let act_duration = t_act_start.elapsed();
        match &act_res {
            Ok(()) => {
                eprintln!(
                    "rusty-voice-input: ibus_activation_end op_id={op_id} status=success duration_ms={} target_engine={} ts={}",
                    act_duration.as_millis(),
                    self.config.engine_name,
                    current_epoch_ms()
                );
            }
            Err(e) => {
                eprintln!(
                    "rusty-voice-input: ibus_activation_end op_id={op_id} status=failure duration_ms={} error={e} ts={}",
                    act_duration.as_millis(),
                    current_epoch_ms()
                );
                let _ = self.restore_with_trace(op_id, &previous_engine);
                return Err(IBusDeliveryError::ActivationTimeout(e.to_string()));
            }
        }

        // 6. Ожидание focus-in / enable с bounded timeout
        eprintln!(
            "rusty-voice-input: ibus_focus_in_begin op_id={op_id} timeout_ms={} ts={}",
            self.config.focus_timeout_ms,
            current_epoch_ms()
        );
        let t_focus_start = Instant::now();
        let focus_timeout = Duration::from_millis(self.config.focus_timeout_ms);
        let poll_interval = Duration::from_millis(50);
        let mut acquired_path = None;
        let mut acquired_epoch = 0;

        while t_focus_start.elapsed() < focus_timeout {
            match self.client.status() {
                Ok(st) if st.enabled && st.has_focus && st.object_path.is_some() => {
                    acquired_path = st.object_path;
                    acquired_epoch = st.epoch;
                    break;
                }
                _ => std::thread::sleep(poll_interval),
            }
        }

        let focus_in_duration = t_focus_start.elapsed();
        let Some(expected_object_path) = acquired_path else {
            eprintln!(
                "rusty-voice-input: ibus_focus_in_end op_id={op_id} status=timeout duration_ms={} ts={}",
                focus_in_duration.as_millis(),
                current_epoch_ms()
            );
            // Focus-in timeout: rollback restore previous engine!
            let _ = self.restore_with_trace(op_id, &previous_engine);
            return Ok(IBusDeliveryOutcome::StaleFocusRejected {
                reason: "timed out waiting for IBus engine focus-in on target window (fail-closed, restored engine)"
                    .into(),
            });
        };
        eprintln!(
            "rusty-voice-input: ibus_focus_in_end op_id={op_id} status=success object_path={expected_object_path} epoch={acquired_epoch} duration_ms={} ts={}",
            focus_in_duration.as_millis(),
            current_epoch_ms()
        );

        // 7. Structural focus, client type, PWA app identity, PID/window identity & focus epoch guard непосредственно перед commit
        let pre_commit_focus = match self.focus_provider.get_focus_identity() {
            Ok(id) => id,
            Err(e) => {
                let _ = self.restore_with_trace(op_id, &previous_engine);
                return Err(IBusDeliveryError::FocusLost(e.to_string()));
            }
        };

        let parsed_pre_commit = WaylandTargetIdentity::parse(&pre_commit_focus, &self.resolver);
        let pre_commit_match = parsed_pre_commit
            .as_ref()
            .map(|p| p.matches_target(target))
            .unwrap_or(false);

        if !pre_commit_match {
            emit_focus_mismatch_notification();
            let _ = self.restore_with_trace(op_id, &previous_engine);
            return Ok(IBusDeliveryOutcome::FocusMismatch {
                expected: target.summary(),
                actual: pre_commit_focus,
            });
        }

        if policy.matches_target(target)
            || target.is_google_chrome_family()
            || target.is_codex_desktop()
            || target.is_telegram_desktop()
        {
            let p = parsed_pre_commit.as_ref().unwrap();
            if policy.matches_target(target) && !policy.matches_target(p) {
                emit_focus_mismatch_notification();
                let _ = self.restore_with_trace(op_id, &previous_engine);
                return Ok(IBusDeliveryOutcome::FocusMismatch {
                    expected: target.summary(),
                    actual: pre_commit_focus,
                });
            }
            if target.is_google_chrome_family() && !p.is_google_chrome_family() {
                emit_focus_mismatch_notification();
                let _ = self.restore_with_trace(op_id, &previous_engine);
                return Ok(IBusDeliveryOutcome::FocusMismatch {
                    expected: target.summary(),
                    actual: pre_commit_focus,
                });
            }
            if target.is_codex_desktop() && !p.is_codex_desktop() {
                emit_focus_mismatch_notification();
                let _ = self.restore_with_trace(op_id, &previous_engine);
                return Ok(IBusDeliveryOutcome::FocusMismatch {
                    expected: target.summary(),
                    actual: pre_commit_focus,
                });
            }
            if target.is_telegram_desktop() && !p.is_telegram_desktop() {
                emit_focus_mismatch_notification();
                let _ = self.restore_with_trace(op_id, &previous_engine);
                return Ok(IBusDeliveryOutcome::FocusMismatch {
                    expected: target.summary(),
                    actual: pre_commit_focus,
                });
            }
            let pre_commit_auth = authorize_wayland_target_with_fallback(
                p,
                &policy,
                expected_target,
                Some(&self.resolver),
            );
            if !pre_commit_auth.is_authorized() {
                emit_focus_mismatch_notification();
                let _ = self.restore_with_trace(op_id, &previous_engine);
                return Ok(IBusDeliveryOutcome::FocusMismatch {
                    expected: target.summary(),
                    actual: format!(
                        "{} ({})",
                        pre_commit_focus,
                        pre_commit_auth
                            .rejection_reason()
                            .unwrap_or("pre-commit authorization failed")
                    ),
                });
            }
        }

        let pre_commit_status = match self.client.status() {
            Ok(st) => st,
            Err(e) => {
                let _ = self.restore_with_trace(op_id, &previous_engine);
                return Err(IBusDeliveryError::Ipc(e.to_string()));
            }
        };

        if !pre_commit_status.enabled
            || !pre_commit_status.has_focus
            || pre_commit_status.object_path.as_deref() != Some(&expected_object_path)
            || pre_commit_status.epoch != acquired_epoch
        {
            let _ = self.restore_with_trace(op_id, &previous_engine);
            return Ok(IBusDeliveryOutcome::StaleFocusRejected {
                reason: "target focus lost or focus epoch changed before commit (fail-closed, restored engine)"
                    .into(),
            });
        }

        // 8. Commit command: вызывает ibus_engine_commit_text() через helper
        eprintln!(
            "rusty-voice-input: ibus_ipc_command_begin op_id={op_id} cmd=commit object_path={expected_object_path} length={} ts={}",
            trimmed.chars().count(),
            current_epoch_ms()
        );
        let t_commit_start = Instant::now();
        let commit_res = self
            .client
            .commit_correlated(&expected_object_path, op_id, trimmed);
        let commit_duration = t_commit_start.elapsed();

        match &commit_res {
            Ok(res) if res.ok => {
                eprintln!(
                    "rusty-voice-input: ibus_ipc_command_end op_id={op_id} cmd=commit status=success helper_pid={:?} ordinal={:?} committed_chars={} duration_ms={} ts={}",
                    res.helper_pid,
                    res.invocation_ordinal,
                    res.committed_chars,
                    commit_duration.as_millis(),
                    current_epoch_ms()
                );
            }
            Ok(res) => {
                let err = res.error.as_deref().unwrap_or("commit failed");
                eprintln!(
                    "rusty-voice-input: ibus_ipc_command_end op_id={op_id} cmd=commit status=failure error={err} duration_ms={} ts={}",
                    commit_duration.as_millis(),
                    current_epoch_ms()
                );
            }
            Err(IBusClientError::Timeout(t)) => {
                eprintln!(
                    "rusty-voice-input: ibus_ipc_command_end op_id={op_id} cmd=commit status=timeout error={t} duration_ms={} ts={}",
                    commit_duration.as_millis(),
                    current_epoch_ms()
                );
            }
            Err(e) => {
                eprintln!(
                    "rusty-voice-input: ibus_ipc_command_end op_id={op_id} cmd=commit status=failure error={e} duration_ms={} ts={}",
                    commit_duration.as_millis(),
                    current_epoch_ms()
                );
            }
        }

        // 9. Bounded settle delay
        if self.config.settle_ms > 0 {
            std::thread::sleep(Duration::from_millis(self.config.settle_ms));
        }

        // 10. Re-check focus guard перед restore и обязательное восстановление предыдущего global engine
        let (restore_res, restore_duration) = self.restore_with_trace(op_id, &previous_engine);

        // 11. Обработка результата restore: явно различаем restore timeout около 2000 ms
        if let Err(e) = restore_res {
            match e {
                IBusClientError::Timeout(t) => {
                    return Err(IBusDeliveryError::RestoreTimeout(t));
                }
                _ => {
                    return Err(IBusDeliveryError::RestoreFailed(e.to_string()));
                }
            }
        }

        // 12. Обработка результата commit
        let commit_outcome = match commit_res {
            Ok(res) if res.ok => res,
            Ok(res) => {
                let err_msg = res.error.unwrap_or_else(|| "commit failed".into());
                if err_msg.contains("STALE") || err_msg.contains("FOCUS") {
                    return Ok(IBusDeliveryOutcome::StaleFocusRejected { reason: err_msg });
                }
                return Err(IBusDeliveryError::CommitFailed(err_msg));
            }
            Err(IBusClientError::Timeout(t)) => {
                return Err(IBusDeliveryError::CommitTimeout(format!(
                    "commit timeout: {t}"
                )));
            }
            Err(e) => return Err(IBusDeliveryError::CommitFailed(e.to_string())),
        };

        let total_duration = t_total_start.elapsed();
        let timings = IBusStructuralTimings {
            activation_duration: act_duration,
            focus_in_duration,
            commit_duration,
            restore_duration,
            total_duration,
        };

        log_ibus_structural_timings(&timings);

        eprintln!(
            "rusty-voice-input: ibus_delivery_request_end op_id={op_id} outcome=success committed_chars={} total_ms={} ts={}",
            commit_outcome.committed_chars,
            total_duration.as_millis(),
            current_epoch_ms()
        );

        Ok(IBusDeliveryOutcome::Success {
            committed_chars: commit_outcome.committed_chars,
            timings,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::focus_guard::MockFocusProvider;
    use crate::ibus::client::{MockIBusClient, MockIBusClientBehavior};
    use crate::x11::target::{ExecutableResolutionErrorKind, MockProcExeResolver};
    use std::path::PathBuf;
    use std::sync::atomic::Ordering;

    fn sample_wayland_target(name: &str) -> WaylandTargetIdentity {
        WaylandTargetIdentity::new(
            Some(42),
            Some(1234),
            Some((name.into(), name.into())),
            Some(format!("/usr/bin/{name}")),
            None,
        )
    }

    #[test]
    fn deliver_empty_transcript_is_skipped() {
        let client = MockIBusClient::default();
        let focus = MockFocusProvider::single("client_type=WAYLAND wm_class=ptyxis pid=1234 id=42");
        let backend = IBusDeliveryBackend::new(client.clone(), focus, IBusConfig::default());

        let target = sample_wayland_target("ptyxis");
        let res = backend.deliver(Some(&target), "   ").unwrap();
        assert_eq!(res, IBusDeliveryOutcome::SkippedEmptyTranscript);
        assert_eq!(client.activations.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn deliver_unsupported_chromium_target_fails_closed_without_activation() {
        let client = MockIBusClient::default();
        let focus =
            MockFocusProvider::single("client_type=WAYLAND wm_class=chromium pid=1234 id=42");
        let backend = IBusDeliveryBackend::new(client.clone(), focus, IBusConfig::default());

        let target = WaylandTargetIdentity::new(
            Some(42),
            Some(1234),
            Some(("chromium".into(), "Chromium".into())),
            Some("/usr/bin/chromium".into()),
            None,
        );

        let res = backend.deliver(Some(&target), "Hello").unwrap();
        assert!(matches!(res, IBusDeliveryOutcome::UnsupportedTarget { .. }));
        assert_eq!(client.activations.load(Ordering::SeqCst), 0);
        assert_eq!(client.commits.lock().unwrap().len(), 0);
    }

    #[test]
    fn deliver_initial_focus_mismatch_fails_closed() {
        let client = MockIBusClient::default();
        let focus =
            MockFocusProvider::single("client_type=WAYLAND wm_class=other-window pid=999 id=99");
        let backend = IBusDeliveryBackend::new(client.clone(), focus, IBusConfig::default());

        let target = sample_wayland_target("ptyxis");
        let res = backend.deliver(Some(&target), "Hello").unwrap();
        assert!(matches!(res, IBusDeliveryOutcome::FocusMismatch { .. }));
        assert_eq!(client.activations.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn deliver_successful_commit_and_engine_restoration() {
        let client = MockIBusClient::default();
        let focus = MockFocusProvider::single("client_type=WAYLAND wm_class=ptyxis pid=1234 id=42");
        let backend = IBusDeliveryBackend::new(client.clone(), focus, IBusConfig::default());

        let target = sample_wayland_target("ptyxis");
        let res = backend.deliver(Some(&target), "Hello world").unwrap();

        assert!(matches!(
            res,
            IBusDeliveryOutcome::Success {
                committed_chars: 11,
                ..
            }
        ));
        assert_eq!(client.activations.load(Ordering::SeqCst), 1);
        assert_eq!(client.commits.lock().unwrap().len(), 1);
        assert_eq!(
            client.restorations.lock().unwrap().as_slice(),
            &["xkb:us::eng"]
        );
        assert_eq!(client.get_current_engine().unwrap(), "xkb:us::eng");
    }

    #[test]
    fn deliver_stale_focus_during_commit_restores_engine_and_rejects() {
        let client = MockIBusClient::new(MockIBusClientBehavior::StaleFocus(
            "STALE_FOCUS_REJECTED".into(),
        ));
        let focus = MockFocusProvider::single("client_type=WAYLAND wm_class=ptyxis pid=1234 id=42");
        let backend = IBusDeliveryBackend::new(client.clone(), focus, IBusConfig::default());

        let target = sample_wayland_target("ptyxis");
        let res = backend.deliver(Some(&target), "Hello world").unwrap();

        assert!(matches!(
            res,
            IBusDeliveryOutcome::StaleFocusRejected { .. }
        ));
        // Engine must be restored back!
        assert_eq!(
            client.restorations.lock().unwrap().as_slice(),
            &["xkb:us::eng"]
        );
    }

    #[test]
    fn deliver_activation_timeout_rollback_restores_engine() {
        let client = MockIBusClient::new(MockIBusClientBehavior::ActivationTimeout);
        let focus = MockFocusProvider::single("client_type=WAYLAND wm_class=ptyxis pid=1234 id=42");
        let backend = IBusDeliveryBackend::new(client.clone(), focus, IBusConfig::default());

        let target = sample_wayland_target("ptyxis");
        let err = backend.deliver(Some(&target), "Hello").unwrap_err();
        assert!(matches!(err, IBusDeliveryError::ActivationTimeout(_)));
        assert_eq!(
            client.restorations.lock().unwrap().as_slice(),
            &["xkb:us::eng"]
        );
    }

    #[test]
    fn deliver_commit_timeout_restores_engine() {
        let client = MockIBusClient::new(MockIBusClientBehavior::CommitTimeout);
        let focus = MockFocusProvider::single("client_type=WAYLAND wm_class=ptyxis pid=1234 id=42");
        let backend = IBusDeliveryBackend::new(client.clone(), focus, IBusConfig::default());

        let target = sample_wayland_target("ptyxis");
        let err = backend.deliver(Some(&target), "Hello").unwrap_err();
        assert!(matches!(err, IBusDeliveryError::CommitTimeout(_)));
        assert_eq!(
            client.restorations.lock().unwrap().as_slice(),
            &["xkb:us::eng"]
        );
    }

    #[test]
    fn deliver_not_focused_engine_fails_closed_and_restores() {
        let client = MockIBusClient::new(MockIBusClientBehavior::NotFocused);
        let cfg = IBusConfig {
            focus_timeout_ms: 100,
            ..Default::default()
        };
        let focus = MockFocusProvider::single("client_type=WAYLAND wm_class=ptyxis pid=1234 id=42");
        let backend = IBusDeliveryBackend::new(client.clone(), focus, cfg);

        let target = sample_wayland_target("ptyxis");
        let res = backend.deliver(Some(&target), "Hello").unwrap();
        assert!(matches!(
            res,
            IBusDeliveryOutcome::StaleFocusRejected { .. }
        ));
        assert_eq!(
            client.restorations.lock().unwrap().as_slice(),
            &["xkb:us::eng"]
        );
    }

    #[test]
    fn deliver_disabled_engine_fails_closed_and_restores() {
        let client = MockIBusClient::new(MockIBusClientBehavior::Disabled);
        let cfg = IBusConfig {
            focus_timeout_ms: 100,
            ..Default::default()
        };
        let focus = MockFocusProvider::single("client_type=WAYLAND wm_class=ptyxis pid=1234 id=42");
        let backend = IBusDeliveryBackend::new(client.clone(), focus, cfg);

        let target = sample_wayland_target("ptyxis");
        let res = backend.deliver(Some(&target), "Hello").unwrap();
        assert!(matches!(
            res,
            IBusDeliveryOutcome::StaleFocusRejected { .. }
        ));
        assert_eq!(
            client.restorations.lock().unwrap().as_slice(),
            &["xkb:us::eng"]
        );
    }

    #[test]
    fn deliver_focus_change_during_execution_fails_closed() {
        let client = MockIBusClient::default();
        // alternating focus: first call returns ptyxis, second call returns other
        let focus = MockFocusProvider::alternating(
            "client_type=WAYLAND wm_class=ptyxis pid=1234 id=42",
            "client_type=WAYLAND wm_class=other pid=9999 id=99",
        );
        let backend = IBusDeliveryBackend::new(client.clone(), focus, IBusConfig::default());

        let target = sample_wayland_target("ptyxis");
        let res = backend.deliver(Some(&target), "Hello").unwrap();
        assert!(matches!(res, IBusDeliveryOutcome::FocusMismatch { .. }));
        assert_eq!(
            client.restorations.lock().unwrap().as_slice(),
            &["xkb:us::eng"]
        );
        assert_eq!(client.commits.lock().unwrap().len(), 0);
    }

    #[test]
    fn timing_diagnostics_privacy_contract() {
        let timings = IBusStructuralTimings {
            activation_duration: Duration::from_millis(15),
            focus_in_duration: Duration::from_millis(40),
            commit_duration: Duration::from_millis(5),
            restore_duration: Duration::from_millis(10),
            total_duration: Duration::from_millis(70),
        };
        let diag = format_ibus_timing_diagnostic(&timings);
        assert!(diag.contains("activation_ms=15"));
        assert!(diag.contains("focus_in_ms=40"));
        assert!(diag.contains("commit_ms=5"));
        assert!(diag.contains("restore_ms=10"));
        assert!(diag.contains("total_ms=70"));

        // Must not contain any sensitive payload markers
        assert!(!diag.contains("payload"));
        assert!(!diag.contains("audio"));
        assert!(!diag.contains("transcript"));
        assert!(!diag.contains("clipboard"));
        assert!(!diag.contains("token"));
    }

    #[test]
    fn deliver_prompt_desk_pwa_permission_denied_fallback_success() {
        let client = MockIBusClient::default();
        let focus = MockFocusProvider::single(
            "client_type=WAYLAND wm_class=chrome-kobogfojfilpngocondjkpolfohghokk-Default pid=792010 id=1001",
        );
        let target = WaylandTargetIdentity::new(
            Some(1001),
            Some(792010),
            Some((
                "chrome-kobogfojfilpngocondjkpolfohghokk-Default".into(),
                "Google-chrome".into(),
            )),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );

        let resolver = MockProcExeResolver::with_uids(
            vec![
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "Permission denied",
                )),
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "Permission denied",
                )),
            ],
            Ok(1000),
            Ok(1000),
        );

        let backend = IBusDeliveryBackend::new_with_resolver(
            client.clone(),
            focus,
            IBusConfig::default(),
            resolver,
        );

        let res = backend
            .deliver(Some(&target), "Prompt Desk input test")
            .unwrap();
        assert!(matches!(
            res,
            IBusDeliveryOutcome::Success {
                committed_chars: 22,
                ..
            }
        ));
        assert_eq!(client.activations.load(Ordering::SeqCst), 1);
        assert_eq!(client.commits.lock().unwrap().len(), 1);
        assert_eq!(
            client.commits.lock().unwrap()[0].1,
            "Prompt Desk input test"
        );
        assert_eq!(
            client.restorations.lock().unwrap().as_slice(),
            &["xkb:us::eng"]
        );
    }

    #[test]
    fn deliver_prompt_desk_pwa_permission_denied_different_uid_fails_closed() {
        let client = MockIBusClient::default();
        let focus = MockFocusProvider::single(
            "client_type=WAYLAND wm_class=chrome-kobogfojfilpngocondjkpolfohghokk-Default pid=792010 id=1001",
        );
        let target = WaylandTargetIdentity::new(
            Some(1001),
            Some(792010),
            Some((
                "chrome-kobogfojfilpngocondjkpolfohghokk-Default".into(),
                "Google-chrome".into(),
            )),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );

        // Process UID 1001 != daemon UID 1000
        let resolver = MockProcExeResolver::with_uids(
            vec![Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "Permission denied",
            ))],
            Ok(1001),
            Ok(1000),
        );

        let backend = IBusDeliveryBackend::new_with_resolver(
            client.clone(),
            focus,
            IBusConfig::default(),
            resolver,
        );

        let res = backend.deliver(Some(&target), "Text").unwrap();
        assert!(matches!(res, IBusDeliveryOutcome::UnsupportedTarget { .. }));
        assert_eq!(client.activations.load(Ordering::SeqCst), 0);
        assert_eq!(client.commits.lock().unwrap().len(), 0);
    }

    #[test]
    fn deliver_prompt_desk_pwa_permission_denied_missing_stop_target_fails_closed() {
        let client = MockIBusClient::default();
        let focus = MockFocusProvider::single(
            "client_type=WAYLAND wm_class=chrome-kobogfojfilpngocondjkpolfohghokk-Default pid=792010 id=1001",
        );
        let resolver = MockProcExeResolver::with_uids(vec![], Ok(1000), Ok(1000));
        let backend = IBusDeliveryBackend::new_with_resolver(
            client.clone(),
            focus,
            IBusConfig::default(),
            resolver,
        );

        let res = backend.deliver(None, "Text").unwrap();
        assert!(matches!(res, IBusDeliveryOutcome::UnsupportedTarget { .. }));
        assert_eq!(client.activations.load(Ordering::SeqCst), 0);
        assert_eq!(client.commits.lock().unwrap().len(), 0);
    }

    #[test]
    fn deliver_generic_chrome_permission_denied_uid_mismatch_fails_closed() {
        let client = MockIBusClient::default();
        let focus = MockFocusProvider::single(
            "client_type=WAYLAND wm_class=google-chrome pid=792010 id=1001",
        );
        let chrome_target = WaylandTargetIdentity::new(
            Some(1001),
            Some(792010),
            Some(("google-chrome".into(), "Google-chrome".into())),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );
        let resolver = MockProcExeResolver::with_uids(vec![], Ok(1000), Ok(1001));
        let backend = IBusDeliveryBackend::new_with_resolver(
            client.clone(),
            focus,
            IBusConfig::default(),
            resolver,
        );

        let res = backend.deliver(Some(&chrome_target), "Text").unwrap();
        assert!(matches!(res, IBusDeliveryOutcome::UnsupportedTarget { .. }));
        assert_eq!(client.activations.load(Ordering::SeqCst), 0);
        assert_eq!(client.commits.lock().unwrap().len(), 0);
    }

    #[test]
    fn deliver_generic_chrome_permission_denied_same_uid_delivers_successfully() {
        let client = MockIBusClient::default();
        let focus = MockFocusProvider::single(
            "client_type=WAYLAND wm_class=google-chrome pid=792010 id=1001",
        );
        let chrome_target = WaylandTargetIdentity::new(
            Some(1001),
            Some(792010),
            Some(("google-chrome".into(), "Google-chrome".into())),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );
        let resolver = MockProcExeResolver::with_uids(
            vec![
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "Permission denied",
                )),
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "Permission denied",
                )),
            ],
            Ok(1000),
            Ok(1000),
        );
        let backend = IBusDeliveryBackend::new_with_resolver(
            client.clone(),
            focus,
            IBusConfig::default(),
            resolver,
        );

        let res = backend.deliver(Some(&chrome_target), "Text").unwrap();
        assert!(matches!(
            res,
            IBusDeliveryOutcome::Success {
                committed_chars: 4,
                ..
            }
        ));
        assert_eq!(client.activations.load(Ordering::SeqCst), 1);
        assert_eq!(client.commits.lock().unwrap().len(), 1);
        assert_eq!(client.commits.lock().unwrap()[0].1, "Text");
    }

    #[test]
    fn deliver_chatgpt_pwa_permission_denied_same_uid_delivers_successfully() {
        let client = MockIBusClient::default();
        let focus = MockFocusProvider::single(
            "client_type=WAYLAND wm_class=chrome-cadlkienfkclaiaibeoongdcgmdikeeg-Default,Google-chrome pid=792010 id=1001",
        );
        let chatgpt_target = WaylandTargetIdentity::new(
            Some(1001),
            Some(792010),
            Some((
                "chrome-cadlkienfkclaiaibeoongdcgmdikeeg-Default".into(),
                "Google-chrome".into(),
            )),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );
        let resolver = MockProcExeResolver::with_uids(
            vec![
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "Permission denied",
                )),
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "Permission denied",
                )),
            ],
            Ok(1000),
            Ok(1000),
        );
        let backend = IBusDeliveryBackend::new_with_resolver(
            client.clone(),
            focus,
            IBusConfig::default(),
            resolver,
        );

        let res = backend
            .deliver(Some(&chatgpt_target), "ChatGPT input")
            .unwrap();
        assert!(matches!(
            res,
            IBusDeliveryOutcome::Success {
                committed_chars: 13,
                ..
            }
        ));
        assert_eq!(client.activations.load(Ordering::SeqCst), 1);
        assert_eq!(client.commits.lock().unwrap().len(), 1);
        assert_eq!(client.commits.lock().unwrap()[0].1, "ChatGPT input");
    }

    #[test]
    fn deliver_prompt_desk_pwa_permission_denied_not_found_fails_closed() {
        let client = MockIBusClient::default();
        let focus = MockFocusProvider::single(
            "client_type=WAYLAND wm_class=chrome-kobogfojfilpngocondjkpolfohghokk-Default pid=792010 id=1001",
        );
        let target = WaylandTargetIdentity::new(
            Some(1001),
            Some(792010),
            Some((
                "chrome-kobogfojfilpngocondjkpolfohghokk-Default".into(),
                "Google-chrome".into(),
            )),
            None,
            Some(ExecutableResolutionErrorKind::ProcessDisappeared),
        );
        let resolver = MockProcExeResolver::with_uids(vec![], Ok(1000), Ok(1000));
        let backend = IBusDeliveryBackend::new_with_resolver(
            client.clone(),
            focus,
            IBusConfig::default(),
            resolver,
        );

        let res = backend.deliver(Some(&target), "Text").unwrap();
        assert!(matches!(res, IBusDeliveryOutcome::UnsupportedTarget { .. }));
        assert_eq!(client.activations.load(Ordering::SeqCst), 0);
        assert_eq!(client.commits.lock().unwrap().len(), 0);
    }

    #[test]
    fn deliver_prompt_desk_pwa_permission_denied_pre_commit_identity_change_fails_closed() {
        let client = MockIBusClient::default();
        let focus = MockFocusProvider::alternating(
            "client_type=WAYLAND wm_class=chrome-kobogfojfilpngocondjkpolfohghokk-Default pid=792010 id=1001",
            "client_type=WAYLAND wm_class=chrome-kobogfojfilpngocondjkpolfohghokk-Default pid=792010 id=9999",
        );
        let target = WaylandTargetIdentity::new(
            Some(1001),
            Some(792010),
            Some((
                "chrome-kobogfojfilpngocondjkpolfohghokk-Default".into(),
                "Google-chrome".into(),
            )),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );
        let resolver = MockProcExeResolver::with_uids(
            vec![
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "Permission denied",
                )),
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "Permission denied",
                )),
            ],
            Ok(1000),
            Ok(1000),
        );
        let backend = IBusDeliveryBackend::new_with_resolver(
            client.clone(),
            focus,
            IBusConfig::default(),
            resolver,
        );

        let res = backend.deliver(Some(&target), "Text").unwrap();
        assert!(matches!(res, IBusDeliveryOutcome::FocusMismatch { .. }));
        assert_eq!(client.commits.lock().unwrap().len(), 0);
        assert_eq!(
            client.restorations.lock().unwrap().as_slice(),
            &["xkb:us::eng"]
        );
    }

    #[test]
    fn deliver_prompt_desk_pwa_permission_denied_pre_commit_epoch_change_fails_closed() {
        let client = MockIBusClient::new(MockIBusClientBehavior::EpochMismatch(2));
        let focus = MockFocusProvider::single(
            "client_type=WAYLAND wm_class=chrome-kobogfojfilpngocondjkpolfohghokk-Default pid=792010 id=1001",
        );
        let target = WaylandTargetIdentity::new(
            Some(1001),
            Some(792010),
            Some((
                "chrome-kobogfojfilpngocondjkpolfohghokk-Default".into(),
                "Google-chrome".into(),
            )),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );
        let resolver = MockProcExeResolver::with_uids(
            vec![
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "Permission denied",
                )),
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "Permission denied",
                )),
            ],
            Ok(1000),
            Ok(1000),
        );
        let backend = IBusDeliveryBackend::new_with_resolver(
            client.clone(),
            focus,
            IBusConfig::default(),
            resolver,
        );

        let res = backend.deliver(Some(&target), "Text").unwrap();
        assert!(matches!(
            res,
            IBusDeliveryOutcome::StaleFocusRejected { .. }
        ));
        assert_eq!(client.commits.lock().unwrap().len(), 0);
        assert_eq!(
            client.restorations.lock().unwrap().as_slice(),
            &["xkb:us::eng"]
        );
    }

    #[test]
    fn deliver_prompt_desk_pwa_permission_denied_not_cached_between_operations() {
        let client = MockIBusClient::default();
        let resolver = MockProcExeResolver::with_uids(
            vec![
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "Permission denied",
                )),
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "Permission denied",
                )),
            ],
            Ok(1000),
            Ok(1000),
        );

        let target_valid = WaylandTargetIdentity::new(
            Some(1001),
            Some(792010),
            Some((
                "chrome-kobogfojfilpngocondjkpolfohghokk-Default".into(),
                "Google-chrome".into(),
            )),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );

        let focus = MockFocusProvider::single(
            "client_type=WAYLAND wm_class=chrome-kobogfojfilpngocondjkpolfohghokk-Default pid=792010 id=1001",
        );
        let backend = IBusDeliveryBackend::new_with_resolver(
            client.clone(),
            focus,
            IBusConfig::default(),
            resolver,
        );

        // Op 1: valid fallback target succeeds
        let res1 = backend.deliver(Some(&target_valid), "First").unwrap();
        assert!(res1.is_success());
        assert_eq!(client.commits.lock().unwrap().len(), 1);

        // Op 2: second voice operation with different window (tampered/generic) immediately fails,
        // proving authorization is NOT cached between operations!
        let tampered_target = WaylandTargetIdentity::new(
            Some(2002),
            Some(792010),
            Some((
                "chrome-kobogfojfilpngocondjkpolfohghokk-Default".into(),
                "Google-chrome".into(),
            )),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );
        let res2 = backend.deliver(Some(&tampered_target), "Second").unwrap();
        assert!(matches!(res2, IBusDeliveryOutcome::FocusMismatch { .. }));
        assert_eq!(client.commits.lock().unwrap().len(), 1); // No new commit
    }

    #[test]
    fn test_backend_target_desktop_permission_denied_delivers_ibus_and_preserves_stale_focus_fail_closed(
    ) {
        let client = MockIBusClient::default();
        let resolver = MockProcExeResolver::with_uids(
            vec![
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "Permission denied",
                )),
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "Permission denied",
                )),
            ],
            Ok(1000),
            Ok(1000),
        );

        let codex_target = WaylandTargetIdentity::new(
            Some(1001),
            Some(12345),
            Some(("chatgpt".into(), "chatgpt".into())),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );

        // 1. Successful delivery path: exactly one commit, no clipboard semantics touched
        let focus =
            MockFocusProvider::single("client_type=WAYLAND wm_class=chatgpt pid=12345 id=1001");
        let backend = IBusDeliveryBackend::new_with_resolver(
            client.clone(),
            focus,
            IBusConfig::default(),
            resolver.clone(),
        );

        let outcome = backend
            .deliver(Some(&codex_target), "Codex Wayland delivery test")
            .unwrap();
        assert!(outcome.is_success());
        assert_eq!(client.activations.load(Ordering::SeqCst), 1);
        assert_eq!(client.commits.lock().unwrap().len(), 1);
        assert_eq!(
            client.commits.lock().unwrap()[0].1,
            "Codex Wayland delivery test"
        );
        assert_eq!(
            client.restorations.lock().unwrap().as_slice(),
            &["xkb:us::eng"]
        );

        // 2. Focus change before commit: fail closed, restored engine
        let client_focus_loss = MockIBusClient::default();
        let focus_loss = MockFocusProvider::new(vec![
            "client_type=WAYLAND wm_class=chatgpt pid=12345 id=1001".into(), // pre-activation match
            "client_type=WAYLAND wm_class=ptyxis pid=9999 id=2002".into(), // pre-commit focus mismatch!
        ]);
        let backend_focus_loss = IBusDeliveryBackend::new_with_resolver(
            client_focus_loss.clone(),
            focus_loss,
            IBusConfig::default(),
            resolver.clone(),
        );

        let outcome_loss = backend_focus_loss
            .deliver(Some(&codex_target), "Should not commit")
            .unwrap();
        assert!(matches!(
            outcome_loss,
            IBusDeliveryOutcome::FocusMismatch { .. }
        ));
        assert_eq!(client_focus_loss.commits.lock().unwrap().len(), 0);
        assert_eq!(
            client_focus_loss.restorations.lock().unwrap().as_slice(),
            &["xkb:us::eng"]
        );

        // 3. Epoch change before commit: fail closed, restored engine
        let client_epoch = MockIBusClient::new(MockIBusClientBehavior::EpochMismatch(99));
        let focus_epoch =
            MockFocusProvider::single("client_type=WAYLAND wm_class=chatgpt pid=12345 id=1001");
        let backend_epoch = IBusDeliveryBackend::new_with_resolver(
            client_epoch.clone(),
            focus_epoch,
            IBusConfig::default(),
            resolver,
        );

        let outcome_epoch = backend_epoch
            .deliver(Some(&codex_target), "Should reject on epoch")
            .unwrap();
        assert!(matches!(
            outcome_epoch,
            IBusDeliveryOutcome::StaleFocusRejected { .. }
        ));
        assert_eq!(client_epoch.commits.lock().unwrap().len(), 0);
        assert_eq!(
            client_epoch.restorations.lock().unwrap().as_slice(),
            &["xkb:us::eng"]
        );
    }

    #[test]
    fn test_backend_target_messaging_desktop_permission_denied_delivers_ibus_no_clipboard_fallback()
    {
        let client = MockIBusClient::default();
        let resolver = MockProcExeResolver::with_uids(
            vec![
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "Permission denied",
                )),
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "Permission denied",
                )),
            ],
            Ok(1000),
            Ok(1000),
        );

        let telegram_target = WaylandTargetIdentity::new(
            Some(1001),
            Some(12345),
            Some((
                "org.telegram.desktop._4c1ced142c778f46f0c3ec8ed2c920da".into(),
                "org.telegram.desktop._4c1ced142c778f46f0c3ec8ed2c920da".into(),
            )),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );

        // 1. Successful delivery path: exactly one commit, no clipboard fallback, engine restored
        let focus = MockFocusProvider::single(
            "client_type=WAYLAND wm_class=org.telegram.desktop._4c1ced142c778f46f0c3ec8ed2c920da pid=12345 id=1001",
        );
        let backend = IBusDeliveryBackend::new_with_resolver(
            client.clone(),
            focus,
            IBusConfig::default(),
            resolver.clone(),
        );

        let outcome = backend
            .deliver(Some(&telegram_target), "Telegram Wayland delivery test")
            .unwrap();
        assert!(outcome.is_success());
        assert_eq!(client.activations.load(Ordering::SeqCst), 1);
        assert_eq!(client.commits.lock().unwrap().len(), 1);
        assert_eq!(
            client.commits.lock().unwrap()[0].1,
            "Telegram Wayland delivery test"
        );
        assert_eq!(
            client.restorations.lock().unwrap().as_slice(),
            &["xkb:us::eng"]
        );

        // Also test exact executable Telegram target delivery
        let client_exe = MockIBusClient::default();
        let resolver_exe = MockProcExeResolver::new(vec![
            Ok(PathBuf::from("/opt/example/portables/telegram/Telegram")),
            Ok(PathBuf::from("/opt/example/portables/telegram/Telegram")),
            Ok(PathBuf::from("/opt/example/portables/telegram/Telegram")),
        ]);
        let telegram_exe_target = WaylandTargetIdentity::new(
            Some(1001),
            Some(12345),
            Some((
                "org.telegram.desktop._4c1ced142c778f46f0c3ec8ed2c920da".into(),
                "org.telegram.desktop._4c1ced142c778f46f0c3ec8ed2c920da".into(),
            )),
            Some("/opt/example/portables/telegram/Telegram".into()),
            None,
        );
        let focus_exe = MockFocusProvider::single(
            "client_type=WAYLAND wm_class=org.telegram.desktop._4c1ced142c778f46f0c3ec8ed2c920da pid=12345 id=1001",
        );
        let backend_exe = IBusDeliveryBackend::new_with_resolver(
            client_exe.clone(),
            focus_exe,
            IBusConfig::default(),
            resolver_exe,
        );
        let outcome_exe = backend_exe
            .deliver(Some(&telegram_exe_target), "Telegram exact exe test")
            .unwrap();
        assert!(outcome_exe.is_success());
        assert_eq!(client_exe.commits.lock().unwrap().len(), 1);
        assert_eq!(
            client_exe.commits.lock().unwrap()[0].1,
            "Telegram exact exe test"
        );
    }

    #[test]
    fn test_backend_target_messaging_desktop_stale_focus_and_epoch_mismatch_fail_closed() {
        let resolver = MockProcExeResolver::with_uids(
            vec![
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "Permission denied",
                )),
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "Permission denied",
                )),
            ],
            Ok(1000),
            Ok(1000),
        );

        let telegram_target = WaylandTargetIdentity::new(
            Some(1001),
            Some(12345),
            Some((
                "org.telegram.desktop._4c1ced142c778f46f0c3ec8ed2c920da".into(),
                "org.telegram.desktop._4c1ced142c778f46f0c3ec8ed2c920da".into(),
            )),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );

        // 1. Focus change before commit: fail closed, zero mutation, restored engine
        let client_focus_loss = MockIBusClient::default();
        let focus_loss = MockFocusProvider::new(vec![
            "client_type=WAYLAND wm_class=org.telegram.desktop._4c1ced142c778f46f0c3ec8ed2c920da pid=12345 id=1001".into(),
            "client_type=WAYLAND wm_class=ptyxis pid=9999 id=2002".into(),
        ]);
        let backend_focus_loss = IBusDeliveryBackend::new_with_resolver(
            client_focus_loss.clone(),
            focus_loss,
            IBusConfig::default(),
            resolver.clone(),
        );

        let outcome_loss = backend_focus_loss
            .deliver(Some(&telegram_target), "Should not commit")
            .unwrap();
        assert!(matches!(
            outcome_loss,
            IBusDeliveryOutcome::FocusMismatch { .. }
        ));
        assert_eq!(client_focus_loss.commits.lock().unwrap().len(), 0);
        assert_eq!(
            client_focus_loss.restorations.lock().unwrap().as_slice(),
            &["xkb:us::eng"]
        );

        // 2. Identity change before commit: focus changes to another window id within Telegram
        let client_id_change = MockIBusClient::default();
        let focus_id_change = MockFocusProvider::new(vec![
            "client_type=WAYLAND wm_class=org.telegram.desktop._4c1ced142c778f46f0c3ec8ed2c920da pid=12345 id=1001".into(),
            "client_type=WAYLAND wm_class=org.telegram.desktop._4c1ced142c778f46f0c3ec8ed2c920da pid=12345 id=9999".into(),
        ]);
        let backend_id_change = IBusDeliveryBackend::new_with_resolver(
            client_id_change.clone(),
            focus_id_change,
            IBusConfig::default(),
            resolver.clone(),
        );
        let outcome_id_change = backend_id_change
            .deliver(Some(&telegram_target), "Should not commit on id change")
            .unwrap();
        assert!(matches!(
            outcome_id_change,
            IBusDeliveryOutcome::FocusMismatch { .. }
        ));
        assert_eq!(client_id_change.commits.lock().unwrap().len(), 0);

        // 3. Epoch change before commit: fail closed, zero mutation, restored engine
        let client_epoch = MockIBusClient::new(MockIBusClientBehavior::EpochMismatch(99));
        let focus_epoch = MockFocusProvider::single(
            "client_type=WAYLAND wm_class=org.telegram.desktop._4c1ced142c778f46f0c3ec8ed2c920da pid=12345 id=1001",
        );
        let backend_epoch = IBusDeliveryBackend::new_with_resolver(
            client_epoch.clone(),
            focus_epoch,
            IBusConfig::default(),
            resolver,
        );

        let outcome_epoch = backend_epoch
            .deliver(Some(&telegram_target), "Should reject on epoch")
            .unwrap();
        assert!(matches!(
            outcome_epoch,
            IBusDeliveryOutcome::StaleFocusRejected { .. }
        ));
        assert_eq!(client_epoch.commits.lock().unwrap().len(), 0);
        assert_eq!(
            client_epoch.restorations.lock().unwrap().as_slice(),
            &["xkb:us::eng"]
        );
    }
}
