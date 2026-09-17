pub mod atoms;
pub mod inserter;
pub mod manager;
pub mod payload;
pub mod target;

pub use atoms::{is_service_atom, X11Atoms};
pub use inserter::{
    format_clipboard_acquired_diagnostic, format_clipboard_proof_diagnostic,
    format_clipboard_race_diagnostic, format_clipboard_resnapshot_diagnostic,
    log_clipboard_acquired_diagnostic, log_clipboard_proof_diagnostic,
    log_clipboard_race_diagnostic, log_clipboard_resnapshot_diagnostic, X11InsertionError,
    X11InsertionOutcome, X11SafeInserter, DEFAULT_PASTE_SETTLE, MAX_CLIPBOARD_ACQUISITION_ATTEMPTS,
    MAX_CLIPBOARD_ACQUISITION_RETRIES,
};
pub use manager::{
    classify_clipboard_owner, format_clipboard_diag, format_owner_window, log_clipboard_diag,
    query_window_pid, query_window_wm_class, resolve_external_owner_with_resolver,
    ClipboardDiagRecord, ExternalOwnerResolution, ManagerStateSummary, OwnerClassification,
    TemporaryClipboardProof, X11ClipboardError, X11ClipboardManager,
};
pub use payload::{
    payload_digest, X11ClipboardSnapshot, X11TargetPayload, INCR_CHUNK_SIZE, INCR_CHUNK_TIMEOUT,
    MAX_CLIPBOARD_MEMORY, TRANSFER_TIMEOUT,
};
pub use target::{
    classify_fs_error, get_active_target_identity, get_active_target_identity_with_resolver,
    log_permission_denied_structural_fallback_pass, log_resolution_diagnostic,
    resolve_target_executable, resolve_target_executable_with_budget, validate_target,
    validate_target_with_fallback, ExecutableResolutionErrorKind, ExecutableResolutionResult,
    MockProcExeResolver, ProcExeResolver, RealProcExeResolver, StructuralIdentity,
    TargetAuthorization, TargetClassificationError, X11TargetIdentity, CODEX_EXPECTED_EXECUTABLE,
    MAX_RESOLUTION_RETRIES, RESOLUTION_RETRY_INTERVAL, RESOLUTION_TOTAL_BUDGET,
};
