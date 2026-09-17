use crate::x11::target::{ExecutableResolutionErrorKind, ProcExeResolver, RealProcExeResolver};

pub const PROMPT_DESK_PWA_APP_ID: &str = "kobogfojfilpngocondjkpolfohghokk";
pub const PROMPT_DESK_PWA_WM_CLASS_PREFIX: &str = "chrome-kobogfojfilpngocondjkpolfohghokk";

pub const CHROME_CHROMIUM_IDENTIFIERS: &[&str] = &[
    "google-chrome",
    "chrome",
    "chromium",
    "google-chrome-stable",
    "google-chrome-beta",
    "google-chrome-unstable",
];

pub const GOOGLE_CHROME_WM_CLASSES: &[&str] = &[
    "google-chrome",
    "google-chrome-stable",
    "google-chrome-beta",
    "google-chrome-unstable",
];

pub const CODEX_DESKTOP_EXECUTABLE: &str = "/usr/lib/example-desktop/ExampleDesktop";
pub const CODEX_DESKTOP_WM_CLASS: &str = "chatgpt";

pub fn is_codex_desktop_executable(path: &str) -> bool {
    path == CODEX_DESKTOP_EXECUTABLE
}

pub fn is_codex_desktop_wm_class(inst: &str, cls: &str) -> bool {
    inst.trim() == CODEX_DESKTOP_WM_CLASS && cls.trim() == CODEX_DESKTOP_WM_CLASS
}

pub const TELEGRAM_DESKTOP_WM_CLASS_PREFIX: &str = "org.telegram.desktop._";

pub fn is_telegram_desktop_executable(path: &str) -> bool {
    std::path::Path::new(path)
        .file_name()
        .and_then(|f| f.to_str())
        .map(|name| name == "Telegram" || name == "telegram-desktop")
        .unwrap_or(false)
}

pub fn is_telegram_desktop_wm_class_str(s: &str) -> bool {
    let trimmed = s.trim();
    if trimmed == "org.telegram.desktop" || trimmed == "telegram-desktop" {
        return true;
    }
    if let Some(suffix) = trimmed.strip_prefix(TELEGRAM_DESKTOP_WM_CLASS_PREFIX) {
        if !suffix.is_empty()
            && suffix.len() <= 64
            && suffix.chars().all(|c| c.is_ascii_hexdigit() || c == '_')
        {
            return true;
        }
    }
    false
}

