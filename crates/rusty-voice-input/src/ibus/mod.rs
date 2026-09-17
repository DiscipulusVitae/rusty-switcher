pub mod backend;
pub mod client;
pub mod target;

pub use backend::{
    derive_operation_id, format_ibus_timing_diagnostic, log_ibus_structural_timings,
    IBusDeliveryBackend, IBusDeliveryError, IBusDeliveryOutcome, IBusStructuralTimings,
};
pub use client::{
    probe_ibus_helper_readiness, IBusClient, IBusClientError, IBusCommandPath, IBusCommitResult,
    IBusEngineProcess, IBusEngineStatus, IBusHelperCapabilities, IBusHelperHandle,
    IBusPeerAttribution, MockCommitInvocation, MockIBusClient, MockIBusClientBehavior,
    SocketIBusClient, DEFAULT_IBUS_SOCKET_PATH,
};
pub use target::{
    authorize_wayland_target, authorize_wayland_target_with_fallback,
    authorize_wayland_target_with_policy,
    format_wayland_permission_denied_structural_fallback_diagnostic, is_codex_desktop_executable,
    is_codex_desktop_wm_class, is_google_chrome_family_wm_class,
    is_ordinary_google_chrome_wm_class, is_proven_chrome_pwa_wm_class,
    is_proven_google_chrome_executable, is_telegram_desktop_executable,
    is_telegram_desktop_wm_class, is_telegram_desktop_wm_class_str,
    log_wayland_permission_denied_structural_fallback_pass, CompositorClientType,
    PromptDeskPwaIdentityPolicy, WaylandAuthorizationKind, WaylandTargetAuthorization,
    WaylandTargetFamily, WaylandTargetIdentity, CHROME_CHROMIUM_IDENTIFIERS,
    CODEX_DESKTOP_EXECUTABLE, CODEX_DESKTOP_WM_CLASS, GOOGLE_CHROME_WM_CLASSES, GTK4_IDENTIFIERS,
    PROMPT_DESK_PWA_APP_ID, PROMPT_DESK_PWA_WM_CLASS_PREFIX, QT6_IDENTIFIERS,
    TELEGRAM_DESKTOP_WM_CLASS_PREFIX, VSCODE_ELECTRON_IDENTIFIERS, VTE_TERMINAL_IDENTIFIERS,
};