pub fn is_telegram_desktop_wm_class(inst: &str, cls: &str) -> bool {
    is_telegram_desktop_wm_class_str(inst) && is_telegram_desktop_wm_class_str(cls)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptDeskPwaIdentityPolicy {
    pub app_id: String,
    pub wm_class_prefix: String,
}

impl Default for PromptDeskPwaIdentityPolicy {
    fn default() -> Self {
        Self {
            app_id: PROMPT_DESK_PWA_APP_ID.to_string(),
            wm_class_prefix: PROMPT_DESK_PWA_WM_CLASS_PREFIX.to_string(),
        }
    }
}

impl PromptDeskPwaIdentityPolicy {
    pub fn new(app_id: impl Into<String>) -> Self {
        let app_id = app_id.into();
        let wm_class_prefix = format!("chrome-{}", app_id);
        Self {
            app_id,
            wm_class_prefix,
        }
    }

    pub fn is_prompt_desk_wm_class(&self, wm_class_str: &str) -> bool {
        let trimmed = wm_class_str.trim();
        if trimmed == self.wm_class_prefix {
            return true;
        }
        if let Some(rest) = trimmed.strip_prefix(&self.wm_class_prefix) {
            if rest.starts_with('-') || rest.starts_with('_') {
                return true;
            }
        }
        false
    }

    pub fn matches_target(&self, target: &WaylandTargetIdentity) -> bool {
        if target.client_type != CompositorClientType::Wayland {
            return false;
        }
        let (inst, cls) = match &target.wm_class {
            Some((i, c)) => (i.as_str(), c.as_str()),
            None => return false,
        };
        self.is_prompt_desk_wm_class(inst) || self.is_prompt_desk_wm_class(cls)
    }
}

pub const VSCODE_ELECTRON_IDENTIFIERS: &[&str] = &[
    "code",
    "code-oss",
    "vscode",
    "com.visualstudio.code",
    "visual-studio-code",
];

pub const VTE_TERMINAL_IDENTIFIERS: &[&str] = &[
    "ptyxis",
    "gnome-terminal-server",
    "gnome-terminal",
    "kgx",
    "vte",
    "x-terminal-emulator",
];

pub const QT6_IDENTIFIERS: &[&str] = &["qt6", "keditbookmarks"];

pub const GTK4_IDENTIFIERS: &[&str] = &[
    "gtk4",
    "nautilus",
    "gnome-text-editor",
    "gedit",
    "loupe",
    "org.gnome.texteditor",
    "org.gnome.nautilus",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum CompositorClientType {
    Wayland,
    X11,
    Unknown,
}

impl CompositorClientType {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_uppercase().as_str() {
            "WAYLAND" => Self::Wayland,
            "X11" => Self::X11,
            _ => Self::Unknown,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Wayland => "WAYLAND",
            Self::X11 => "X11",
            Self::Unknown => "UNKNOWN",
        }
    }

    pub fn is_wayland(&self) -> bool {
        matches!(self, Self::Wayland)
    }

    pub fn is_x11(&self) -> bool {
        matches!(self, Self::X11)
    }

    pub fn is_unknown(&self) -> bool {
        matches!(self, Self::Unknown)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaylandTargetIdentity {
    pub client_type: CompositorClientType,
    pub window_id: Option<u64>,
    pub pid: Option<u32>,
    pub wm_class: Option<(String, String)>,
    pub executable: Option<String>,
    pub resolution_error: Option<ExecutableResolutionErrorKind>,
}

impl WaylandTargetIdentity {
    pub fn new(
        window_id: Option<u64>,
        pid: Option<u32>,
        wm_class: Option<(String, String)>,
        executable: Option<String>,
        resolution_error: Option<ExecutableResolutionErrorKind>,
    ) -> Self {
        Self {
            client_type: CompositorClientType::Wayland,
            window_id,
            pid,
            wm_class,
            executable,
            resolution_error,
        }
    }

    pub fn with_client_type(
        client_type: CompositorClientType,
        window_id: Option<u64>,
        pid: Option<u32>,
        wm_class: Option<(String, String)>,
        executable: Option<String>,
        resolution_error: Option<ExecutableResolutionErrorKind>,
    ) -> Self {
        Self {
            client_type,
            window_id,
            pid,
            wm_class,
            executable,
            resolution_error,
        }
    }

    pub fn matches_wm_class(&self, other: &WaylandTargetIdentity) -> bool {
        match (&self.wm_class, &other.wm_class) {
            (Some((i1, c1)), Some((i2, c2))) => {
                if i1 == i2 && c1 == c2 {
                    return true;
                }
                if i1 == c1 && (i1 == i2 || i1 == c2) {
                    return true;
                }
                if i2 == c2 && (i2 == i1 || i2 == c1) {
                    return true;
                }
                false
            }
            _ => false,
        }
    }

    pub fn matches_target(&self, other: &WaylandTargetIdentity) -> bool {
        self.client_type == CompositorClientType::Wayland
            && other.client_type == CompositorClientType::Wayland
            && self.window_id.is_some()
            && self.window_id != Some(0)
            && self.window_id == other.window_id
            && self.pid.is_some()
            && self.pid != Some(0)
            && self.pid == other.pid
            && self.matches_wm_class(other)
    }

    pub fn is_prompt_desk_pwa(&self) -> bool {
        PromptDeskPwaIdentityPolicy::default().matches_target(self)
    }

    pub fn is_prompt_desk_pwa_with_policy(&self, policy: &PromptDeskPwaIdentityPolicy) -> bool {
        policy.matches_target(self)
    }

    pub fn is_ordinary_google_chrome(&self) -> bool {
        if self.client_type != CompositorClientType::Wayland {
            return false;
        }
        let (inst, cls) = match &self.wm_class {
            Some((i, c)) => (i.as_str(), c.as_str()),
            None => return false,
        };
        is_ordinary_google_chrome_wm_class(inst, cls)
    }

    pub fn is_google_chrome_family(&self) -> bool {
        if self.client_type != CompositorClientType::Wayland {
            return false;
        }
        let (inst, cls) = match &self.wm_class {
            Some((i, c)) => (i.as_str(), c.as_str()),
            None => return false,
        };
        is_google_chrome_family_wm_class(inst, cls, &PromptDeskPwaIdentityPolicy::default())
    }

    pub fn is_codex_desktop(&self) -> bool {
        if self.client_type != CompositorClientType::Wayland {
            return false;
        }
        let (inst, cls) = match &self.wm_class {
            Some((i, c)) => (i.as_str(), c.as_str()),
            None => {
                return self.executable.as_deref() == Some(CODEX_DESKTOP_EXECUTABLE);
            }
        };
        is_codex_desktop_wm_class(inst, cls)
    }

    pub fn is_telegram_desktop(&self) -> bool {
        if self.client_type != CompositorClientType::Wayland {
            return false;
        }
        match &self.wm_class {
            Some((inst, cls)) => is_telegram_desktop_wm_class(inst, cls),
            None => self
                .executable
                .as_deref()
                .map(is_telegram_desktop_executable)
                .unwrap_or(false),
        }
    }

    pub fn wm_class_string(&self) -> String {
        match &self.wm_class {
            Some((inst, cls)) => format!("\"{inst}\", \"{cls}\""),
            None => String::new(),
        }
    }

    pub fn summary(&self) -> String {
        format!(
            "client_type={} window_id={:?} pid={:?} wm_class=[{}] exe={} err={}",
            self.client_type.as_str(),
            self.window_id,
            self.pid,
            self.wm_class_string(),
            self.executable.as_deref().unwrap_or("none"),
            self.resolution_error.map_or("none", |e| e.as_str())
        )
    }

    /// Парсинг строки фокуса от GNOME Shell D-Bus InputSourceSwitch.GetFocusIdentity():
    /// например "client_type=WAYLAND wm_class=code pid=12345 id=42"
    pub fn parse<R: ProcExeResolver + ?Sized>(raw: &str, resolver: &R) -> Option<Self> {
        let raw = raw.trim();
        if raw.is_empty() || raw == "no_focus_window" || raw.starts_with("focus_error") {
            return None;
        }

        let mut client_type = None;
        let mut wm_class_raw = None;
        let mut pid_val = None;
        let mut id_val = None;

        for part in raw.split_whitespace() {
            if let Some((k, v)) = part.split_once('=') {
                match k {
                    "client_type" => client_type = Some(CompositorClientType::parse(v)),
                    "wm_class" => wm_class_raw = Some(v.to_string()),
                    "pid" => pid_val = v.parse::<u32>().ok(),
                    "id" => id_val = v.parse::<u64>().ok(),
                    _ => {}
                }
            }
        }

        let wm_class = wm_class_raw.map(|cls| {
            if let Some((inst, c)) = cls.split_once(',') {
                (inst.trim().to_string(), c.trim().to_string())
            } else {
                (cls.clone(), cls)
            }
        });

        let mut executable = None;
        let mut resolution_error = None;

        if let Some(pid) = pid_val {
            match resolver.read_exe_link(pid) {
                Ok(path) => {
                    executable = Some(path.to_string_lossy().into_owned());
                }
                Err(err) => {
                    resolution_error =
                        Some(crate::x11::target::classify_fs_error(resolver, pid, &err));
                }
            }
        }

        Some(Self {
            client_type: client_type.unwrap_or(CompositorClientType::Unknown),
            window_id: id_val,
            pid: pid_val,
            wm_class,
            executable,
            resolution_error,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaylandTargetFamily {
    Gtk4,
    VteTerminal,
    Qt6,
    ElectronVsCode,
    CodexDesktop,
    TelegramDesktop,
    PromptDeskPwa,
    GoogleChrome,
    ChromeChromiumUnsupported,
    Unknown,
}

impl WaylandTargetFamily {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Gtk4 => "gtk4",
            Self::VteTerminal => "vte_terminal",
            Self::Qt6 => "qt6",
            Self::ElectronVsCode => "electron_vscode",
            Self::CodexDesktop => "codex_desktop",
            Self::TelegramDesktop => "telegram_desktop",
            Self::PromptDeskPwa => "prompt_desk_pwa",
            Self::GoogleChrome => "google_chrome",
            Self::ChromeChromiumUnsupported => "chrome_chromium_unsupported",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaylandAuthorizationKind {
    ExactExecutable,
    StructuralFallback,
}

impl WaylandAuthorizationKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::ExactExecutable => "exact_executable",
            Self::StructuralFallback => "structural_fallback",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WaylandTargetAuthorization {
    Authorized {
        family: WaylandTargetFamily,
        executable: Option<String>,
        kind: WaylandAuthorizationKind,
    },
    RejectedChrome {
        reason: String,
    },
    RejectedUnauthorizedFamily {
        reason: String,
    },
    RejectedMissingIdentity {
        reason: String,
    },
}

impl WaylandTargetAuthorization {
    pub fn is_authorized(&self) -> bool {
        matches!(self, Self::Authorized { .. })
    }

    pub fn is_exact_executable(&self) -> bool {
        matches!(
            self,
            Self::Authorized {
                kind: WaylandAuthorizationKind::ExactExecutable,
                ..
            }
        )
    }

    pub fn is_structural_fallback(&self) -> bool {
        matches!(
            self,
            Self::Authorized {
                kind: WaylandAuthorizationKind::StructuralFallback,
                ..
            }
        )
    }

    pub fn authorization_kind(&self) -> Option<WaylandAuthorizationKind> {
        match self {
            Self::Authorized { kind, .. } => Some(*kind),
            _ => None,
        }
    }

    pub fn rejection_reason(&self) -> Option<&str> {
        match self {
            Self::RejectedChrome { reason }
            | Self::RejectedUnauthorizedFamily { reason }
            | Self::RejectedMissingIdentity { reason } => Some(reason.as_str()),
            Self::Authorized { .. } => None,
        }
    }
}

pub fn is_proven_chrome_pwa_wm_class(
    inst: &str,
    cls: &str,
    policy: &PromptDeskPwaIdentityPolicy,
) -> bool {
    let inst_pwa = policy.is_prompt_desk_wm_class(inst);
    let cls_pwa = policy.is_prompt_desk_wm_class(cls);

    if inst_pwa && cls_pwa {
        return true;
    }
    if inst_pwa && contains_any_case_insensitive(cls, CHROME_CHROMIUM_IDENTIFIERS) {
        return true;
    }
    if cls_pwa && contains_any_case_insensitive(inst, CHROME_CHROMIUM_IDENTIFIERS) {
        return true;
    }
    false
}

pub fn is_proven_google_chrome_executable(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    // Strictly reject known non-Google-Chrome runtimes/browsers
    if lower.contains("chromium")
        || lower.contains("code")
        || lower.contains("electron")
        || lower.contains("brave")
        || lower.contains("msedge")
    {
        return false;
    }

    if lower == "/opt/google/chrome/chrome"
        || lower == "/opt/google/chrome/google-chrome"
        || lower == "/usr/bin/google-chrome"
        || lower == "/usr/bin/google-chrome-stable"
        || lower == "/opt/google/chrome-beta/chrome"
        || lower == "/opt/google/chrome-unstable/chrome"
        || lower == "/usr/bin/google-chrome-beta"
        || lower == "/usr/bin/google-chrome-unstable"
    {
        return true;
    }

    let p = std::path::Path::new(path);
    if let Some(file_name) = p.file_name().and_then(|f| f.to_str()) {
        let file_lower = file_name.to_ascii_lowercase();
        if file_lower == "google-chrome" || file_lower == "google-chrome-stable" {
            return true;
        }
        if file_lower == "chrome" {
            if let Some(parent) = p.parent().and_then(|p| p.to_str()) {
                let parent_lower = parent.to_ascii_lowercase();
                if parent_lower.contains("google/chrome") || parent_lower.contains("google-chrome")
                {
                    return true;
                }
            }
        }
    }

    false
}

fn is_google_chrome_wm_class_name(value: &str) -> bool {
    GOOGLE_CHROME_WM_CLASSES
        .iter()
        .any(|name| value.trim().eq_ignore_ascii_case(name))
}

fn is_google_chrome_pwa_wm_class(value: &str) -> bool {
    let lower = value.trim().to_ascii_lowercase();
    (lower.starts_with("chrome-") && lower.len() > "chrome-".len())
        || (lower.starts_with("crx_") && lower.len() > "crx_".len())
}

pub fn is_google_chrome_family_wm_class(
    inst: &str,
    cls: &str,
    policy: &PromptDeskPwaIdentityPolicy,
) -> bool {
    let inst_trim = inst.trim();
    let cls_trim = cls.trim();

    // Prompt Desk remains an explicit stricter special case.
    if policy.is_prompt_desk_wm_class(inst_trim) || policy.is_prompt_desk_wm_class(cls_trim) {
        return is_proven_chrome_pwa_wm_class(inst_trim, cls_trim, policy);
    }

    let inst_chrome = is_google_chrome_wm_class_name(inst_trim);
    let cls_chrome = is_google_chrome_wm_class_name(cls_trim);
    let inst_pwa = is_google_chrome_pwa_wm_class(inst_trim);
    let cls_pwa = is_google_chrome_pwa_wm_class(cls_trim);

    // GNOME may expose one WM_CLASS value, which the parser mirrors into both
    // tuple fields. That value is sufficient when it is an exact Chrome class
    // or a Chrome app identity. With two distinct values, require the paired
    // Google Chrome class. This admits every Chrome PWA app-id without
    // turning Chromium-like identities into an allowlist bypass.
    (inst_trim == cls_trim && (inst_chrome || inst_pwa))
        || (inst_chrome && (cls_chrome || cls_pwa))
        || (cls_chrome && (inst_chrome || inst_pwa))
}

pub fn is_ordinary_google_chrome_wm_class(inst: &str, cls: &str) -> bool {
    let policy = PromptDeskPwaIdentityPolicy::default();
    is_google_chrome_family_wm_class(inst, cls, &policy)
        && !is_google_chrome_pwa_wm_class(inst)
        && !is_google_chrome_pwa_wm_class(cls)
}

pub fn format_wayland_permission_denied_structural_fallback_diagnostic(
    window_id: Option<u64>,
    pid: u32,
    wm_class_string: &str,
) -> String {
    format!(
        "rusty-voice-input: wayland permission_denied_structural_fallback PASS (window_id={:?}, pid={}, wm_class=[{}])",
        window_id, pid, wm_class_string
    )
}

pub fn log_wayland_permission_denied_structural_fallback_pass(
    window_id: Option<u64>,
    pid: u32,
    wm_class_string: &str,
) {
    eprintln!(
        "{}",
        format_wayland_permission_denied_structural_fallback_diagnostic(
            window_id,
            pid,
            wm_class_string
        )
    );
}

fn contains_any_case_insensitive(text: &str, needles: &[&str]) -> bool {
    let lower = text.to_ascii_lowercase();
    for needle in needles {
        if lower.contains(&needle.to_ascii_lowercase()) {
            return true;
        }
    }
    false
}

/// Авторизация целевого native Wayland окна с поддержкой безопасного структурного fallback:
/// 1. Обычный readable executable path остаётся первым и требует точного совпадения.
/// 2. При typed PermissionDenied для exact Prompt Desk PWA или generic Google Chrome family
///    разрешён безопасный структурный fallback:
///    - exact Prompt Desk app id только для его stricter special case;
///    - structurally proven Google Chrome family в WM identity для generic path
///    - non-zero PID и window id
///    - stop target совпадает с target identity
///    - same-UID check: UID процесса совпадает с UID daemon
/// 3. Chromium, unknown client type, wrong executable или mismatch остаются strictly fail-closed.
pub fn authorize_wayland_target_with_fallback<R: ProcExeResolver + ?Sized>(
    target: &WaylandTargetIdentity,
    policy: &PromptDeskPwaIdentityPolicy,
    expected_target: Option<&WaylandTargetIdentity>,
    resolver: Option<&R>,
) -> WaylandTargetAuthorization {
    // 0. Client type check: only CompositorClientType::Wayland is authorized
    if target.client_type != CompositorClientType::Wayland {
        return WaylandTargetAuthorization::RejectedUnauthorizedFamily {
            reason: format!(
                "client type {:?} is not authorized for native Wayland delivery (fail-closed)",
                target.client_type
            ),
        };
    }

    let wm_class_inst = target
        .wm_class
        .as_ref()
        .map(|(inst, _)| inst.as_str())
        .unwrap_or("");
    let wm_class_cls = target
        .wm_class
        .as_ref()
        .map(|(_, cls)| cls.as_str())
        .unwrap_or("");
    let exe = target.executable.as_deref().unwrap_or("");

    // 1. Prompt Desk PWA explicit identity policy check
    let is_pwa_inst = policy.is_prompt_desk_wm_class(wm_class_inst);
    let is_pwa_cls = policy.is_prompt_desk_wm_class(wm_class_cls);

    if is_pwa_inst || is_pwa_cls {
        // Enforce structural identity completeness for Prompt Desk PWA
        if target.window_id.is_none() || target.window_id == Some(0) {
            return WaylandTargetAuthorization::RejectedMissingIdentity {
                reason: "Prompt Desk PWA target missing window id (fail-closed)".into(),
            };
        }
        let pid = match target.pid {
            Some(p) if p > 0 => p,
            _ => {
                return WaylandTargetAuthorization::RejectedMissingIdentity {
                    reason: "Prompt Desk PWA target missing PID (fail-closed)".into(),
                };
            }
        };

        // Enforce proven Chrome/Chromium family in WM identity
        if !is_proven_chrome_pwa_wm_class(wm_class_inst, wm_class_cls, policy) {
            return WaylandTargetAuthorization::RejectedUnauthorizedFamily {
                reason: format!(
                    "Prompt Desk PWA WM identity [{}] is not a proven Chrome/Chromium family (fail-closed)",
                    target.wm_class_string()
                ),
            };
        }

        // 1a. Ordinary readable executable path is checked first
        if let Some(ref readable_exe) = target.executable {
            if contains_any_case_insensitive(readable_exe, CHROME_CHROMIUM_IDENTIFIERS) {
                return WaylandTargetAuthorization::Authorized {
                    family: WaylandTargetFamily::PromptDeskPwa,
                    executable: target.executable.clone(),
                    kind: WaylandAuthorizationKind::ExactExecutable,
                };
            } else {
                // Readable wrong executable: strictly fail-closed, fallback is NOT considered!
                return WaylandTargetAuthorization::RejectedUnauthorizedFamily {
                    reason: format!(
                        "Prompt Desk PWA executable '{readable_exe}' is not a verified Chrome/Chromium binary (fail-closed)"
                    ),
                };
            }
        }

        // 1b. Fallback path: ONLY for typed PermissionDenied
        match target.resolution_error {
            Some(ExecutableResolutionErrorKind::PermissionDenied) => {
                // Fallback requires stop target
                let stop_target = match expected_target {
                    Some(st) => st,
                    None => {
                        return WaylandTargetAuthorization::RejectedMissingIdentity {
                            reason: "Prompt Desk PWA fallback authorization requires stop target (missing stop target)".into(),
                        };
                    }
                };

                // Stop target must match target identity
                if stop_target.client_type != CompositorClientType::Wayland
                    || stop_target.window_id != target.window_id
                    || stop_target.pid != target.pid
                    || !target.matches_wm_class(stop_target)
                {
                    return WaylandTargetAuthorization::RejectedMissingIdentity {
                        reason: format!(
                            "target identity does not match stop target (expected: {}, actual: {})",
                            stop_target.summary(),
                            target.summary()
                        ),
                    };
                }

                // Stop target itself must match Prompt Desk PWA policy
                if !policy.matches_target(stop_target) {
                    return WaylandTargetAuthorization::RejectedMissingIdentity {
                        reason: "stop target does not match Prompt Desk PWA policy (fail-closed)"
                            .into(),
                    };
                }

                // Fallback requires resolver for same-UID check
                let resolver = match resolver {
                    Some(r) => r,
                    None => {
                        return WaylandTargetAuthorization::RejectedMissingIdentity {
                            reason: "resolver required for same-UID check during fallback authorization (fail-closed)".into(),
                        };
                    }
                };

                let proc_uid = match resolver.get_proc_uid(pid) {
                    Ok(u) => u,
                    Err(e) => {
                        return WaylandTargetAuthorization::RejectedMissingIdentity {
                            reason: format!("cannot determine target process uid: {e}"),
                        };
                    }
                };

                let daemon_uid = match resolver.get_daemon_uid() {
                    Ok(u) => u,
                    Err(e) => {
                        return WaylandTargetAuthorization::RejectedMissingIdentity {
                            reason: format!("cannot determine daemon uid: {e}"),
                        };
                    }
                };

                if proc_uid != daemon_uid {
                    return WaylandTargetAuthorization::RejectedUnauthorizedFamily {
                        reason: format!(
                            "target process uid {proc_uid} does not match daemon uid {daemon_uid} (fail-closed)"
                        ),
                    };
                }

                // All structural predicates passed!
                log_wayland_permission_denied_structural_fallback_pass(
                    target.window_id,
                    pid,
                    &target.wm_class_string(),
                );

                return WaylandTargetAuthorization::Authorized {
                    family: WaylandTargetFamily::PromptDeskPwa,
                    executable: None,
                    kind: WaylandAuthorizationKind::StructuralFallback,
                };
            }
            Some(err_kind) => {
                return WaylandTargetAuthorization::RejectedMissingIdentity {
                    reason: format!(
                        "Prompt Desk PWA executable resolution error '{}' is not eligible for fallback (fail-closed)",
                        err_kind.as_str()
                    ),
                };
            }
            None => {
                return WaylandTargetAuthorization::RejectedMissingIdentity {
                    reason: "Prompt Desk PWA missing executable path without typed PermissionDenied (fail-closed)".into(),
                };
            }
        }
    }

    // 2. Generic Google Chrome family (ordinary tabs and every proven Chrome PWA)
    let is_google_chrome_family =
        is_google_chrome_family_wm_class(wm_class_inst, wm_class_cls, policy);

    if is_google_chrome_family {
        // Enforce structural identity completeness
        if target.window_id.is_none() || target.window_id == Some(0) {
            return WaylandTargetAuthorization::RejectedMissingIdentity {
                reason: "Google Chrome target missing window id (fail-closed)".into(),
            };
        }
        let pid = match target.pid {
            Some(p) if p > 0 => p,
            _ => {
                return WaylandTargetAuthorization::RejectedMissingIdentity {
                    reason: "Google Chrome target missing PID (fail-closed)".into(),
                };
            }
        };

        // 2a. Ordinary readable executable path is checked first
        if let Some(ref readable_exe) = target.executable {
            if is_proven_google_chrome_executable(readable_exe) {
                return WaylandTargetAuthorization::Authorized {
                    family: WaylandTargetFamily::GoogleChrome,
                    executable: target.executable.clone(),
                    kind: WaylandAuthorizationKind::ExactExecutable,
                };
            } else {
                // Readable wrong executable: strictly fail-closed, fallback is NEVER considered!
                return WaylandTargetAuthorization::RejectedChrome {
                    reason: format!(
                        "Google Chrome target executable '{readable_exe}' is not a verified Google Chrome binary (fail-closed)"
                    ),
                };
            }
        }

        // 2b. Fallback path: ONLY for typed PermissionDenied
        match target.resolution_error {
            Some(ExecutableResolutionErrorKind::PermissionDenied) => {
                // Fallback requires stop target
                let stop_target = match expected_target {
                    Some(st) => st,
                    None => {
                        return WaylandTargetAuthorization::RejectedMissingIdentity {
                            reason: "Google Chrome fallback authorization requires stop target (missing stop target)".into(),
                        };
                    }
                };

                // Stop target must match target identity
                if stop_target.client_type != CompositorClientType::Wayland
                    || stop_target.window_id != target.window_id
                    || stop_target.pid != target.pid
                    || !target.matches_wm_class(stop_target)
                {
                    return WaylandTargetAuthorization::RejectedMissingIdentity {
                        reason: format!(
                            "target identity does not match stop target (expected: {}, actual: {})",
                            stop_target.summary(),
                            target.summary()
                        ),
                    };
                }

                // Stop target itself must match the same generic Google Chrome family proof.
                let st_inst = stop_target
                    .wm_class
                    .as_ref()
                    .map(|(i, _)| i.as_str())
                    .unwrap_or("");
                let st_cls = stop_target
                    .wm_class
                    .as_ref()
                    .map(|(_, c)| c.as_str())
                    .unwrap_or("");
                if !is_google_chrome_family_wm_class(st_inst, st_cls, policy) {
                    return WaylandTargetAuthorization::RejectedMissingIdentity {
                        reason:
                            "stop target does not match Google Chrome family policy (fail-closed)"
                                .into(),
                    };
                }

                // Fallback requires resolver for same-UID check
                let resolver = match resolver {
                    Some(r) => r,
                    None => {
                        return WaylandTargetAuthorization::RejectedMissingIdentity {
                            reason: "resolver required for same-UID check during fallback authorization (fail-closed)".into(),
                        };
                    }
                };

                let proc_uid = match resolver.get_proc_uid(pid) {
                    Ok(u) => u,
                    Err(e) => {
                        return WaylandTargetAuthorization::RejectedMissingIdentity {
                            reason: format!("cannot determine target process uid: {e}"),
                        };
                    }
                };

                let daemon_uid = match resolver.get_daemon_uid() {
                    Ok(u) => u,
                    Err(e) => {
                        return WaylandTargetAuthorization::RejectedMissingIdentity {
                            reason: format!("cannot determine daemon uid: {e}"),
                        };
                    }
                };

                if proc_uid != daemon_uid {
                    return WaylandTargetAuthorization::RejectedUnauthorizedFamily {
                        reason: format!(
                            "target process uid {proc_uid} does not match daemon uid {daemon_uid} (fail-closed)"
                        ),
                    };
                }

                // All structural predicates passed!
                log_wayland_permission_denied_structural_fallback_pass(
                    target.window_id,
                    pid,
                    &target.wm_class_string(),
                );

                return WaylandTargetAuthorization::Authorized {
                    family: WaylandTargetFamily::GoogleChrome,
                    executable: None,
                    kind: WaylandAuthorizationKind::StructuralFallback,
                };
            }
            Some(err_kind) => {
                return WaylandTargetAuthorization::RejectedMissingIdentity {
                    reason: format!(
                        "Google Chrome executable resolution error '{}' is not eligible for fallback (fail-closed)",
                        err_kind.as_str()
                    ),
                };
            }
            None => {
                return WaylandTargetAuthorization::RejectedMissingIdentity {
                    reason: "Google Chrome missing executable path without typed PermissionDenied (fail-closed)".into(),
                };
            }
        }
    }

    // 3. Codex Desktop (native Wayland Electron app)
    let is_codex_wm = is_codex_desktop_wm_class(wm_class_inst, wm_class_cls);
    let is_codex_exact_exe = target.executable.as_deref() == Some(CODEX_DESKTOP_EXECUTABLE);

    if is_codex_wm || (target.wm_class.is_none() && is_codex_exact_exe) {
        // Enforce structural identity completeness
        if target.window_id.is_none() || target.window_id == Some(0) {
            return WaylandTargetAuthorization::RejectedMissingIdentity {
                reason: "Codex Desktop target missing window id (fail-closed)".into(),
            };
        }
        let pid = match target.pid {
            Some(p) if p > 0 => p,
            _ => {
                return WaylandTargetAuthorization::RejectedMissingIdentity {
                    reason: "Codex Desktop target missing PID (fail-closed)".into(),
                };
            }
        };

        // 3a. Ordinary readable executable path: strictly /usr/lib/example-desktop/ExampleDesktop
        if let Some(ref readable_exe) = target.executable {
            if is_codex_desktop_executable(readable_exe) {
                return WaylandTargetAuthorization::Authorized {
                    family: WaylandTargetFamily::CodexDesktop,
                    executable: target.executable.clone(),
                    kind: WaylandAuthorizationKind::ExactExecutable,
                };
            } else {
                // Readable wrong executable: strictly fail-closed, fallback is NEVER considered!
                return WaylandTargetAuthorization::RejectedUnauthorizedFamily {
                    reason: format!(
                        "Codex Desktop target executable '{readable_exe}' is not verified Codex Desktop binary (fail-closed)"
                    ),
                };
            }
        }

        // 3b. Fallback path: ONLY for typed PermissionDenied
        match target.resolution_error {
            Some(ExecutableResolutionErrorKind::PermissionDenied) => {
                // Fallback requires stop target
                let stop_target = match expected_target {
                    Some(st) => st,
                    None => {
                        return WaylandTargetAuthorization::RejectedMissingIdentity {
                            reason: "Codex Desktop fallback authorization requires stop target (missing stop target)".into(),
                        };
                    }
                };

                // Stop target must match target identity
                if stop_target.client_type != CompositorClientType::Wayland
                    || stop_target.window_id != target.window_id
                    || stop_target.pid != target.pid
                    || !target.matches_wm_class(stop_target)
                {
                    return WaylandTargetAuthorization::RejectedMissingIdentity {
                        reason: format!(
                            "target identity does not match stop target (expected: {}, actual: {})",
                            stop_target.summary(),
                            target.summary()
                        ),
                    };
                }

                // Stop target itself must match exact Codex Desktop WM identity
                let st_inst = stop_target
                    .wm_class
                    .as_ref()
                    .map(|(i, _)| i.as_str())
                    .unwrap_or("");
                let st_cls = stop_target
                    .wm_class
                    .as_ref()
                    .map(|(_, c)| c.as_str())
                    .unwrap_or("");
                if !is_codex_desktop_wm_class(st_inst, st_cls) {
                    return WaylandTargetAuthorization::RejectedMissingIdentity {
                        reason: "stop target does not match Codex Desktop WM policy (fail-closed)"
                            .into(),
                    };
                }

                // Fallback requires resolver for same-UID check
                let resolver = match resolver {
                    Some(r) => r,
                    None => {
                        return WaylandTargetAuthorization::RejectedMissingIdentity {
                            reason: "resolver required for same-UID check during fallback authorization (fail-closed)".into(),
                        };
                    }
                };

                let proc_uid = match resolver.get_proc_uid(pid) {
                    Ok(u) => u,
                    Err(e) => {
                        return WaylandTargetAuthorization::RejectedMissingIdentity {
                            reason: format!("cannot determine target process uid: {e}"),
                        };
                    }
                };

                let daemon_uid = match resolver.get_daemon_uid() {
                    Ok(u) => u,
                    Err(e) => {
                        return WaylandTargetAuthorization::RejectedMissingIdentity {
                            reason: format!("cannot determine daemon uid: {e}"),
                        };
                    }
                };

                if proc_uid != daemon_uid {
                    return WaylandTargetAuthorization::RejectedUnauthorizedFamily {
                        reason: format!(
                            "target process uid {proc_uid} does not match daemon uid {daemon_uid} (fail-closed)"
                        ),
                    };
                }

                // All structural predicates passed!
                log_wayland_permission_denied_structural_fallback_pass(
                    target.window_id,
                    pid,
                    &target.wm_class_string(),
                );

                return WaylandTargetAuthorization::Authorized {
                    family: WaylandTargetFamily::CodexDesktop,
                    executable: None,
                    kind: WaylandAuthorizationKind::StructuralFallback,
                };
            }
            Some(err_kind) => {
                return WaylandTargetAuthorization::RejectedMissingIdentity {
                    reason: format!(
                        "Codex Desktop executable resolution error '{}' is not eligible for fallback (fail-closed)",
                        err_kind.as_str()
                    ),
                };
            }
            None => {
                return WaylandTargetAuthorization::RejectedMissingIdentity {
                    reason: "Codex Desktop missing executable path without typed PermissionDenied (fail-closed)".into(),
                };
            }
        }
    }

    // 4. Telegram Desktop (native Wayland)
    let is_telegram_wm = is_telegram_desktop_wm_class(wm_class_inst, wm_class_cls);
    let is_telegram_exact_exe = target
        .executable
        .as_deref()
        .map(is_telegram_desktop_executable)
        .unwrap_or(false);

    if is_telegram_wm || (target.wm_class.is_none() && is_telegram_exact_exe) {
        // Enforce structural identity completeness
        if target.window_id.is_none() || target.window_id == Some(0) {
            return WaylandTargetAuthorization::RejectedMissingIdentity {
                reason: "Telegram Desktop target missing window id (fail-closed)".into(),
            };
        }
        let pid = match target.pid {
            Some(p) if p > 0 => p,
            _ => {
                return WaylandTargetAuthorization::RejectedMissingIdentity {
                    reason: "Telegram Desktop target missing PID (fail-closed)".into(),
                };
            }
        };

        // 4a. Ordinary readable executable path: checked first
        if let Some(ref readable_exe) = target.executable {
            if is_telegram_desktop_executable(readable_exe) {
                return WaylandTargetAuthorization::Authorized {
                    family: WaylandTargetFamily::TelegramDesktop,
                    executable: target.executable.clone(),
                    kind: WaylandAuthorizationKind::ExactExecutable,
                };
            } else {
                // Readable wrong executable: strictly fail-closed, fallback is NEVER considered!
                return WaylandTargetAuthorization::RejectedUnauthorizedFamily {
                    reason: format!(
                        "Telegram Desktop target executable '{readable_exe}' is not verified Telegram Desktop binary (fail-closed)"
                    ),
                };
            }
        }

        // 4b. Fallback path: ONLY for typed PermissionDenied
        match target.resolution_error {
            Some(ExecutableResolutionErrorKind::PermissionDenied) => {
                // Fallback requires stop target
                let stop_target = match expected_target {
                    Some(st) => st,
                    None => {
                        return WaylandTargetAuthorization::RejectedMissingIdentity {
                            reason: "Telegram Desktop fallback authorization requires stop target (missing stop target)".into(),
                        };
                    }
                };

                // Stop target must match target identity
                if stop_target.client_type != CompositorClientType::Wayland
                    || stop_target.window_id != target.window_id
                    || stop_target.pid != target.pid
                    || !target.matches_wm_class(stop_target)
                {
                    return WaylandTargetAuthorization::RejectedMissingIdentity {
                        reason: format!(
                            "target identity does not match stop target (expected: {}, actual: {})",
                            stop_target.summary(),
                            target.summary()
                        ),
                    };
                }

                // Stop target itself must match Telegram Desktop WM identity
                let st_inst = stop_target
                    .wm_class
                    .as_ref()
                    .map(|(i, _)| i.as_str())
                    .unwrap_or("");
                let st_cls = stop_target
                    .wm_class
                    .as_ref()
                    .map(|(_, c)| c.as_str())
                    .unwrap_or("");
                if !is_telegram_desktop_wm_class(st_inst, st_cls) {
                    return WaylandTargetAuthorization::RejectedMissingIdentity {
                        reason:
                            "stop target does not match Telegram Desktop WM policy (fail-closed)"
                                .into(),
                    };
                }

                // Fallback requires resolver for same-UID check
                let resolver = match resolver {
                    Some(r) => r,
                    None => {
                        return WaylandTargetAuthorization::RejectedMissingIdentity {
                            reason: "resolver required for same-UID check during fallback authorization (fail-closed)".into(),
                        };
                    }
                };

                let proc_uid = match resolver.get_proc_uid(pid) {
                    Ok(u) => u,
                    Err(e) => {
                        return WaylandTargetAuthorization::RejectedMissingIdentity {
                            reason: format!("cannot determine target process uid: {e}"),
                        };
                    }
                };

                let daemon_uid = match resolver.get_daemon_uid() {
                    Ok(u) => u,
                    Err(e) => {
                        return WaylandTargetAuthorization::RejectedMissingIdentity {
                            reason: format!("cannot determine daemon uid: {e}"),
                        };
                    }
                };

                if proc_uid != daemon_uid {
                    return WaylandTargetAuthorization::RejectedUnauthorizedFamily {
                        reason: format!(
                            "target process uid {proc_uid} does not match daemon uid {daemon_uid} (fail-closed)"
                        ),
                    };
                }

                // All structural predicates passed!
                log_wayland_permission_denied_structural_fallback_pass(
                    target.window_id,
                    pid,
                    &target.wm_class_string(),
                );

                return WaylandTargetAuthorization::Authorized {
                    family: WaylandTargetFamily::TelegramDesktop,
                    executable: None,
                    kind: WaylandAuthorizationKind::StructuralFallback,
                };
            }
            Some(err_kind) => {
                return WaylandTargetAuthorization::RejectedMissingIdentity {
                    reason: format!(
                        "Telegram Desktop executable resolution error '{}' is not eligible for fallback (fail-closed)",
                        err_kind.as_str()
                    ),
                };
            }
            None => {
                return WaylandTargetAuthorization::RejectedMissingIdentity {
                    reason: "Telegram Desktop missing executable path without typed PermissionDenied (fail-closed)".into(),
                };
            }
        }
    }

    // 4. Unproven Chrome / Chromium / PWA guard: strictly fail-closed
    if contains_any_case_insensitive(exe, CHROME_CHROMIUM_IDENTIFIERS)
        || contains_any_case_insensitive(wm_class_inst, CHROME_CHROMIUM_IDENTIFIERS)
        || contains_any_case_insensitive(wm_class_cls, CHROME_CHROMIUM_IDENTIFIERS)
        || wm_class_inst.starts_with("chrome-")
        || wm_class_cls.starts_with("chrome-")
        || wm_class_inst.starts_with("crx_")
        || wm_class_cls.starts_with("crx_")
    {
        return WaylandTargetAuthorization::RejectedChrome {
            reason: "Chrome/Chromium/PWA target not authorized (fail-closed)".into(),
        };
    }

    // 3. VS Code / Electron: only proven family
    let is_vscode = contains_any_case_insensitive(exe, VSCODE_ELECTRON_IDENTIFIERS)
        || contains_any_case_insensitive(wm_class_inst, VSCODE_ELECTRON_IDENTIFIERS)
        || contains_any_case_insensitive(wm_class_cls, VSCODE_ELECTRON_IDENTIFIERS);

    if is_vscode {
        return WaylandTargetAuthorization::Authorized {
            family: WaylandTargetFamily::ElectronVsCode,
            executable: target.executable.clone(),
            kind: WaylandAuthorizationKind::ExactExecutable,
        };
    }

    // Any other Electron outside proven VS Code: fail-closed
    if contains_any_case_insensitive(exe, &["electron"])
        || contains_any_case_insensitive(wm_class_inst, &["electron"])
        || contains_any_case_insensitive(wm_class_cls, &["electron"])
    {
        return WaylandTargetAuthorization::RejectedUnauthorizedFamily {
            reason:
                "Electron application outside proven VS Code family is unsupported (fail-closed)"
                    .into(),
        };
    }

    // 4. VTE Terminal
    if contains_any_case_insensitive(exe, VTE_TERMINAL_IDENTIFIERS)
        || contains_any_case_insensitive(wm_class_inst, VTE_TERMINAL_IDENTIFIERS)
        || contains_any_case_insensitive(wm_class_cls, VTE_TERMINAL_IDENTIFIERS)
    {
        return WaylandTargetAuthorization::Authorized {
            family: WaylandTargetFamily::VteTerminal,
            executable: target.executable.clone(),
            kind: WaylandAuthorizationKind::ExactExecutable,
        };
    }

    // 5. Qt6
    if contains_any_case_insensitive(exe, QT6_IDENTIFIERS)
        || contains_any_case_insensitive(wm_class_inst, QT6_IDENTIFIERS)
        || contains_any_case_insensitive(wm_class_cls, QT6_IDENTIFIERS)
    {
        return WaylandTargetAuthorization::Authorized {
            family: WaylandTargetFamily::Qt6,
            executable: target.executable.clone(),
            kind: WaylandAuthorizationKind::ExactExecutable,
        };
    }

    // 6. GTK4
    if contains_any_case_insensitive(exe, GTK4_IDENTIFIERS)
        || contains_any_case_insensitive(wm_class_inst, GTK4_IDENTIFIERS)
        || contains_any_case_insensitive(wm_class_cls, GTK4_IDENTIFIERS)
    {
        return WaylandTargetAuthorization::Authorized {
            family: WaylandTargetFamily::Gtk4,
            executable: target.executable.clone(),
            kind: WaylandAuthorizationKind::ExactExecutable,
        };
    }

    // No match
    WaylandTargetAuthorization::RejectedUnauthorizedFamily {
        reason: format!(
            "target family not authorized for native Wayland delivery ({})",
            target.summary()
        ),
    }
}

pub fn authorize_wayland_target_with_policy(
    target: &WaylandTargetIdentity,
    policy: &PromptDeskPwaIdentityPolicy,
) -> WaylandTargetAuthorization {
    authorize_wayland_target_with_fallback::<RealProcExeResolver>(target, policy, None, None)
}

pub fn authorize_wayland_target(target: &WaylandTargetIdentity) -> WaylandTargetAuthorization {
    authorize_wayland_target_with_policy(target, &PromptDeskPwaIdentityPolicy::default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::x11::target::MockProcExeResolver;
    use std::path::PathBuf;

    #[test]
    fn parse_focus_identity_string() {
        let resolver = MockProcExeResolver::new(vec![Ok(PathBuf::from("/usr/bin/ptyxis"))]);
        let raw = "wm_class=org.gnome.Ptyxis pid=12345 id=999";
        let target = WaylandTargetIdentity::parse(raw, &resolver).expect("should parse");
        assert_eq!(target.window_id, Some(999));
        assert_eq!(target.pid, Some(12345));
        assert_eq!(
            target.wm_class,
            Some(("org.gnome.Ptyxis".into(), "org.gnome.Ptyxis".into()))
        );
        assert_eq!(target.executable.as_deref(), Some("/usr/bin/ptyxis"));
        assert!(target.resolution_error.is_none());
    }

    #[test]
    fn parse_rejects_empty_or_error() {
        let resolver = MockProcExeResolver::new(vec![]);
        assert!(WaylandTargetIdentity::parse("", &resolver).is_none());
        assert!(WaylandTargetIdentity::parse("no_focus_window", &resolver).is_none());
        assert!(WaylandTargetIdentity::parse("focus_error=something", &resolver).is_none());
    }

    #[test]
    fn authorize_rejects_unproven_chromium_and_other_pwa() {
        let unproven_targets = vec![
            WaylandTargetIdentity::new(
                Some(2),
                Some(101),
                Some(("chromium".into(), "Chromium".into())),
                Some("/usr/bin/chromium".into()),
                None,
            ),
            WaylandTargetIdentity::new(
                Some(3),
                Some(102),
                Some(("app".into(), "app".into())),
                Some("/usr/lib/chromium-browser/chrome".into()),
                None,
            ),
        ];

        for t in unproven_targets {
            let auth = authorize_wayland_target(&t);
            assert!(matches!(
                auth,
                WaylandTargetAuthorization::RejectedChrome { .. }
            ));
            assert!(!auth.is_authorized());
        }
    }

    #[test]
    fn authorize_google_chrome_and_chatgpt_pwa_allowed() {
        let ordinary_chrome = WaylandTargetIdentity::new(
            Some(1),
            Some(100),
            Some(("google-chrome".into(), "Google-chrome".into())),
            Some("/opt/google/chrome/chrome".into()),
            None,
        );
        let auth = authorize_wayland_target(&ordinary_chrome);
        assert!(auth.is_authorized());
        assert_eq!(
            auth,
            WaylandTargetAuthorization::Authorized {
                family: WaylandTargetFamily::GoogleChrome,
                executable: Some("/opt/google/chrome/chrome".into()),
                kind: WaylandAuthorizationKind::ExactExecutable,
            }
        );

        let chatgpt_pwa = WaylandTargetIdentity::new(
            Some(2),
            Some(101),
            Some((
                "chrome-cadlkienfkclaiaibeoongdcgmdikeeg-Default".into(),
                "Google-chrome".into(),
            )),
            Some("/opt/google/chrome/chrome".into()),
            None,
        );
        let auth = authorize_wayland_target(&chatgpt_pwa);
        assert!(auth.is_authorized());
        assert_eq!(
            auth,
            WaylandTargetAuthorization::Authorized {
                family: WaylandTargetFamily::GoogleChrome,
                executable: Some("/opt/google/chrome/chrome".into()),
                kind: WaylandAuthorizationKind::ExactExecutable,
            }
        );
    }

    #[test]
    fn authorize_vscode_electron_family_passed() {
        let vscode = WaylandTargetIdentity::new(
            Some(1),
            Some(200),
            Some(("code".into(), "Code".into())),
            Some("/usr/share/code/code".into()),
            None,
        );
        let auth = authorize_wayland_target(&vscode);
        assert!(matches!(
            auth,
            WaylandTargetAuthorization::Authorized {
                family: WaylandTargetFamily::ElectronVsCode,
                ..
            }
        ));
        assert!(auth.is_authorized());
    }

    #[test]
    fn authorize_unproven_electron_rejected() {
        let unproven = WaylandTargetIdentity::new(
            Some(1),
            Some(201),
            Some(("random-app".into(), "Electron".into())),
            Some("/opt/random-app/electron".into()),
            None,
        );
        let auth = authorize_wayland_target(&unproven);
        assert!(matches!(
            auth,
            WaylandTargetAuthorization::RejectedUnauthorizedFamily { .. }
        ));
        assert!(!auth.is_authorized());
    }

    #[test]
    fn authorize_supported_families() {
        let vte = WaylandTargetIdentity::new(
            Some(1),
            Some(301),
            Some(("ptyxis".into(), "Ptyxis".into())),
            Some("/usr/bin/ptyxis".into()),
            None,
        );
        assert!(matches!(
            authorize_wayland_target(&vte),
            WaylandTargetAuthorization::Authorized {
                family: WaylandTargetFamily::VteTerminal,
                ..
            }
        ));

        let qt6 = WaylandTargetIdentity::new(
            Some(2),
            Some(302),
            Some(("keditbookmarks".into(), "keditbookmarks".into())),
            Some("/usr/bin/keditbookmarks".into()),
            None,
        );
        assert!(matches!(
            authorize_wayland_target(&qt6),
            WaylandTargetAuthorization::Authorized {
                family: WaylandTargetFamily::Qt6,
                ..
            }
        ));

        let gtk4 = WaylandTargetIdentity::new(
            Some(3),
            Some(303),
            Some(("gnome-text-editor".into(), "gnome-text-editor".into())),
            Some("/usr/bin/gnome-text-editor".into()),
            None,
        );
        assert!(matches!(
            authorize_wayland_target(&gtk4),
            WaylandTargetAuthorization::Authorized {
                family: WaylandTargetFamily::Gtk4,
                ..
            }
        ));
    }

    #[test]
    fn test_compositor_client_type_parsing() {
        assert_eq!(
            CompositorClientType::parse("WAYLAND"),
            CompositorClientType::Wayland
        );
        assert_eq!(
            CompositorClientType::parse("wayland"),
            CompositorClientType::Wayland
        );
        assert_eq!(
            CompositorClientType::parse("X11"),
            CompositorClientType::X11
        );
        assert_eq!(
            CompositorClientType::parse("x11"),
            CompositorClientType::X11
        );
        assert_eq!(
            CompositorClientType::parse("UNKNOWN"),
            CompositorClientType::Unknown
        );
        assert_eq!(
            CompositorClientType::parse("random"),
            CompositorClientType::Unknown
        );
    }

    #[test]
    fn test_wayland_target_client_type_mismatch_fails() {
        let t1 = WaylandTargetIdentity::with_client_type(
            CompositorClientType::Wayland,
            Some(1),
            Some(100),
            Some(("app".into(), "app".into())),
            None,
            None,
        );
        let t2 = WaylandTargetIdentity::with_client_type(
            CompositorClientType::X11,
            Some(1),
            Some(100),
            Some(("app".into(), "app".into())),
            None,
            None,
        );
        assert!(!t1.matches_target(&t2));
    }

    #[test]
    fn test_authorize_rejects_non_wayland_client_types() {
        let x11_target = WaylandTargetIdentity::with_client_type(
            CompositorClientType::X11,
            Some(1),
            Some(303),
            Some(("gnome-text-editor".into(), "gnome-text-editor".into())),
            Some("/usr/bin/gnome-text-editor".into()),
            None,
        );
        assert!(matches!(
            authorize_wayland_target(&x11_target),
            WaylandTargetAuthorization::RejectedUnauthorizedFamily { .. }
        ));

        let unknown_target = WaylandTargetIdentity::with_client_type(
            CompositorClientType::Unknown,
            Some(1),
            Some(303),
            Some(("gnome-text-editor".into(), "gnome-text-editor".into())),
            Some("/usr/bin/gnome-text-editor".into()),
            None,
        );
        assert!(matches!(
            authorize_wayland_target(&unknown_target),
            WaylandTargetAuthorization::RejectedUnauthorizedFamily { .. }
        ));
    }

    #[test]
    fn test_prompt_desk_pwa_exact_identity_authorized() {
        let pwa_target = WaylandTargetIdentity::new(
            Some(1001),
            Some(792010),
            Some((
                "chrome-kobogfojfilpngocondjkpolfohghokk-Default".into(),
                "Google-chrome".into(),
            )),
            Some("/opt/google/chrome/chrome".into()),
            None,
        );

        let auth = authorize_wayland_target(&pwa_target);
        assert!(auth.is_authorized());
        assert_eq!(
            auth,
            WaylandTargetAuthorization::Authorized {
                family: WaylandTargetFamily::PromptDeskPwa,
                executable: Some("/opt/google/chrome/chrome".into()),
                kind: WaylandAuthorizationKind::ExactExecutable,
            }
        );
        assert!(pwa_target.is_prompt_desk_pwa());
    }

    #[test]
    fn test_generic_chrome_and_arbitrary_chrome_pwa_allowed() {
        // Generic browser tab
        let generic_chrome = WaylandTargetIdentity::new(
            Some(1002),
            Some(792010),
            Some(("google-chrome".into(), "Google-chrome".into())),
            Some("/opt/google/chrome/chrome".into()),
            None,
        );
        let auth = authorize_wayland_target(&generic_chrome);
        assert!(auth.is_authorized());
        assert_eq!(
            auth,
            WaylandTargetAuthorization::Authorized {
                family: WaylandTargetFamily::GoogleChrome,
                executable: Some("/opt/google/chrome/chrome".into()),
                kind: WaylandAuthorizationKind::ExactExecutable,
            }
        );
        assert!(generic_chrome.is_ordinary_google_chrome());
        assert!(generic_chrome.is_google_chrome_family());

        // ChatGPT PWA
        let chatgpt_pwa = WaylandTargetIdentity::new(
            Some(1005),
            Some(792010),
            Some((
                "chrome-cadlkienfkclaiaibeoongdcgmdikeeg-Default".into(),
                "Google-chrome".into(),
            )),
            Some("/opt/google/chrome/chrome".into()),
            None,
        );
        let auth = authorize_wayland_target(&chatgpt_pwa);
        assert!(auth.is_authorized());
        assert_eq!(
            auth,
            WaylandTargetAuthorization::Authorized {
                family: WaylandTargetFamily::GoogleChrome,
                executable: Some("/opt/google/chrome/chrome".into()),
                kind: WaylandAuthorizationKind::ExactExecutable,
            }
        );
        assert!(chatgpt_pwa.is_google_chrome_family());
        assert!(!chatgpt_pwa.is_ordinary_google_chrome());

        // A different PWA app id is still generic Google Chrome family.
        let other_pwa = WaylandTargetIdentity::new(
            Some(1003),
            Some(792010),
            Some((
                "chrome-otherappid12345678901234567890-Default".into(),
                "Google-chrome".into(),
            )),
            Some("/opt/google/chrome/chrome".into()),
            None,
        );
        let auth = authorize_wayland_target(&other_pwa);
        assert!(auth.is_authorized());
        assert!(matches!(
            auth,
            WaylandTargetAuthorization::Authorized {
                family: WaylandTargetFamily::GoogleChrome,
                kind: WaylandAuthorizationKind::ExactExecutable,
                ..
            }
        ));
        assert!(other_pwa.is_google_chrome_family());
        assert!(!other_pwa.is_ordinary_google_chrome());

        // A near-miss Prompt Desk prefix is not its special case, but remains
        // valid as a generic Chrome PWA identity.
        let tampered_pwa = WaylandTargetIdentity::new(
            Some(1004),
            Some(792010),
            Some((
                "chrome-kobogfojfilpngocondjkpolfohghokkextra".into(),
                "Google-chrome".into(),
            )),
            Some("/opt/google/chrome/chrome".into()),
            None,
        );
        let auth = authorize_wayland_target(&tampered_pwa);
        assert!(auth.is_authorized());
        assert!(matches!(
            auth,
            WaylandTargetAuthorization::Authorized {
                family: WaylandTargetFamily::GoogleChrome,
                kind: WaylandAuthorizationKind::ExactExecutable,
                ..
            }
        ));
    }

    #[test]
    fn test_prompt_desk_pwa_missing_identity_rejected() {
        // Missing window_id
        let no_win = WaylandTargetIdentity::new(
            None,
            Some(792010),
            Some((
                "chrome-kobogfojfilpngocondjkpolfohghokk-Default".into(),
                "Google-chrome".into(),
            )),
            Some("/opt/google/chrome/chrome".into()),
            None,
        );
        assert!(matches!(
            authorize_wayland_target(&no_win),
            WaylandTargetAuthorization::RejectedMissingIdentity { .. }
        ));

        // Window id 0
        let zero_win = WaylandTargetIdentity::new(
            Some(0),
            Some(792010),
            Some((
                "chrome-kobogfojfilpngocondjkpolfohghokk-Default".into(),
                "Google-chrome".into(),
            )),
            Some("/opt/google/chrome/chrome".into()),
            None,
        );
        assert!(matches!(
            authorize_wayland_target(&zero_win),
            WaylandTargetAuthorization::RejectedMissingIdentity { .. }
        ));

        // Missing PID
        let no_pid = WaylandTargetIdentity::new(
            Some(1001),
            None,
            Some((
                "chrome-kobogfojfilpngocondjkpolfohghokk-Default".into(),
                "Google-chrome".into(),
            )),
            Some("/opt/google/chrome/chrome".into()),
            None,
        );
        assert!(matches!(
            authorize_wayland_target(&no_pid),
            WaylandTargetAuthorization::RejectedMissingIdentity { .. }
        ));

        // Missing executable
        let no_exe = WaylandTargetIdentity::new(
            Some(1001),
            Some(792010),
            Some((
                "chrome-kobogfojfilpngocondjkpolfohghokk-Default".into(),
                "Google-chrome".into(),
            )),
            None,
            None,
        );
        assert!(matches!(
            authorize_wayland_target(&no_exe),
            WaylandTargetAuthorization::RejectedMissingIdentity { .. }
        ));

        // Resolution error
        let res_err = WaylandTargetIdentity::new(
            Some(1001),
            Some(792010),
            Some((
                "chrome-kobogfojfilpngocondjkpolfohghokk-Default".into(),
                "Google-chrome".into(),
            )),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );
        assert!(matches!(
            authorize_wayland_target(&res_err),
            WaylandTargetAuthorization::RejectedMissingIdentity { .. }
        ));

        // Spoofed executable
        let spoofed = WaylandTargetIdentity::new(
            Some(1001),
            Some(792010),
            Some((
                "chrome-kobogfojfilpngocondjkpolfohghokk-Default".into(),
                "Google-chrome".into(),
            )),
            Some("/usr/bin/bash".into()),
            None,
        );
        assert!(matches!(
            authorize_wayland_target(&spoofed),
            WaylandTargetAuthorization::RejectedUnauthorizedFamily { .. }
        ));
    }

    #[test]
    fn test_matches_target_requires_strict_identity() {
        let base = WaylandTargetIdentity::new(
            Some(1001),
            Some(792010),
            Some((
                "chrome-kobogfojfilpngocondjkpolfohghokk-Default".into(),
                "Google-chrome".into(),
            )),
            Some("/opt/google/chrome/chrome".into()),
            None,
        );

        let identical = base.clone();
        assert!(base.matches_target(&identical));

        // Wrong window id
        let diff_win = WaylandTargetIdentity::new(
            Some(1002),
            Some(792010),
            Some((
                "chrome-kobogfojfilpngocondjkpolfohghokk-Default".into(),
                "Google-chrome".into(),
            )),
            Some("/opt/google/chrome/chrome".into()),
            None,
        );
        assert!(!base.matches_target(&diff_win));

        // Wrong PID
        let diff_pid = WaylandTargetIdentity::new(
            Some(1001),
            Some(99999),
            Some((
                "chrome-kobogfojfilpngocondjkpolfohghokk-Default".into(),
                "Google-chrome".into(),
            )),
            Some("/opt/google/chrome/chrome".into()),
            None,
        );
        assert!(!base.matches_target(&diff_pid));

        // Wrong class
        let diff_class = WaylandTargetIdentity::new(
            Some(1001),
            Some(792010),
            Some(("google-chrome".into(), "Google-chrome".into())),
            Some("/opt/google/chrome/chrome".into()),
            None,
        );
        assert!(!base.matches_target(&diff_class));

        // Missing window id on either side
        let no_win = WaylandTargetIdentity::new(
            None,
            Some(792010),
            Some((
                "chrome-kobogfojfilpngocondjkpolfohghokk-Default".into(),
                "Google-chrome".into(),
            )),
            Some("/opt/google/chrome/chrome".into()),
            None,
        );
        assert!(!base.matches_target(&no_win));
        assert!(!no_win.matches_target(&no_win));
    }

    #[test]
    fn test_regression_readable_exact_executable_authorized_normally() {
        let policy = PromptDeskPwaIdentityPolicy::default();
        let pwa_target = WaylandTargetIdentity::new(
            Some(1001),
            Some(792010),
            Some((
                "chrome-kobogfojfilpngocondjkpolfohghokk-Default".into(),
                "Google-chrome".into(),
            )),
            Some("/opt/google/chrome/chrome".into()),
            None,
        );

        let resolver = MockProcExeResolver::new(vec![]);
        let auth = authorize_wayland_target_with_fallback(
            &pwa_target,
            &policy,
            Some(&pwa_target),
            Some(&resolver),
        );
        assert!(auth.is_authorized());
        assert!(auth.is_exact_executable());
        assert!(!auth.is_structural_fallback());
        assert_eq!(
            auth,
            WaylandTargetAuthorization::Authorized {
                family: WaylandTargetFamily::PromptDeskPwa,
                executable: Some("/opt/google/chrome/chrome".into()),
                kind: WaylandAuthorizationKind::ExactExecutable,
            }
        );
    }

    #[test]
    fn test_regression_readable_wrong_executable_rejected_even_with_matching_structural_fields() {
        let policy = PromptDeskPwaIdentityPolicy::default();
        let wrong_exe_target = WaylandTargetIdentity::new(
            Some(1001),
            Some(792010),
            Some((
                "chrome-kobogfojfilpngocondjkpolfohghokk-Default".into(),
                "Google-chrome".into(),
            )),
            Some("/usr/bin/python3".into()),
            None,
        );

        let resolver = MockProcExeResolver::new(vec![]);
        let auth = authorize_wayland_target_with_fallback(
            &wrong_exe_target,
            &policy,
            Some(&wrong_exe_target),
            Some(&resolver),
        );
        assert!(!auth.is_authorized());
        assert!(matches!(
            auth,
            WaylandTargetAuthorization::RejectedUnauthorizedFamily { .. }
        ));
    }

    #[test]
    fn test_regression_permission_denied_exact_pwa_same_uid_authorized_fallback() {
        let policy = PromptDeskPwaIdentityPolicy::default();
        let fallback_target = WaylandTargetIdentity::new(
            Some(1001),
            Some(792010),
            Some((
                "chrome-kobogfojfilpngocondjkpolfohghokk-Default".into(),
                "Google-chrome".into(),
            )),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );

        let resolver = MockProcExeResolver::with_uids(vec![], Ok(1000), Ok(1000));
        let auth = authorize_wayland_target_with_fallback(
            &fallback_target,
            &policy,
            Some(&fallback_target),
            Some(&resolver),
        );
        assert!(auth.is_authorized());
        assert!(!auth.is_exact_executable());
        assert!(auth.is_structural_fallback());
        assert_eq!(
            auth,
            WaylandTargetAuthorization::Authorized {
                family: WaylandTargetFamily::PromptDeskPwa,
                executable: None,
                kind: WaylandAuthorizationKind::StructuralFallback,
            }
        );
    }

    #[test]
    fn test_permission_denied_generic_chrome_and_chatgpt_pwa_authorized_fallback() {
        let policy = PromptDeskPwaIdentityPolicy::default();
        let resolver = MockProcExeResolver::with_uids(vec![], Ok(1000), Ok(1000));

        // Ordinary Google Chrome with PermissionDenied and same UID -> authorized fallback
        let chrome_target = WaylandTargetIdentity::new(
            Some(1002),
            Some(792010),
            Some(("google-chrome".into(), "Google-chrome".into())),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );

        let auth = authorize_wayland_target_with_fallback(
            &chrome_target,
            &policy,
            Some(&chrome_target),
            Some(&resolver),
        );
        assert!(auth.is_authorized());
        assert!(!auth.is_exact_executable());
        assert!(auth.is_structural_fallback());
        assert_eq!(
            auth,
            WaylandTargetAuthorization::Authorized {
                family: WaylandTargetFamily::GoogleChrome,
                executable: None,
                kind: WaylandAuthorizationKind::StructuralFallback,
            }
        );

        // ChatGPT PWA with PermissionDenied and same UID -> authorized fallback
        let chatgpt_target = WaylandTargetIdentity::new(
            Some(1005),
            Some(792010),
            Some((
                "chrome-cadlkienfkclaiaibeoongdcgmdikeeg-Default".into(),
                "Google-chrome".into(),
            )),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );

        let auth = authorize_wayland_target_with_fallback(
            &chatgpt_target,
            &policy,
            Some(&chatgpt_target),
            Some(&resolver),
        );
        assert!(auth.is_authorized());
        assert!(!auth.is_exact_executable());
        assert!(auth.is_structural_fallback());
        assert_eq!(
            auth,
            WaylandTargetAuthorization::Authorized {
                family: WaylandTargetFamily::GoogleChrome,
                executable: None,
                kind: WaylandAuthorizationKind::StructuralFallback,
            }
        );

        // Ordinary Chrome with different UID -> rejected
        let diff_uid_resolver = MockProcExeResolver::with_uids(vec![], Ok(1001), Ok(1000));
        let auth_diff_uid = authorize_wayland_target_with_fallback(
            &chrome_target,
            &policy,
            Some(&chrome_target),
            Some(&diff_uid_resolver),
        );
        assert!(!auth_diff_uid.is_authorized());
        assert!(matches!(
            auth_diff_uid,
            WaylandTargetAuthorization::RejectedUnauthorizedFamily { .. }
        ));
    }

    #[test]
    fn test_regression_structural_predicates_failures_rejected() {
        let policy = PromptDeskPwaIdentityPolicy::default();
        let resolver = MockProcExeResolver::with_uids(vec![], Ok(1000), Ok(1000));

        // 5a. Different PWA app id is valid for generic Chrome fallback.
        let wrong_app_id = WaylandTargetIdentity::new(
            Some(1001),
            Some(792010),
            Some((
                "chrome-differentappid123456789012345678-Default".into(),
                "Google-chrome".into(),
            )),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );
        let auth = authorize_wayland_target_with_fallback(
            &wrong_app_id,
            &policy,
            Some(&wrong_app_id),
            Some(&resolver),
        );
        assert!(auth.is_authorized());
        assert!(matches!(
            auth,
            WaylandTargetAuthorization::Authorized {
                family: WaylandTargetFamily::GoogleChrome,
                kind: WaylandAuthorizationKind::StructuralFallback,
                ..
            }
        ));

        // 5b. Wrong Chrome family (e.g. firefox class with PWA prefix)
        let wrong_family = WaylandTargetIdentity::new(
            Some(1001),
            Some(792010),
            Some((
                "chrome-kobogfojfilpngocondjkpolfohghokk-Default".into(),
                "firefox".into(),
            )),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );
        let auth = authorize_wayland_target_with_fallback(
            &wrong_family,
            &policy,
            Some(&wrong_family),
            Some(&resolver),
        );
        assert!(!auth.is_authorized());
        assert!(matches!(
            auth,
            WaylandTargetAuthorization::RejectedUnauthorizedFamily { .. }
        ));

        // 5c. Wrong WM identity (completely arbitrary)
        let wrong_wm = WaylandTargetIdentity::new(
            Some(1001),
            Some(792010),
            Some(("unsupported-app".into(), "unsupported-app".into())),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );
        let auth = authorize_wayland_target_with_fallback(
            &wrong_wm,
            &policy,
            Some(&wrong_wm),
            Some(&resolver),
        );
        assert!(!auth.is_authorized());
        assert!(matches!(
            auth,
            WaylandTargetAuthorization::RejectedUnauthorizedFamily { .. }
        ));

        // 5d. Missing PID
        let missing_pid = WaylandTargetIdentity::new(
            Some(1001),
            None,
            Some((
                "chrome-kobogfojfilpngocondjkpolfohghokk-Default".into(),
                "Google-chrome".into(),
            )),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );
        let auth = authorize_wayland_target_with_fallback(
            &missing_pid,
            &policy,
            Some(&missing_pid),
            Some(&resolver),
        );
        assert!(!auth.is_authorized());
        assert!(matches!(
            auth,
            WaylandTargetAuthorization::RejectedMissingIdentity { .. }
        ));

        // 5e. Different UID
        let diff_uid_resolver = MockProcExeResolver::with_uids(vec![], Ok(1001), Ok(1000));
        let valid_target = WaylandTargetIdentity::new(
            Some(1001),
            Some(792010),
            Some((
                "chrome-kobogfojfilpngocondjkpolfohghokk-Default".into(),
                "Google-chrome".into(),
            )),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );
        let auth = authorize_wayland_target_with_fallback(
            &valid_target,
            &policy,
            Some(&valid_target),
            Some(&diff_uid_resolver),
        );
        assert!(!auth.is_authorized());
        assert!(matches!(
            auth,
            WaylandTargetAuthorization::RejectedUnauthorizedFamily { .. }
        ));

        // 5f. Unknown / X11 client type
        let x11_target = WaylandTargetIdentity::with_client_type(
            CompositorClientType::X11,
            Some(1001),
            Some(792010),
            Some((
                "chrome-kobogfojfilpngocondjkpolfohghokk-Default".into(),
                "Google-chrome".into(),
            )),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );
        let auth = authorize_wayland_target_with_fallback(
            &x11_target,
            &policy,
            Some(&x11_target),
            Some(&resolver),
        );
        assert!(!auth.is_authorized());
        assert!(matches!(
            auth,
            WaylandTargetAuthorization::RejectedUnauthorizedFamily { .. }
        ));

        // 5g. Missing stop target (expected_target: None)
        let auth =
            authorize_wayland_target_with_fallback(&valid_target, &policy, None, Some(&resolver));
        assert!(!auth.is_authorized());
        assert!(matches!(
            auth,
            WaylandTargetAuthorization::RejectedMissingIdentity { .. }
        ));

        // 5h. Mismatched stop target (different window id)
        let mismatched_stop = WaylandTargetIdentity::new(
            Some(9999),
            Some(792010),
            Some((
                "chrome-kobogfojfilpngocondjkpolfohghokk-Default".into(),
                "Google-chrome".into(),
            )),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );
        let auth = authorize_wayland_target_with_fallback(
            &valid_target,
            &policy,
            Some(&mismatched_stop),
            Some(&resolver),
        );
        assert!(!auth.is_authorized());
        assert!(matches!(
            auth,
            WaylandTargetAuthorization::RejectedMissingIdentity { .. }
        ));
    }

    #[test]
    fn test_regression_not_found_and_generic_io_error_no_fallback() {
        let policy = PromptDeskPwaIdentityPolicy::default();
        let resolver = MockProcExeResolver::with_uids(vec![], Ok(1000), Ok(1000));

        // 6a. ProcessDisappeared (e.g. from NotFound)
        let not_found_target = WaylandTargetIdentity::new(
            Some(1001),
            Some(792010),
            Some((
                "chrome-kobogfojfilpngocondjkpolfohghokk-Default".into(),
                "Google-chrome".into(),
            )),
            None,
            Some(ExecutableResolutionErrorKind::ProcessDisappeared),
        );
        let auth = authorize_wayland_target_with_fallback(
            &not_found_target,
            &policy,
            Some(&not_found_target),
            Some(&resolver),
        );
        assert!(!auth.is_authorized());
        assert!(matches!(
            auth,
            WaylandTargetAuthorization::RejectedMissingIdentity { .. }
        ));

        // 6b. TransientSymlinkUnavailable (generic I/O error)
        let io_error_target = WaylandTargetIdentity::new(
            Some(1001),
            Some(792010),
            Some((
                "chrome-kobogfojfilpngocondjkpolfohghokk-Default".into(),
                "Google-chrome".into(),
            )),
            None,
            Some(ExecutableResolutionErrorKind::TransientSymlinkUnavailable),
        );
        let auth = authorize_wayland_target_with_fallback(
            &io_error_target,
            &policy,
            Some(&io_error_target),
            Some(&resolver),
        );
        assert!(!auth.is_authorized());
        assert!(matches!(
            auth,
            WaylandTargetAuthorization::RejectedMissingIdentity { .. }
        ));
    }

    #[test]
    fn test_permission_denied_diagnostic_privacy_contract() {
        let diag = format_wayland_permission_denied_structural_fallback_diagnostic(
            Some(1001),
            792010,
            "\"chrome-kobogfojfilpngocondjkpolfohghokk-Default\", \"Google-chrome\"",
        );
        assert!(diag.contains("permission_denied_structural_fallback PASS"));
        assert!(diag.contains("window_id=Some(1001)"));
        assert!(diag.contains("pid=792010"));
        assert!(diag.contains(
            "wm_class=[\"chrome-kobogfojfilpngocondjkpolfohghokk-Default\", \"Google-chrome\"]"
        ));

        // Privacy invariants: strictly structural, no secrets, no audio, no payload
        assert!(!diag.contains("payload"));
        assert!(!diag.contains("transcript"));
        assert!(!diag.contains("audio"));
        assert!(!diag.contains("clipboard"));
        assert!(!diag.contains("token"));
        assert!(!diag.contains("secret"));
    }

    #[test]
    fn test_target_desktop_exact_executable_authorized() {
        let codex_target = WaylandTargetIdentity::new(
            Some(1001),
            Some(12345),
            Some(("chatgpt".into(), "chatgpt".into())),
            Some("/usr/lib/example-desktop/ExampleDesktop".into()),
            None,
        );
        let auth = authorize_wayland_target(&codex_target);
        assert!(auth.is_authorized());
        assert!(auth.is_exact_executable());
        assert!(!auth.is_structural_fallback());
        assert_eq!(
            auth,
            WaylandTargetAuthorization::Authorized {
                family: WaylandTargetFamily::CodexDesktop,
                executable: Some("/usr/lib/example-desktop/ExampleDesktop".into()),
                kind: WaylandAuthorizationKind::ExactExecutable,
            }
        );
        assert_eq!(
            auth.authorization_kind(),
            Some(WaylandAuthorizationKind::ExactExecutable)
        );
        assert!(codex_target.is_codex_desktop());

        // Readable wrong executable with chatgpt WM class -> fail closed!
        let wrong_exe = WaylandTargetIdentity::new(
            Some(1001),
            Some(12345),
            Some(("chatgpt".into(), "chatgpt".into())),
            Some("/usr/bin/chatgpt".into()),
            None,
        );
        let auth_wrong = authorize_wayland_target(&wrong_exe);
        assert!(!auth_wrong.is_authorized());
        assert!(matches!(
            auth_wrong,
            WaylandTargetAuthorization::RejectedUnauthorizedFamily { .. }
        ));
    }

    #[test]
    fn test_target_desktop_permission_denied_structural_fallback_authorized() {
        let policy = PromptDeskPwaIdentityPolicy::default();
        let resolver = MockProcExeResolver::with_uids(vec![], Ok(1000), Ok(1000));
        let codex_fallback_target = WaylandTargetIdentity::new(
            Some(1001),
            Some(12345),
            Some(("chatgpt".into(), "chatgpt".into())),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );
        let auth = authorize_wayland_target_with_fallback(
            &codex_fallback_target,
            &policy,
            Some(&codex_fallback_target),
            Some(&resolver),
        );
        assert!(auth.is_authorized());
        assert!(!auth.is_exact_executable());
        assert!(auth.is_structural_fallback());
        assert_eq!(
            auth,
            WaylandTargetAuthorization::Authorized {
                family: WaylandTargetFamily::CodexDesktop,
                executable: None,
                kind: WaylandAuthorizationKind::StructuralFallback,
            }
        );
        assert_eq!(
            auth.authorization_kind(),
            Some(WaylandAuthorizationKind::StructuralFallback)
        );
    }

    #[test]
    fn test_target_desktop_permission_denied_predicate_mismatches_fail_closed() {
        let policy = PromptDeskPwaIdentityPolicy::default();
        let resolver = MockProcExeResolver::with_uids(vec![], Ok(1000), Ok(1000));
        let valid_target = WaylandTargetIdentity::new(
            Some(1001),
            Some(12345),
            Some(("chatgpt".into(), "chatgpt".into())),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );

        // a) WM identity mismatch
        let mismatch_wm1 = WaylandTargetIdentity::new(
            Some(1001),
            Some(12345),
            Some(("chatgpt".into(), "other".into())),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );
        let auth = authorize_wayland_target_with_fallback(
            &mismatch_wm1,
            &policy,
            Some(&mismatch_wm1),
            Some(&resolver),
        );
        assert!(!auth.is_authorized());
        assert!(matches!(
            auth,
            WaylandTargetAuthorization::RejectedUnauthorizedFamily { .. }
        ));

        let mismatch_wm2 = WaylandTargetIdentity::new(
            Some(1001),
            Some(12345),
            Some(("other".into(), "chatgpt".into())),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );
        let auth = authorize_wayland_target_with_fallback(
            &mismatch_wm2,
            &policy,
            Some(&mismatch_wm2),
            Some(&resolver),
        );
        assert!(!auth.is_authorized());
        assert!(matches!(
            auth,
            WaylandTargetAuthorization::RejectedUnauthorizedFamily { .. }
        ));

        let mismatch_wm_none = WaylandTargetIdentity::new(
            Some(1001),
            Some(12345),
            None,
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );
        let auth = authorize_wayland_target_with_fallback(
            &mismatch_wm_none,
            &policy,
            Some(&mismatch_wm_none),
            Some(&resolver),
        );
        assert!(!auth.is_authorized());
        assert!(matches!(
            auth,
            WaylandTargetAuthorization::RejectedUnauthorizedFamily { .. }
        ));

        // b) Missing PID / window id
        let missing_window = WaylandTargetIdentity::new(
            None,
            Some(12345),
            Some(("chatgpt".into(), "chatgpt".into())),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );
        let auth = authorize_wayland_target_with_fallback(
            &missing_window,
            &policy,
            Some(&missing_window),
            Some(&resolver),
        );
        assert!(!auth.is_authorized());
        assert!(matches!(
            auth,
            WaylandTargetAuthorization::RejectedMissingIdentity { .. }
        ));

        let zero_window = WaylandTargetIdentity::new(
            Some(0),
            Some(12345),
            Some(("chatgpt".into(), "chatgpt".into())),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );
        let auth = authorize_wayland_target_with_fallback(
            &zero_window,
            &policy,
            Some(&zero_window),
            Some(&resolver),
        );
        assert!(!auth.is_authorized());
        assert!(matches!(
            auth,
            WaylandTargetAuthorization::RejectedMissingIdentity { .. }
        ));

        let missing_pid = WaylandTargetIdentity::new(
            Some(1001),
            None,
            Some(("chatgpt".into(), "chatgpt".into())),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );
        let auth = authorize_wayland_target_with_fallback(
            &missing_pid,
            &policy,
            Some(&missing_pid),
            Some(&resolver),
        );
        assert!(!auth.is_authorized());
        assert!(matches!(
            auth,
            WaylandTargetAuthorization::RejectedMissingIdentity { .. }
        ));

        let zero_pid = WaylandTargetIdentity::new(
            Some(1001),
            Some(0),
            Some(("chatgpt".into(), "chatgpt".into())),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );
        let auth = authorize_wayland_target_with_fallback(
            &zero_pid,
            &policy,
            Some(&zero_pid),
            Some(&resolver),
        );
        assert!(!auth.is_authorized());
        assert!(matches!(
            auth,
            WaylandTargetAuthorization::RejectedMissingIdentity { .. }
        ));

        // c) Missing stop target (expected_target: None)
        let auth =
            authorize_wayland_target_with_fallback(&valid_target, &policy, None, Some(&resolver));
        assert!(!auth.is_authorized());
        assert!(matches!(
            auth,
            WaylandTargetAuthorization::RejectedMissingIdentity { .. }
        ));

        // d) Mismatched stop target
        let stop_mismatch_window = WaylandTargetIdentity::new(
            Some(9999),
            Some(12345),
            Some(("chatgpt".into(), "chatgpt".into())),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );
        let auth = authorize_wayland_target_with_fallback(
            &valid_target,
            &policy,
            Some(&stop_mismatch_window),
            Some(&resolver),
        );
        assert!(!auth.is_authorized());
        assert!(matches!(
            auth,
            WaylandTargetAuthorization::RejectedMissingIdentity { .. }
        ));

        let stop_mismatch_pid = WaylandTargetIdentity::new(
            Some(1001),
            Some(99999),
            Some(("chatgpt".into(), "chatgpt".into())),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );
        let auth = authorize_wayland_target_with_fallback(
            &valid_target,
            &policy,
            Some(&stop_mismatch_pid),
            Some(&resolver),
        );
        assert!(!auth.is_authorized());
        assert!(matches!(
            auth,
            WaylandTargetAuthorization::RejectedMissingIdentity { .. }
        ));

        let stop_mismatch_wm = WaylandTargetIdentity::new(
            Some(1001),
            Some(12345),
            Some(("chatgpt".into(), "other".into())),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );
        let auth = authorize_wayland_target_with_fallback(
            &valid_target,
            &policy,
            Some(&stop_mismatch_wm),
            Some(&resolver),
        );
        assert!(!auth.is_authorized());
        assert!(matches!(
            auth,
            WaylandTargetAuthorization::RejectedMissingIdentity { .. }
        ));

        let stop_x11 = WaylandTargetIdentity::with_client_type(
            CompositorClientType::X11,
            Some(1001),
            Some(12345),
            Some(("chatgpt".into(), "chatgpt".into())),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );
        let auth = authorize_wayland_target_with_fallback(
            &valid_target,
            &policy,
            Some(&stop_x11),
            Some(&resolver),
        );
        assert!(!auth.is_authorized());
        assert!(matches!(
            auth,
            WaylandTargetAuthorization::RejectedMissingIdentity { .. }
        ));

        // e) Different UID
        let diff_uid_resolver = MockProcExeResolver::with_uids(vec![], Ok(1001), Ok(1000));
        let auth = authorize_wayland_target_with_fallback(
            &valid_target,
            &policy,
            Some(&valid_target),
            Some(&diff_uid_resolver),
        );
        assert!(!auth.is_authorized());
        assert!(matches!(
            auth,
            WaylandTargetAuthorization::RejectedUnauthorizedFamily { .. }
        ));

        // f) X11 client
        let x11_client = WaylandTargetIdentity::with_client_type(
            CompositorClientType::X11,
            Some(1001),
            Some(12345),
            Some(("chatgpt".into(), "chatgpt".into())),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );
        let auth = authorize_wayland_target_with_fallback(
            &x11_client,
            &policy,
            Some(&x11_client),
            Some(&resolver),
        );
        assert!(!auth.is_authorized());
        assert!(matches!(
            auth,
            WaylandTargetAuthorization::RejectedUnauthorizedFamily { .. }
        ));

        // g) Non-PermissionDenied resolution error
        let not_found_target = WaylandTargetIdentity::new(
            Some(1001),
            Some(12345),
            Some(("chatgpt".into(), "chatgpt".into())),
            None,
            Some(ExecutableResolutionErrorKind::ProcessDisappeared),
        );
        let auth = authorize_wayland_target_with_fallback(
            &not_found_target,
            &policy,
            Some(&not_found_target),
            Some(&resolver),
        );
        assert!(!auth.is_authorized());
        assert!(matches!(
            auth,
            WaylandTargetAuthorization::RejectedMissingIdentity { .. }
        ));

        let transient_target = WaylandTargetIdentity::new(
            Some(1001),
            Some(12345),
            Some(("chatgpt".into(), "chatgpt".into())),
            None,
            Some(ExecutableResolutionErrorKind::TransientSymlinkUnavailable),
        );
        let auth = authorize_wayland_target_with_fallback(
            &transient_target,
            &policy,
            Some(&transient_target),
            Some(&resolver),
        );
        assert!(!auth.is_authorized());
        assert!(matches!(
            auth,
            WaylandTargetAuthorization::RejectedMissingIdentity { .. }
        ));

        let no_err_no_exe = WaylandTargetIdentity::new(
            Some(1001),
            Some(12345),
            Some(("chatgpt".into(), "chatgpt".into())),
            None,
            None,
        );
        let auth = authorize_wayland_target_with_fallback(
            &no_err_no_exe,
            &policy,
            Some(&no_err_no_exe),
            Some(&resolver),
        );
        assert!(!auth.is_authorized());
        assert!(matches!(
            auth,
            WaylandTargetAuthorization::RejectedMissingIdentity { .. }
        ));
    }

    #[test]
    fn test_target_desktop_other_identities_not_authorized_as_codex() {
        // VS Code / Electron preserves ElectronVsCode
        let vscode = WaylandTargetIdentity::new(
            Some(1001),
            Some(12345),
            Some(("code".into(), "code".into())),
            Some("/usr/share/code/code".into()),
            None,
        );
        let auth_vscode = authorize_wayland_target(&vscode);
        assert_eq!(
            auth_vscode,
            WaylandTargetAuthorization::Authorized {
                family: WaylandTargetFamily::ElectronVsCode,
                executable: Some("/usr/share/code/code".into()),
                kind: WaylandAuthorizationKind::ExactExecutable,
            }
        );

        // Generic Google Chrome preserves GoogleChrome
        let chrome = WaylandTargetIdentity::new(
            Some(1001),
            Some(12345),
            Some(("google-chrome".into(), "google-chrome".into())),
            Some("/opt/google/chrome/chrome".into()),
            None,
        );
        let auth_chrome = authorize_wayland_target(&chrome);
        assert_eq!(
            auth_chrome,
            WaylandTargetAuthorization::Authorized {
                family: WaylandTargetFamily::GoogleChrome,
                executable: Some("/opt/google/chrome/chrome".into()),
                kind: WaylandAuthorizationKind::ExactExecutable,
            }
        );

        // Unknown Chromium-like rejected as RejectedChrome
        let chromium = WaylandTargetIdentity::new(
            Some(1001),
            Some(12345),
            Some(("chromium".into(), "chromium".into())),
            Some("/usr/bin/chromium".into()),
            None,
        );
        let auth_chromium = authorize_wayland_target(&chromium);
        assert!(matches!(
            auth_chromium,
            WaylandTargetAuthorization::RejectedChrome { .. }
        ));

        // Arbitrary Electron rejected as RejectedUnauthorizedFamily
        let electron = WaylandTargetIdentity::new(
            Some(1001),
            Some(12345),
            Some(("electron".into(), "electron".into())),
            Some("/usr/bin/electron".into()),
            None,
        );
        let auth_electron = authorize_wayland_target(&electron);
        assert!(matches!(
            auth_electron,
            WaylandTargetAuthorization::RejectedUnauthorizedFamily { .. }
        ));
    }

    #[test]
    fn test_target_messaging_desktop_executable_grammar() {
        assert!(is_telegram_desktop_executable(
            "/opt/example/portables/telegram/Telegram"
        ));
        assert!(is_telegram_desktop_executable("/usr/bin/telegram-desktop"));
        assert!(is_telegram_desktop_executable("Telegram"));
        assert!(is_telegram_desktop_executable("telegram-desktop"));
        assert!(!is_telegram_desktop_executable("/usr/bin/telegram"));
        assert!(!is_telegram_desktop_executable("/usr/bin/my_telegram"));
        assert!(!is_telegram_desktop_executable("/usr/bin/chatgpt"));
        assert!(!is_telegram_desktop_executable(""));
        assert!(!is_telegram_desktop_executable("/"));
    }

    #[test]
    fn test_target_messaging_desktop_wm_class_grammar() {
        assert!(is_telegram_desktop_wm_class_str("org.telegram.desktop"));
        assert!(is_telegram_desktop_wm_class_str("telegram-desktop"));
        assert!(is_telegram_desktop_wm_class_str("  org.telegram.desktop  "));
        assert!(is_telegram_desktop_wm_class_str("  telegram-desktop  "));
        assert!(is_telegram_desktop_wm_class_str(
            "org.telegram.desktop._4c1ced142c778f46f0c3ec8ed2c920da"
        ));
        assert!(is_telegram_desktop_wm_class_str(
            "org.telegram.desktop._0123456789abcdefABCDEF"
        ));
        assert!(is_telegram_desktop_wm_class_str(
            "org.telegram.desktop._1234_abcd_5678_ef01"
        ));

        // Suffix length check
        assert!(is_telegram_desktop_wm_class_str(&format!(
            "org.telegram.desktop._{}",
            "a".repeat(64)
        )));
        assert!(!is_telegram_desktop_wm_class_str(&format!(
            "org.telegram.desktop._{}",
            "a".repeat(65)
        )));

        // Invalid suffixes or malformed/prefix-collision
        assert!(!is_telegram_desktop_wm_class_str("org.telegram.desktop._"));
        assert!(!is_telegram_desktop_wm_class_str(
            "org.telegram.desktop._profile_1_2"
        ));
        assert!(!is_telegram_desktop_wm_class_str(
            "not_org.telegram.desktop"
        ));
        assert!(!is_telegram_desktop_wm_class_str(
            "org.telegram.desktop.evil"
        ));
        assert!(!is_telegram_desktop_wm_class_str("my_telegram"));
        assert!(!is_telegram_desktop_wm_class_str("telegram"));
        assert!(!is_telegram_desktop_wm_class_str(
            "org.telegram.desktop._bad$char"
        ));
        assert!(!is_telegram_desktop_wm_class_str(
            "org.telegram.desktop._bad char"
        ));

        // Both components must match in is_telegram_desktop_wm_class
        assert!(is_telegram_desktop_wm_class(
            "org.telegram.desktop._4c1ced142c778f46f0c3ec8ed2c920da",
            "org.telegram.desktop._4c1ced142c778f46f0c3ec8ed2c920da"
        ));
        assert!(is_telegram_desktop_wm_class(
            "org.telegram.desktop",
            "org.telegram.desktop"
        ));
        assert!(is_telegram_desktop_wm_class(
            "telegram-desktop",
            "telegram-desktop"
        ));
        assert!(!is_telegram_desktop_wm_class(
            "org.telegram.desktop",
            "evil"
        ));
        assert!(!is_telegram_desktop_wm_class(
            "evil",
            "org.telegram.desktop"
        ));
    }

    // 1. exact Telegram executable + Wayland -> allowed (TelegramDesktop, ExactExecutable).
    #[test]
    fn test_target_messaging_desktop_exact_executable_authorized() {
        let telegram_portable = WaylandTargetIdentity::new(
            Some(1001),
            Some(12345),
            Some((
                "org.telegram.desktop._4c1ced142c778f46f0c3ec8ed2c920da".into(),
                "org.telegram.desktop._4c1ced142c778f46f0c3ec8ed2c920da".into(),
            )),
            Some("/opt/example/portables/telegram/Telegram".into()),
            None,
        );
        let auth = authorize_wayland_target(&telegram_portable);
        assert!(auth.is_authorized());
        assert!(auth.is_exact_executable());
        assert!(!auth.is_structural_fallback());
        assert_eq!(
            auth,
            WaylandTargetAuthorization::Authorized {
                family: WaylandTargetFamily::TelegramDesktop,
                executable: Some("/opt/example/portables/telegram/Telegram".into()),
                kind: WaylandAuthorizationKind::ExactExecutable,
            }
        );
        assert_eq!(
            auth.authorization_kind(),
            Some(WaylandAuthorizationKind::ExactExecutable)
        );
        assert!(telegram_portable.is_telegram_desktop());

        // System packaged binary /usr/bin/telegram-desktop
        let telegram_pkg = WaylandTargetIdentity::new(
            Some(1001),
            Some(12345),
            Some(("telegram-desktop".into(), "telegram-desktop".into())),
            Some("/usr/bin/telegram-desktop".into()),
            None,
        );
        let auth_pkg = authorize_wayland_target(&telegram_pkg);
        assert!(auth_pkg.is_authorized());
        assert_eq!(
            auth_pkg,
            WaylandTargetAuthorization::Authorized {
                family: WaylandTargetFamily::TelegramDesktop,
                executable: Some("/usr/bin/telegram-desktop".into()),
                kind: WaylandAuthorizationKind::ExactExecutable,
            }
        );
        assert!(telegram_pkg.is_telegram_desktop());

        // Executable without wm_class
        let telegram_no_wm = WaylandTargetIdentity::new(
            Some(1001),
            Some(12345),
            None,
            Some("/usr/bin/telegram-desktop".into()),
            None,
        );
        let auth_no_wm = authorize_wayland_target(&telegram_no_wm);
        assert!(auth_no_wm.is_authorized());
        assert_eq!(
            auth_no_wm,
            WaylandTargetAuthorization::Authorized {
                family: WaylandTargetFamily::TelegramDesktop,
                executable: Some("/usr/bin/telegram-desktop".into()),
                kind: WaylandAuthorizationKind::ExactExecutable,
            }
        );
        assert!(telegram_no_wm.is_telegram_desktop());

        // Readable wrong executable with Telegram wm_class -> strictly fail closed!
        let wrong_exe = WaylandTargetIdentity::new(
            Some(1001),
            Some(12345),
            Some(("org.telegram.desktop".into(), "org.telegram.desktop".into())),
            Some("/usr/bin/bash".into()),
            None,
        );
        let auth_wrong = authorize_wayland_target(&wrong_exe);
        assert!(!auth_wrong.is_authorized());
        assert!(matches!(
            auth_wrong,
            WaylandTargetAuthorization::RejectedUnauthorizedFamily { .. }
        ));
    }

    // 2. typed PermissionDenied + valid Telegram structural identity + same UID + matching stop target -> allowed (TelegramDesktop, StructuralFallback).
    #[test]
    fn test_target_messaging_desktop_permission_denied_structural_fallback_authorized() {
        let policy = PromptDeskPwaIdentityPolicy::default();
        let resolver = MockProcExeResolver::with_uids(vec![], Ok(1000), Ok(1000));
        let telegram_fallback = WaylandTargetIdentity::new(
            Some(1001),
            Some(12345),
            Some((
                "org.telegram.desktop._4c1ced142c778f46f0c3ec8ed2c920da".into(),
                "org.telegram.desktop._4c1ced142c778f46f0c3ec8ed2c920da".into(),
            )),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );
        let auth = authorize_wayland_target_with_fallback(
            &telegram_fallback,
            &policy,
            Some(&telegram_fallback),
            Some(&resolver),
        );
        assert!(auth.is_authorized());
        assert!(!auth.is_exact_executable());
        assert!(auth.is_structural_fallback());
        assert_eq!(
            auth,
            WaylandTargetAuthorization::Authorized {
                family: WaylandTargetFamily::TelegramDesktop,
                executable: None,
                kind: WaylandAuthorizationKind::StructuralFallback,
            }
        );
        assert_eq!(
            auth.authorization_kind(),
            Some(WaylandAuthorizationKind::StructuralFallback)
        );
        assert!(telegram_fallback.is_telegram_desktop());

        // Also test org.telegram.desktop and telegram-desktop structural fallback
        let telegram_plain = WaylandTargetIdentity::new(
            Some(1001),
            Some(12345),
            Some(("org.telegram.desktop".into(), "org.telegram.desktop".into())),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );
        let auth_plain = authorize_wayland_target_with_fallback(
            &telegram_plain,
            &policy,
            Some(&telegram_plain),
            Some(&resolver),
        );
        assert!(auth_plain.is_authorized());
        assert!(auth_plain.is_structural_fallback());
    }

    // 3. Telegram-like but malformed/prefix-collision identity -> rejected.
    #[test]
    fn test_target_messaging_desktop_malformed_or_prefix_collision_rejected() {
        let policy = PromptDeskPwaIdentityPolicy::default();
        let resolver = MockProcExeResolver::with_uids(vec![], Ok(1000), Ok(1000));

        let malformed_classes = [
            ("not_org.telegram.desktop", "not_org.telegram.desktop"),
            ("org.telegram.desktop.evil", "org.telegram.desktop.evil"),
            ("my_telegram", "my_telegram"),
            (
                "org.telegram.desktop._bad$char",
                "org.telegram.desktop._bad$char",
            ),
        ];

        for (inst, cls) in malformed_classes {
            assert!(!is_telegram_desktop_wm_class(inst, cls));

            // With PermissionDenied
            let target_fallback = WaylandTargetIdentity::new(
                Some(1001),
                Some(12345),
                Some((inst.into(), cls.into())),
                None,
                Some(ExecutableResolutionErrorKind::PermissionDenied),
            );
            assert!(!target_fallback.is_telegram_desktop());
            let auth = authorize_wayland_target_with_fallback(
                &target_fallback,
                &policy,
                Some(&target_fallback),
                Some(&resolver),
            );
            assert!(
                !auth.is_authorized(),
                "should reject malformed wm_class: {inst}"
            );
            assert!(matches!(
                auth,
                WaylandTargetAuthorization::RejectedUnauthorizedFamily { .. }
            ));

            // With unverified binary
            let target_bin = WaylandTargetIdentity::new(
                Some(1001),
                Some(12345),
                Some((inst.into(), cls.into())),
                Some(format!("/usr/bin/{inst}")),
                None,
            );
            let auth_bin = authorize_wayland_target(&target_bin);
            assert!(
                !auth_bin.is_authorized(),
                "should reject malformed binary: {inst}"
            );
        }
    }

    // 4. generic Qt app (keditbookmarks, generic qt6) -> does not inherit Telegram authorization.
    #[test]
    fn test_generic_qt_app_does_not_inherit_messaging_authorization() {
        let policy = PromptDeskPwaIdentityPolicy::default();
        let resolver = MockProcExeResolver::with_uids(vec![], Ok(1000), Ok(1000));

        let kedit = WaylandTargetIdentity::new(
            Some(1001),
            Some(12345),
            Some(("keditbookmarks".into(), "keditbookmarks".into())),
            Some("/usr/bin/keditbookmarks".into()),
            None,
        );
        let auth_kedit = authorize_wayland_target(&kedit);
        assert!(auth_kedit.is_authorized());
        assert_eq!(
            auth_kedit,
            WaylandTargetAuthorization::Authorized {
                family: WaylandTargetFamily::Qt6,
                executable: Some("/usr/bin/keditbookmarks".into()),
                kind: WaylandAuthorizationKind::ExactExecutable,
            }
        );
        assert_ne!(
            auth_kedit.authorization_kind(),
            Some(WaylandAuthorizationKind::StructuralFallback)
        );
        assert!(!kedit.is_telegram_desktop());

        let generic_qt6 = WaylandTargetIdentity::new(
            Some(1001),
            Some(12345),
            Some(("qt6".into(), "qt6".into())),
            Some("/usr/bin/qt6-app".into()),
            None,
        );
        let auth_qt6 = authorize_wayland_target(&generic_qt6);
        assert!(auth_qt6.is_authorized());
        assert_eq!(
            auth_qt6,
            WaylandTargetAuthorization::Authorized {
                family: WaylandTargetFamily::Qt6,
                executable: Some("/usr/bin/qt6-app".into()),
                kind: WaylandAuthorizationKind::ExactExecutable,
            }
        );
        assert!(!generic_qt6.is_telegram_desktop());

        // Qt6 app with PermissionDenied does not inherit Telegram structural fallback or Telegram family
        let qt6_denied = WaylandTargetIdentity::new(
            Some(1001),
            Some(12345),
            Some(("keditbookmarks".into(), "keditbookmarks".into())),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );
        let auth_qt6_denied = authorize_wayland_target_with_fallback(
            &qt6_denied,
            &policy,
            Some(&qt6_denied),
            Some(&resolver),
        );
        assert!(!qt6_denied.is_telegram_desktop());
        assert_ne!(
            auth_qt6_denied.authorization_kind(),
            Some(WaylandAuthorizationKind::StructuralFallback)
        );
        if let WaylandTargetAuthorization::Authorized { family, .. } = auth_qt6_denied {
            assert_ne!(family, WaylandTargetFamily::TelegramDesktop);
            assert_eq!(family, WaylandTargetFamily::Qt6);
        }
    }

    // 5. unknown app with telegram only in title/content -> rejected.
    #[test]
    fn test_unknown_app_with_messaging_name_in_title_or_content_rejected() {
        let text_editor = WaylandTargetIdentity::new(
            Some(1001),
            Some(12345),
            Some(("gedit".into(), "gedit".into())),
            Some("/usr/bin/gedit".into()),
            None,
        );
        assert!(!text_editor.is_telegram_desktop());
        let auth = authorize_wayland_target(&text_editor);
        // gedit is GTK4, not TelegramDesktop
        assert_ne!(
            auth,
            WaylandTargetAuthorization::Authorized {
                family: WaylandTargetFamily::TelegramDesktop,
                executable: Some("/usr/bin/gedit".into()),
                kind: WaylandAuthorizationKind::ExactExecutable,
            }
        );

        let unknown_substring = WaylandTargetIdentity::new(
            Some(1001),
            Some(12345),
            Some(("telegram_notes".into(), "telegram_notes".into())),
            Some("/usr/bin/telegram_notes".into()),
            None,
        );
        assert!(!unknown_substring.is_telegram_desktop());
        let auth_sub = authorize_wayland_target(&unknown_substring);
        assert!(!auth_sub.is_authorized());
        assert!(matches!(
            auth_sub,
            WaylandTargetAuthorization::RejectedUnauthorizedFamily { .. }
        ));
    }

    // 6. PID / window_id missing/zero -> rejected.
    #[test]
    fn test_target_messaging_desktop_missing_or_zero_pid_window_id_rejected() {
        let policy = PromptDeskPwaIdentityPolicy::default();
        let resolver = MockProcExeResolver::with_uids(vec![], Ok(1000), Ok(1000));

        let test_cases = [
            // (window_id, pid)
            (None, Some(12345)),
            (Some(0), Some(12345)),
            (Some(1001), None),
            (Some(1001), Some(0)),
        ];

        for (wid, pid) in test_cases {
            // Test with PermissionDenied
            let target_denied = WaylandTargetIdentity::new(
                wid,
                pid,
                Some(("org.telegram.desktop".into(), "org.telegram.desktop".into())),
                None,
                Some(ExecutableResolutionErrorKind::PermissionDenied),
            );
            let auth_denied = authorize_wayland_target_with_fallback(
                &target_denied,
                &policy,
                Some(&target_denied),
                Some(&resolver),
            );
            assert!(!auth_denied.is_authorized());
            assert!(matches!(
                auth_denied,
                WaylandTargetAuthorization::RejectedMissingIdentity { .. }
            ));

            // Test with exact executable
            let target_exe = WaylandTargetIdentity::new(
                wid,
                pid,
                Some(("org.telegram.desktop".into(), "org.telegram.desktop".into())),
                Some("/opt/example/portables/telegram/Telegram".into()),
                None,
            );
            let auth_exe = authorize_wayland_target(&target_exe);
            assert!(!auth_exe.is_authorized());
            assert!(matches!(
                auth_exe,
                WaylandTargetAuthorization::RejectedMissingIdentity { .. }
            ));
        }
    }

    // 7. UID mismatch between target and daemon on PermissionDenied -> rejected.
    #[test]
    fn test_target_messaging_desktop_permission_denied_uid_mismatch_rejected() {
        let policy = PromptDeskPwaIdentityPolicy::default();
        let diff_uid_resolver = MockProcExeResolver::with_uids(vec![], Ok(1001), Ok(1000));
        let valid_target = WaylandTargetIdentity::new(
            Some(1001),
            Some(12345),
            Some(("org.telegram.desktop".into(), "org.telegram.desktop".into())),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );
        let auth = authorize_wayland_target_with_fallback(
            &valid_target,
            &policy,
            Some(&valid_target),
            Some(&diff_uid_resolver),
        );
        assert!(!auth.is_authorized());
        assert!(matches!(
            auth,
            WaylandTargetAuthorization::RejectedUnauthorizedFamily { .. }
        ));
    }

    // 8. stop target missing or mismatched on PermissionDenied -> rejected.
    #[test]
    fn test_target_messaging_desktop_permission_denied_stop_target_missing_or_mismatched_rejected()
    {
        let policy = PromptDeskPwaIdentityPolicy::default();
        let resolver = MockProcExeResolver::with_uids(vec![], Ok(1000), Ok(1000));
        let valid_target = WaylandTargetIdentity::new(
            Some(1001),
            Some(12345),
            Some(("org.telegram.desktop".into(), "org.telegram.desktop".into())),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );

        // a) missing stop target
        let auth_none =
            authorize_wayland_target_with_fallback(&valid_target, &policy, None, Some(&resolver));
        assert!(!auth_none.is_authorized());
        assert!(matches!(
            auth_none,
            WaylandTargetAuthorization::RejectedMissingIdentity { .. }
        ));

        // b) window_id mismatch
        let stop_mismatch_window = WaylandTargetIdentity::new(
            Some(9999),
            Some(12345),
            Some(("org.telegram.desktop".into(), "org.telegram.desktop".into())),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );
        let auth_mismatch_win = authorize_wayland_target_with_fallback(
            &valid_target,
            &policy,
            Some(&stop_mismatch_window),
            Some(&resolver),
        );
        assert!(!auth_mismatch_win.is_authorized());
        assert!(matches!(
            auth_mismatch_win,
            WaylandTargetAuthorization::RejectedMissingIdentity { .. }
        ));

        // c) pid mismatch
        let stop_mismatch_pid = WaylandTargetIdentity::new(
            Some(1001),
            Some(99999),
            Some(("org.telegram.desktop".into(), "org.telegram.desktop".into())),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );
        let auth_mismatch_pid = authorize_wayland_target_with_fallback(
            &valid_target,
            &policy,
            Some(&stop_mismatch_pid),
            Some(&resolver),
        );
        assert!(!auth_mismatch_pid.is_authorized());
        assert!(matches!(
            auth_mismatch_pid,
            WaylandTargetAuthorization::RejectedMissingIdentity { .. }
        ));

        // d) wm_class mismatch
        let stop_mismatch_wm = WaylandTargetIdentity::new(
            Some(1001),
            Some(12345),
            Some(("org.telegram.desktop".into(), "other".into())),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );
        let auth_mismatch_wm = authorize_wayland_target_with_fallback(
            &valid_target,
            &policy,
            Some(&stop_mismatch_wm),
            Some(&resolver),
        );
        assert!(!auth_mismatch_wm.is_authorized());
        assert!(matches!(
            auth_mismatch_wm,
            WaylandTargetAuthorization::RejectedMissingIdentity { .. }
        ));

        // e) client_type X11
        let stop_x11 = WaylandTargetIdentity::with_client_type(
            CompositorClientType::X11,
            Some(1001),
            Some(12345),
            Some(("org.telegram.desktop".into(), "org.telegram.desktop".into())),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );
        let auth_x11 = authorize_wayland_target_with_fallback(
            &valid_target,
            &policy,
            Some(&stop_x11),
            Some(&resolver),
        );
        assert!(!auth_x11.is_authorized());
        assert!(matches!(
            auth_x11,
            WaylandTargetAuthorization::RejectedMissingIdentity { .. }
        ));

        // f) stop target has malformed wm_class
        let stop_malformed = WaylandTargetIdentity::new(
            Some(1001),
            Some(12345),
            Some((
                "org.telegram.desktop.evil".into(),
                "org.telegram.desktop.evil".into(),
            )),
            None,
            Some(ExecutableResolutionErrorKind::PermissionDenied),
        );
        let auth_malformed = authorize_wayland_target_with_fallback(
            &valid_target,
            &policy,
            Some(&stop_malformed),
            Some(&resolver),
        );
        assert!(!auth_malformed.is_authorized());
        assert!(matches!(
            auth_malformed,
            WaylandTargetAuthorization::RejectedMissingIdentity { .. }
        ));

        // g) Non-PermissionDenied error
        let not_found_target = WaylandTargetIdentity::new(
            Some(1001),
            Some(12345),
            Some(("org.telegram.desktop".into(), "org.telegram.desktop".into())),
            None,
            Some(ExecutableResolutionErrorKind::ProcessDisappeared),
        );
        let auth_not_found = authorize_wayland_target_with_fallback(
            &not_found_target,
            &policy,
            Some(&not_found_target),
            Some(&resolver),
        );
        assert!(!auth_not_found.is_authorized());
        assert!(matches!(
            auth_not_found,
            WaylandTargetAuthorization::RejectedMissingIdentity { .. }
        ));
    }
}
