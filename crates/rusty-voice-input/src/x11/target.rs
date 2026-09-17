use super::atoms::X11Atoms;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _};

pub const CODEX_EXPECTED_EXECUTABLE: &str = "/usr/lib/example-desktop/ExampleDesktop";

/// Максимальное число повторных попыток разрешения исполняемого файла (итого до 3 попыток)
pub const MAX_RESOLUTION_RETRIES: usize = 2;
/// Интервал между повторными попытками (20-30 мс)
pub const RESOLUTION_RETRY_INTERVAL: Duration = Duration::from_millis(25);
/// Дополнительный совокупный бюджет ожидания (не более 100 мс)
pub const RESOLUTION_TOTAL_BUDGET: Duration = Duration::from_millis(100);

/// Структурная идентичность X11 окна: окно, PID и класс окна
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructuralIdentity {
    pub window_id: u32,
    pub pid: Option<u32>,
    pub wm_class: Option<(String, String)>,
}

impl StructuralIdentity {
    pub fn wm_class_string(&self) -> String {
        match &self.wm_class {
            Some((inst, cls)) => format!("\"{inst}\", \"{cls}\""),
            None => "".to_string(),
        }
    }

    pub fn summary(&self) -> String {
        format!(
            "window_id=0x{:x} pid={} wm_class=[{}]",
            self.window_id,
            self.pid.map_or("none".into(), |p| p.to_string()),
            self.wm_class_string()
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct X11TargetIdentity {
    pub window_id: u32,
    pub pid: Option<u32>,
    pub wm_class: Option<(String, String)>,
    pub executable: Option<String>,
    pub resolution_error: Option<ExecutableResolutionErrorKind>,
}

impl X11TargetIdentity {
    pub fn new(
        window_id: u32,
        pid: Option<u32>,
        wm_class: Option<(String, String)>,
        executable: Option<String>,
    ) -> Self {
        Self {
            window_id,
            pid,
            wm_class,
            executable,
            resolution_error: None,
        }
    }

    pub fn new_with_error(
        window_id: u32,
        pid: Option<u32>,
        wm_class: Option<(String, String)>,
        resolution_error: Option<ExecutableResolutionErrorKind>,
    ) -> Self {
        Self {
            window_id,
            pid,
            wm_class,
            executable: None,
            resolution_error,
        }
    }

    pub fn wm_class_string(&self) -> String {
        match &self.wm_class {
            Some((inst, cls)) => format!("\"{inst}\", \"{cls}\""),
            None => "".to_string(),
        }
    }

    pub fn is_codex(&self) -> bool {
        self.executable.as_deref() == Some(CODEX_EXPECTED_EXECUTABLE)
    }

    pub fn matches_identity(&self, other: &X11TargetIdentity) -> bool {
        self.window_id == other.window_id
            && self.pid == other.pid
            && self.wm_class == other.wm_class
            && self.executable == other.executable
            && self.resolution_error == other.resolution_error
    }

    pub fn matches_structural(&self, other: &X11TargetIdentity) -> bool {
        self.window_id == other.window_id
            && self.pid == other.pid
            && self.wm_class == other.wm_class
    }

    pub fn structural_identity(&self) -> StructuralIdentity {
        StructuralIdentity {
            window_id: self.window_id,
            pid: self.pid,
            wm_class: self.wm_class.clone(),
        }
    }

    pub fn summary(&self) -> String {
        format!(
            "window_id=0x{:x} pid={} wm_class=[{}] exe={} err={}",
            self.window_id,
            self.pid.map_or("none".into(), |p| p.to_string()),
            self.wm_class_string(),
            self.executable.as_deref().unwrap_or("none"),
            self.resolution_error
                .map_or("none".into(), |e| e.as_str().to_string())
        )
    }
}

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum TargetClassificationError {
    #[error("X11 identity отсутствует: target native Wayland или нет активного окна (unsupported target for MVP)")]
    NoX11Identity,
    #[error("Неподдерживаемый target '{0}' (ожидался Codex '{CODEX_EXPECTED_EXECUTABLE}')")]
    UnsupportedTarget(String),
    #[error("Identity mismatch: фокус изменился во время операции (ожидался: {expected}, текущий: {actual})")]
    IdentityMismatch { expected: String, actual: String },
    #[error("Ошибка X11 соединения при классификации: {0}")]
    Connection(String),
}

/// Безопасные категории диагностических ошибок при разрешении исполняемого файла
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutableResolutionErrorKind {
    ProcessDisappeared,
    PermissionDenied,
    TransientSymlinkUnavailable,
    IdentityChanged,
}

/// Результат попыток разрешения исполняемого файла
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExecutableResolutionResult {
    /// Успешно разрешён путь к исполняемому файлу
    Resolved(String),
    /// Все попытки исчерпаны с сохранением последней безопасной категории ошибки
    Failed(ExecutableResolutionErrorKind),
    /// У окна отсутствует свойство PID
    NoPid,
}

impl ExecutableResolutionResult {
    pub fn executable(&self) -> Option<&str> {
        match self {
            Self::Resolved(path) => Some(path.as_str()),
            _ => None,
        }
    }

    pub fn failure_kind(&self) -> Option<ExecutableResolutionErrorKind> {
        match self {
            Self::Failed(kind) => Some(*kind),
            _ => None,
        }
    }

    pub fn is_no_pid(&self) -> bool {
        matches!(self, Self::NoPid)
    }
}

impl ExecutableResolutionErrorKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::ProcessDisappeared => "process_disappeared",
            Self::PermissionDenied => "permission_denied",
            Self::TransientSymlinkUnavailable => "transient_symlink_unavailable",
            Self::IdentityChanged => "identity_changed",
        }
    }
}

impl std::fmt::Display for ExecutableResolutionErrorKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

/// Логирование диагностической информации: строго только pid, номер retry и безопасный error_kind
pub fn log_resolution_diagnostic(
    pid: u32,
    retry_index: usize,
    error_kind: ExecutableResolutionErrorKind,
) {
    eprintln!(
        "rusty-voice-input: executable resolution diagnostic: pid={}, retry={}, error_kind={}",
        pid,
        retry_index,
        error_kind.as_str()
    );
}

/// Трейт для чтения ссылки на исполняемый файл процесса и метаданных UID (injectable seam для тестов)
pub trait ProcExeResolver: Send + Sync {
    fn read_exe_link(&self, pid: u32) -> std::io::Result<PathBuf>;
    fn proc_exists(&self, pid: u32) -> bool {
        std::path::Path::new(&format!("/proc/{pid}")).exists()
    }
    fn get_proc_uid(&self, pid: u32) -> std::io::Result<u32> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            fs::metadata(format!("/proc/{pid}")).map(|m| m.uid())
        }
        #[cfg(not(unix))]
        {
            let _ = pid;
            Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "non-unix",
            ))
        }
    }
    fn get_daemon_uid(&self) -> std::io::Result<u32> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            fs::metadata("/proc/self").map(|m| m.uid())
        }
        #[cfg(not(unix))]
        {
            Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "non-unix",
            ))
        }
    }
}

impl<T: ProcExeResolver + ?Sized> ProcExeResolver for &T {
    fn read_exe_link(&self, pid: u32) -> std::io::Result<PathBuf> {
        (**self).read_exe_link(pid)
    }

    fn proc_exists(&self, pid: u32) -> bool {
        (**self).proc_exists(pid)
    }

    fn get_proc_uid(&self, pid: u32) -> std::io::Result<u32> {
        (**self).get_proc_uid(pid)
    }

    fn get_daemon_uid(&self) -> std::io::Result<u32> {
        (**self).get_daemon_uid()
    }
}

impl<T: ProcExeResolver + ?Sized> ProcExeResolver for Arc<T> {
    fn read_exe_link(&self, pid: u32) -> std::io::Result<PathBuf> {
        (**self).read_exe_link(pid)
    }

    fn proc_exists(&self, pid: u32) -> bool {
        (**self).proc_exists(pid)
    }

    fn get_proc_uid(&self, pid: u32) -> std::io::Result<u32> {
        (**self).get_proc_uid(pid)
    }

    fn get_daemon_uid(&self) -> std::io::Result<u32> {
        (**self).get_daemon_uid()
    }
}

/// Реальное чтение из файловой системы Linux (/proc/<pid>/exe)
#[derive(Debug, Default, Clone, Copy)]
pub struct RealProcExeResolver;

impl ProcExeResolver for RealProcExeResolver {
    fn read_exe_link(&self, pid: u32) -> std::io::Result<PathBuf> {
        let exe_link: PathBuf = format!("/proc/{pid}/exe").into();
        fs::read_link(exe_link)
    }

    fn proc_exists(&self, pid: u32) -> bool {
        std::path::Path::new(&format!("/proc/{pid}")).exists()
    }
}

/// Тестовый mock-резолвер для эмуляции переходных сбоев и ошибок fs
#[derive(Clone, Default)]
pub struct MockProcExeResolver {
    results: Arc<Mutex<Vec<std::io::Result<PathBuf>>>>,
    proc_exists_flags: Arc<Mutex<Vec<bool>>>,
    call_count: Arc<AtomicUsize>,
    proc_uid: Arc<Mutex<Option<std::io::Result<u32>>>>,
    daemon_uid: Arc<Mutex<Option<std::io::Result<u32>>>>,
}

impl MockProcExeResolver {
    pub fn new(results: Vec<std::io::Result<PathBuf>>) -> Self {
        Self {
            results: Arc::new(Mutex::new(results)),
            proc_exists_flags: Arc::new(Mutex::new(Vec::new())),
            call_count: Arc::new(AtomicUsize::new(0)),
            proc_uid: Arc::new(Mutex::new(None)),
            daemon_uid: Arc::new(Mutex::new(None)),
        }
    }

    pub fn with_proc_exists(
        results: Vec<std::io::Result<PathBuf>>,
        proc_exists: Vec<bool>,
    ) -> Self {
        Self {
            results: Arc::new(Mutex::new(results)),
            proc_exists_flags: Arc::new(Mutex::new(proc_exists)),
            call_count: Arc::new(AtomicUsize::new(0)),
            proc_uid: Arc::new(Mutex::new(None)),
            daemon_uid: Arc::new(Mutex::new(None)),
        }
    }

    pub fn with_uids(
        results: Vec<std::io::Result<PathBuf>>,
        proc_uid: std::io::Result<u32>,
        daemon_uid: std::io::Result<u32>,
    ) -> Self {
        Self {
            results: Arc::new(Mutex::new(results)),
            proc_exists_flags: Arc::new(Mutex::new(Vec::new())),
            call_count: Arc::new(AtomicUsize::new(0)),
            proc_uid: Arc::new(Mutex::new(Some(proc_uid))),
            daemon_uid: Arc::new(Mutex::new(Some(daemon_uid))),
        }
    }

    pub fn set_proc_uid(&self, uid: std::io::Result<u32>) {
        *self.proc_uid.lock().unwrap() = Some(uid);
    }

    pub fn set_daemon_uid(&self, uid: std::io::Result<u32>) {
        *self.daemon_uid.lock().unwrap() = Some(uid);
    }

    pub fn calls(&self) -> usize {
        self.call_count.load(Ordering::SeqCst)
    }
}

impl ProcExeResolver for MockProcExeResolver {
    fn read_exe_link(&self, _pid: u32) -> std::io::Result<PathBuf> {
        let idx = self.call_count.fetch_add(1, Ordering::SeqCst);
        let guard = self.results.lock().unwrap();
        if idx < guard.len() {
            match &guard[idx] {
                Ok(path) => Ok(path.clone()),
                Err(err) => Err(std::io::Error::new(err.kind(), err.to_string())),
            }
        } else if let Some(last) = guard.last() {
            match last {
                Ok(path) => Ok(path.clone()),
                Err(err) => Err(std::io::Error::new(err.kind(), err.to_string())),
            }
        } else {
            Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "mock: no result configured",
            ))
        }
    }

    fn proc_exists(&self, _pid: u32) -> bool {
        let guard = self.proc_exists_flags.lock().unwrap();
        let idx = self.call_count.load(Ordering::SeqCst).saturating_sub(1);
        if idx < guard.len() {
            guard[idx]
        } else {
            *guard.last().unwrap_or(&true)
        }
    }

    fn get_proc_uid(&self, pid: u32) -> std::io::Result<u32> {
        let guard = self.proc_uid.lock().unwrap();
        if let Some(ref res) = *guard {
            match res {
                Ok(uid) => Ok(*uid),
                Err(err) => Err(std::io::Error::new(err.kind(), err.to_string())),
            }
        } else {
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if let Ok(m) = fs::metadata(format!("/proc/{pid}")) {
                    Ok(m.uid())
                } else {
                    fs::metadata("/proc/self").map(|m| m.uid())
                }
            }
            #[cfg(not(unix))]
            {
                let _ = pid;
                Err(std::io::Error::new(
                    std::io::ErrorKind::Unsupported,
                    "non-unix",
                ))
            }
        }
    }

    fn get_daemon_uid(&self) -> std::io::Result<u32> {
        let guard = self.daemon_uid.lock().unwrap();
        if let Some(ref res) = *guard {
            match res {
                Ok(uid) => Ok(*uid),
                Err(err) => Err(std::io::Error::new(err.kind(), err.to_string())),
            }
        } else {
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                fs::metadata("/proc/self").map(|m| m.uid())
            }
            #[cfg(not(unix))]
            {
                Err(std::io::Error::new(
                    std::io::ErrorKind::Unsupported,
                    "non-unix",
                ))
            }
        }
    }
}

/// Классификация ошибки файловой системы в безопасную категорию
pub fn classify_fs_error<R: ProcExeResolver + ?Sized>(
    resolver: &R,
    pid: u32,
    err: &std::io::Error,
) -> ExecutableResolutionErrorKind {
    if err.kind() == std::io::ErrorKind::PermissionDenied || err.raw_os_error() == Some(13) {
        ExecutableResolutionErrorKind::PermissionDenied
    } else if !resolver.proc_exists(pid) {
        ExecutableResolutionErrorKind::ProcessDisappeared
    } else {
        ExecutableResolutionErrorKind::TransientSymlinkUnavailable
    }
}

/// Bounded helper для разрешения /proc/<pid>/exe с ограниченными повторными попытками
pub fn resolve_target_executable<R, F>(
    initial_identity: &StructuralIdentity,
    resolver: &R,
    check_identity: F,
) -> Result<ExecutableResolutionResult, TargetClassificationError>
where
    R: ProcExeResolver + ?Sized,
    F: FnMut() -> Result<Option<StructuralIdentity>, TargetClassificationError>,
{
    resolve_target_executable_with_budget(
        initial_identity,
        resolver,
        check_identity,
        MAX_RESOLUTION_RETRIES,
        RESOLUTION_RETRY_INTERVAL,
        RESOLUTION_TOTAL_BUDGET,
    )
}

/// Разрешение исполняемого файла с настраиваемым бюджетом и количеством повторов
pub fn resolve_target_executable_with_budget<R, F>(
    initial_identity: &StructuralIdentity,
    resolver: &R,
    mut check_identity: F,
    max_retries: usize,
    retry_interval: Duration,
    total_budget: Duration,
) -> Result<ExecutableResolutionResult, TargetClassificationError>
where
    R: ProcExeResolver + ?Sized,
    F: FnMut() -> Result<Option<StructuralIdentity>, TargetClassificationError>,
{
    let pid = match initial_identity.pid {
        Some(p) => p,
        None => return Ok(ExecutableResolutionResult::NoPid),
    };

    let start = Instant::now();
    let mut last_error_kind;

    // 1. Первая попытка — немедленная
    match resolver.read_exe_link(pid) {
        Ok(path) => {
            // Финальный результат проверяет неизменность structural identity
            let current = check_identity()?;
            let matches = match &current {
                Some(curr) => curr == initial_identity,
                None => false,
            };
            if !matches {
                let actual = current
                    .as_ref()
                    .map(|c| c.summary())
                    .unwrap_or_else(|| "none (no active window)".into());
                log_resolution_diagnostic(pid, 0, ExecutableResolutionErrorKind::IdentityChanged);
                return Err(TargetClassificationError::IdentityMismatch {
                    expected: initial_identity.summary(),
                    actual,
                });
            }
            return Ok(ExecutableResolutionResult::Resolved(
                path.to_string_lossy().into_owned(),
            ));
        }
        Err(e) => {
            let kind = classify_fs_error(resolver, pid, &e);
            log_resolution_diagnostic(pid, 0, kind);
            last_error_kind = kind;
        }
    }

    // 2. Retry loop: максимум max_retries
    for retry in 1..=max_retries {
        let elapsed = start.elapsed();
        if elapsed >= total_budget {
            break;
        }
        let remaining = total_budget.saturating_sub(elapsed);
        let sleep_dur = retry_interval.min(remaining);
        if !sleep_dur.is_zero() {
            std::thread::sleep(sleep_dur);
        }

        // Проверка структурной идентичности ПЕРЕД retry
        let current = check_identity()?;
        let matches = match &current {
            Some(curr) => curr == initial_identity,
            None => false,
        };
        if !matches {
            let actual = current
                .as_ref()
                .map(|c| c.summary())
                .unwrap_or_else(|| "none (no active window)".into());
            log_resolution_diagnostic(pid, retry, ExecutableResolutionErrorKind::IdentityChanged);
            return Err(TargetClassificationError::IdentityMismatch {
                expected: initial_identity.summary(),
                actual,
            });
        }

        // Попытка разрешения ссылки
        match resolver.read_exe_link(pid) {
            Ok(path) => {
                // Финальный результат проверяет неизменность structural identity
                let final_check = check_identity()?;
                let final_matches = match &final_check {
                    Some(curr) => curr == initial_identity,
                    None => false,
                };
                if !final_matches {
                    let actual = final_check
                        .as_ref()
                        .map(|c| c.summary())
                        .unwrap_or_else(|| "none (no active window)".into());
                    log_resolution_diagnostic(
                        pid,
                        retry,
                        ExecutableResolutionErrorKind::IdentityChanged,
                    );
                    return Err(TargetClassificationError::IdentityMismatch {
                        expected: initial_identity.summary(),
                        actual,
                    });
                }
                return Ok(ExecutableResolutionResult::Resolved(
                    path.to_string_lossy().into_owned(),
                ));
            }
            Err(e) => {
                let kind = classify_fs_error(resolver, pid, &e);
                log_resolution_diagnostic(pid, retry, kind);
                last_error_kind = kind;
            }
        }
    }

    // Все попытки исчерпаны — fail-closed с сохранением безопасной категории ошибки
    Ok(ExecutableResolutionResult::Failed(last_error_kind))
}

/// Получение структурной идентичности активного окна из X11 свойства
pub fn query_structural_identity<C: Connection>(
    conn: &C,
    root: u32,
    atoms: &X11Atoms,
) -> Result<Option<StructuralIdentity>, TargetClassificationError> {
    // 1. Читаем _NET_ACTIVE_WINDOW с root window
    let prop_reply = conn
        .get_property(false, root, atoms.net_active_window, AtomEnum::WINDOW, 0, 1)
        .map_err(|e| TargetClassificationError::Connection(e.to_string()))?
        .reply()
        .map_err(|e| TargetClassificationError::Connection(e.to_string()))?;

    if prop_reply.value.len() < 4 {
        return Ok(None);
    }

    let window_id =
        u32::from_ne_bytes(prop_reply.value[0..4].try_into().map_err(|_| {
            TargetClassificationError::Connection("invalid window id bytes".into())
        })?);

    if window_id == 0 {
        return Ok(None);
    }

    // 2. Читаем _NET_WM_PID
    let pid = match conn
        .get_property(false, window_id, atoms.net_wm_pid, AtomEnum::CARDINAL, 0, 1)
        .ok()
        .and_then(|c| c.reply().ok())
    {
        Some(reply) if reply.value.len() >= 4 => {
            let pid_val = u32::from_ne_bytes(reply.value[0..4].try_into().unwrap_or_default());
            if pid_val > 0 {
                Some(pid_val)
            } else {
                None
            }
        }
        _ => None,
    };

    // 3. Читаем WM_CLASS (два null-terminated strings)
    let wm_class = match conn
        .get_property(false, window_id, atoms.wm_class, AtomEnum::STRING, 0, 1024)
        .ok()
        .and_then(|c| c.reply().ok())
    {
        Some(reply) if !reply.value.is_empty() => {
            let parts: Vec<&[u8]> = reply
                .value
                .split(|&b| b == 0)
                .filter(|p| !p.is_empty())
                .collect();
            if parts.len() >= 2 {
                let inst = String::from_utf8_lossy(parts[0]).into_owned();
                let cls = String::from_utf8_lossy(parts[1]).into_owned();
                Some((inst, cls))
            } else if parts.len() == 1 {
                let s = String::from_utf8_lossy(parts[0]).into_owned();
                Some((s.clone(), s))
            } else {
                None
            }
        }
        _ => None,
    };

    Ok(Some(StructuralIdentity {
        window_id,
        pid,
        wm_class,
    }))
}

pub fn get_active_target_identity<C: Connection>(
    conn: &C,
    root: u32,
    atoms: &X11Atoms,
) -> Result<Option<X11TargetIdentity>, TargetClassificationError> {
    get_active_target_identity_with_resolver(conn, root, atoms, &RealProcExeResolver)
}

pub fn get_active_target_identity_with_resolver<C: Connection, R: ProcExeResolver + ?Sized>(
    conn: &C,
    root: u32,
    atoms: &X11Atoms,
    resolver: &R,
) -> Result<Option<X11TargetIdentity>, TargetClassificationError> {
    let initial = match query_structural_identity(conn, root, atoms)? {
        Some(id) => id,
        None => return Ok(None),
    };

    let resolution = resolve_target_executable(&initial, resolver, || {
        query_structural_identity(conn, root, atoms)
    })?;

    let (executable, resolution_error) = match resolution {
        ExecutableResolutionResult::Resolved(exe) => (Some(exe), None),
        ExecutableResolutionResult::Failed(kind) => (None, Some(kind)),
        ExecutableResolutionResult::NoPid => (None, None),
    };

    Ok(Some(X11TargetIdentity {
        window_id: initial.window_id,
        pid: initial.pid,
        wm_class: initial.wm_class,
        executable,
        resolution_error,
    }))
}

/// Результат авторизации целевого окна
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetAuthorization {
    /// Авторизован по точному совпадению пути исполняемого файла из allowlist
    ExactExecutable,
    /// Авторизован по безопасному структурному fallback (PermissionDenied + exact WM_CLASS + same UID + stable identity)
    StructuralFallback,
}

/// Логирование диагностического маркера успешного fallback: только структурные параметры
pub fn log_permission_denied_structural_fallback_pass(
    window_id: u32,
    pid: u32,
    wm_class_string: &str,
) {
    eprintln!(
        "rusty-voice-input: permission_denied_structural_fallback PASS (window_id=0x{:x}, pid={}, wm_class=[{}])",
        window_id, pid, wm_class_string
    );
}

/// Авторизация целевого окна: сначала проверяется exact executable allowlist,
/// а при typed PermissionDenied после исчерпания попыток разрешения рассматривается
/// явно настроенный безопасный структурный fallback.
pub fn validate_target_with_fallback<R: ProcExeResolver + ?Sized>(
    identity: &X11TargetIdentity,
    allowed_executable: Option<&str>,
    fallback_wm_class: Option<(&str, &str)>,
    expected_target: Option<&X11TargetIdentity>,
    resolver: &R,
) -> Result<TargetAuthorization, TargetClassificationError> {
    let expected = allowed_executable.unwrap_or(CODEX_EXPECTED_EXECUTABLE);

    // 1. Обычный readable executable path остаётся первым и требует exact allowlist
    if let Some(ref exe) = identity.executable {
        if exe == expected {
            return Ok(TargetAuthorization::ExactExecutable);
        } else {
            // Executable прочитан, но не совпадает с allowlist — fail-closed, fallback не рассматривается
            return Err(TargetClassificationError::UnsupportedTarget(exe.clone()));
        }
    }

    // 2. Fallback рассматривается ТОЛЬКО при typed PermissionDenied после исчерпания попыток разрешения
    match identity.resolution_error {
        Some(ExecutableResolutionErrorKind::PermissionDenied) => {
            // Fallback disabled, если оба expected WM_CLASS fields явно не настроены
            let (expected_instance, expected_class) = match fallback_wm_class {
                Some((inst, cls)) if !inst.trim().is_empty() && !cls.trim().is_empty() => {
                    (inst.trim(), cls.trim())
                }
                _ => {
                    return Err(TargetClassificationError::UnsupportedTarget(
                        ExecutableResolutionErrorKind::PermissionDenied
                            .as_str()
                            .to_string(),
                    ));
                }
            };

            // Fallback требует наличия target_at_stop (missing stop target -> fail-closed)
            let stop_target = match expected_target {
                Some(st) => st,
                None => {
                    return Err(TargetClassificationError::UnsupportedTarget(
                        "fallback authorization requires stop target (missing stop target)"
                            .to_string(),
                    ));
                }
            };

            // target_at_stop и initial target должны совпадать по window id, PID и WM_CLASS
            if stop_target.window_id != identity.window_id
                || stop_target.pid != identity.pid
                || stop_target.wm_class != identity.wm_class
            {
                return Err(TargetClassificationError::IdentityMismatch {
                    expected: stop_target.summary(),
                    actual: identity.summary(),
                });
            }

            // Fallback требует PID > 0
            let pid = match identity.pid {
                Some(p) if p > 0 => p,
                _ => {
                    return Err(TargetClassificationError::UnsupportedTarget(
                        "fallback authorization requires pid > 0".to_string(),
                    ));
                }
            };

            // Fallback требует достоверный UID процесса, совпадающий с UID daemon
            let proc_uid = resolver.get_proc_uid(pid).map_err(|e| {
                TargetClassificationError::UnsupportedTarget(format!(
                    "cannot determine process uid: {e}"
                ))
            })?;
            let daemon_uid = resolver.get_daemon_uid().map_err(|e| {
                TargetClassificationError::UnsupportedTarget(format!(
                    "cannot determine daemon uid: {e}"
                ))
            })?;

            if proc_uid != daemon_uid {
                return Err(TargetClassificationError::UnsupportedTarget(format!(
                    "process uid {proc_uid} does not match daemon uid {daemon_uid}"
                )));
            }

            // Fallback требует exact configured WM_CLASS instance/class
            let (actual_instance, actual_class) = match &identity.wm_class {
                Some((inst, cls)) => (inst.as_str(), cls.as_str()),
                None => {
                    return Err(TargetClassificationError::UnsupportedTarget(
                        "missing wm_class for fallback authorization".to_string(),
                    ));
                }
            };

            if actual_instance != expected_instance || actual_class != expected_class {
                return Err(TargetClassificationError::UnsupportedTarget(format!(
                    "wm_class [\"{actual_instance}\", \"{actual_class}\"] does not match configured fallback [\"{expected_instance}\", \"{expected_class}\"]"
                )));
            }

            // Все проверки fallback пройдены успешно!
            log_permission_denied_structural_fallback_pass(
                identity.window_id,
                pid,
                &identity.wm_class_string(),
            );

            Ok(TargetAuthorization::StructuralFallback)
        }
        Some(kind) => {
            // Другие категории ошибок (ProcessDisappeared, TransientSymlinkUnavailable, etc.) — fail-closed без fallback
            Err(TargetClassificationError::UnsupportedTarget(
                kind.as_str().to_string(),
            ))
        }
        None => {
            // Executable path unavailable (например, NoPid) — fail-closed без fallback
            Err(TargetClassificationError::UnsupportedTarget(
                "executable path unavailable".to_string(),
            ))
        }
    }
}

pub fn validate_target(
    identity: &X11TargetIdentity,
    allowed_executable: Option<&str>,
) -> Result<(), TargetClassificationError> {
    validate_target_with_fallback(
        identity,
        allowed_executable,
        None,
        None,
        &RealProcExeResolver,
    )
    .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::ErrorKind;

    fn sample_identity() -> StructuralIdentity {
        StructuralIdentity {
            window_id: 0x1234,
            pid: Some(4242),
            wm_class: Some(("chatgpt".into(), "ChatGPT".into())),
        }
    }

    #[test]
    fn test_first_attempt_success() {
        let id = sample_identity();
        let resolver = MockProcExeResolver::new(vec![Ok(PathBuf::from(CODEX_EXPECTED_EXECUTABLE))]);
        let res = resolve_target_executable(&id, &resolver, || Ok(Some(id.clone())));
        assert_eq!(
            res,
            Ok(ExecutableResolutionResult::Resolved(
                CODEX_EXPECTED_EXECUTABLE.into()
            ))
        );
        assert_eq!(resolver.calls(), 1);
    }

    #[test]
    fn test_first_fail_second_success_unchanged_identity() {
        let id = sample_identity();
        let resolver = MockProcExeResolver::new(vec![
            Err(std::io::Error::new(
                ErrorKind::NotFound,
                "transient missing",
            )),
            Ok(PathBuf::from(CODEX_EXPECTED_EXECUTABLE)),
        ]);
        let res = resolve_target_executable(&id, &resolver, || Ok(Some(id.clone())));
        assert_eq!(
            res,
            Ok(ExecutableResolutionResult::Resolved(
                CODEX_EXPECTED_EXECUTABLE.into()
            ))
        );
        assert_eq!(resolver.calls(), 2);
    }

    #[test]
    fn test_two_transient_failures_third_success() {
        let id = sample_identity();
        let resolver = MockProcExeResolver::new(vec![
            Err(std::io::Error::new(
                ErrorKind::NotFound,
                "transient missing 1",
            )),
            Err(std::io::Error::new(
                ErrorKind::NotFound,
                "transient missing 2",
            )),
            Ok(PathBuf::from(CODEX_EXPECTED_EXECUTABLE)),
        ]);
        let res = resolve_target_executable(&id, &resolver, || Ok(Some(id.clone())));
        assert_eq!(
            res,
            Ok(ExecutableResolutionResult::Resolved(
                CODEX_EXPECTED_EXECUTABLE.into()
            ))
        );
        assert_eq!(resolver.calls(), 3);
    }

    #[test]
    fn test_all_attempts_fail_transient_symlink_unavailable() {
        let id = sample_identity();
        let resolver = MockProcExeResolver::new(vec![
            Err(std::io::Error::new(ErrorKind::NotFound, "err 1")),
            Err(std::io::Error::new(ErrorKind::NotFound, "err 2")),
            Err(std::io::Error::new(ErrorKind::NotFound, "err 3")),
        ]);
        let res = resolve_target_executable(&id, &resolver, || Ok(Some(id.clone())));
        assert_eq!(
            res,
            Ok(ExecutableResolutionResult::Failed(
                ExecutableResolutionErrorKind::TransientSymlinkUnavailable
            ))
        );
        assert_eq!(resolver.calls(), 3);

        // Проверка: identity с resolution_error корректно валидируется с сохранением категории
        let target = X11TargetIdentity {
            window_id: id.window_id,
            pid: id.pid,
            wm_class: id.wm_class.clone(),
            executable: None,
            resolution_error: Some(ExecutableResolutionErrorKind::TransientSymlinkUnavailable),
        };
        assert_eq!(
            validate_target(&target, None),
            Err(TargetClassificationError::UnsupportedTarget(
                "transient_symlink_unavailable".into()
            ))
        );
    }

    #[test]
    fn test_all_attempts_fail_process_disappeared() {
        let id = sample_identity();
        let resolver = MockProcExeResolver::with_proc_exists(
            vec![
                Err(std::io::Error::new(ErrorKind::NotFound, "gone 1")),
                Err(std::io::Error::new(ErrorKind::NotFound, "gone 2")),
                Err(std::io::Error::new(ErrorKind::NotFound, "gone 3")),
            ],
            vec![false, false, false],
        );
        let res = resolve_target_executable(&id, &resolver, || Ok(Some(id.clone())));
        assert_eq!(
            res,
            Ok(ExecutableResolutionResult::Failed(
                ExecutableResolutionErrorKind::ProcessDisappeared
            ))
        );
        assert_eq!(resolver.calls(), 3);

        let target = X11TargetIdentity {
            window_id: id.window_id,
            pid: id.pid,
            wm_class: id.wm_class.clone(),
            executable: None,
            resolution_error: Some(ExecutableResolutionErrorKind::ProcessDisappeared),
        };
        assert_eq!(
            validate_target(&target, None),
            Err(TargetClassificationError::UnsupportedTarget(
                "process_disappeared".into()
            ))
        );
    }

    #[test]
    fn test_all_attempts_fail_permission_denied() {
        let id = sample_identity();
        let resolver = MockProcExeResolver::new(vec![
            Err(std::io::Error::new(ErrorKind::PermissionDenied, "denied 1")),
            Err(std::io::Error::new(ErrorKind::PermissionDenied, "denied 2")),
            Err(std::io::Error::new(ErrorKind::PermissionDenied, "denied 3")),
        ]);
        let res = resolve_target_executable(&id, &resolver, || Ok(Some(id.clone())));
        assert_eq!(
            res,
            Ok(ExecutableResolutionResult::Failed(
                ExecutableResolutionErrorKind::PermissionDenied
            ))
        );
        assert_eq!(resolver.calls(), 3);

        let target = X11TargetIdentity {
            window_id: id.window_id,
            pid: id.pid,
            wm_class: id.wm_class.clone(),
            executable: None,
            resolution_error: Some(ExecutableResolutionErrorKind::PermissionDenied),
        };
        assert_eq!(
            validate_target(&target, None),
            Err(TargetClassificationError::UnsupportedTarget(
                "permission_denied".into()
            ))
        );
    }

    #[test]
    fn test_window_change_between_attempts_focus_mismatch() {
        let id = sample_identity();
        let resolver = MockProcExeResolver::new(vec![
            Err(std::io::Error::new(ErrorKind::NotFound, "transient")),
            Ok(PathBuf::from(CODEX_EXPECTED_EXECUTABLE)),
        ]);
        let check_call = Arc::new(AtomicUsize::new(0));
        let check_call_clone = Arc::clone(&check_call);
        let id_clone = id.clone();

        let res = resolve_target_executable(&id, &resolver, move || {
            let n = check_call_clone.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                // Перед первой повторной попыткой окно сменилось
                let mut changed = id_clone.clone();
                changed.window_id = 0x9999;
                Ok(Some(changed))
            } else {
                Ok(Some(id_clone.clone()))
            }
        });

        assert!(matches!(
            res,
            Err(TargetClassificationError::IdentityMismatch { .. })
        ));
        // Вторая попытка read_link не вызывается после обнаружения изменения идентичности
        assert_eq!(resolver.calls(), 1);
    }

    #[test]
    fn test_pid_change_between_attempts_focus_mismatch() {
        let id = sample_identity();
        let resolver = MockProcExeResolver::new(vec![
            Err(std::io::Error::new(ErrorKind::NotFound, "transient")),
            Ok(PathBuf::from(CODEX_EXPECTED_EXECUTABLE)),
        ]);
        let id_clone = id.clone();

        let res = resolve_target_executable(&id, &resolver, move || {
            let mut changed = id_clone.clone();
            changed.pid = Some(9999);
            Ok(Some(changed))
        });

        assert!(matches!(
            res,
            Err(TargetClassificationError::IdentityMismatch { .. })
        ));
        assert_eq!(resolver.calls(), 1);
    }

    #[test]
    fn test_wm_class_change_between_attempts_focus_mismatch() {
        let id = sample_identity();
        let resolver = MockProcExeResolver::new(vec![
            Err(std::io::Error::new(ErrorKind::NotFound, "transient")),
            Ok(PathBuf::from(CODEX_EXPECTED_EXECUTABLE)),
        ]);
        let id_clone = id.clone();

        let res = resolve_target_executable(&id, &resolver, move || {
            let mut changed = id_clone.clone();
            changed.wm_class = Some(("gedit".into(), "Gedit".into()));
            Ok(Some(changed))
        });

        assert!(matches!(
            res,
            Err(TargetClassificationError::IdentityMismatch { .. })
        ));
        assert_eq!(resolver.calls(), 1);
    }

    #[test]
    fn test_active_window_lost_between_attempts_focus_mismatch() {
        let id = sample_identity();
        let resolver = MockProcExeResolver::new(vec![
            Err(std::io::Error::new(ErrorKind::NotFound, "transient")),
            Ok(PathBuf::from(CODEX_EXPECTED_EXECUTABLE)),
        ]);

        let res = resolve_target_executable(&id, &resolver, || Ok(None));

        assert!(matches!(
            res,
            Err(TargetClassificationError::IdentityMismatch { .. })
        ));
        assert_eq!(resolver.calls(), 1);
    }

    #[test]
    fn test_identity_change_on_first_attempt_final_check() {
        let id = sample_identity();
        let resolver = MockProcExeResolver::new(vec![Ok(PathBuf::from(CODEX_EXPECTED_EXECUTABLE))]);
        let mut changed = id.clone();
        changed.window_id = 0x5555;

        let res = resolve_target_executable(&id, &resolver, move || Ok(Some(changed.clone())));
        assert!(matches!(
            res,
            Err(TargetClassificationError::IdentityMismatch { .. })
        ));
    }

    #[test]
    fn test_no_pid_returns_none_fail_closed() {
        let mut id = sample_identity();
        id.pid = None;
        let resolver = MockProcExeResolver::new(vec![Ok(PathBuf::from(CODEX_EXPECTED_EXECUTABLE))]);
        let res = resolve_target_executable(&id, &resolver, || Ok(Some(id.clone())));
        assert_eq!(res, Ok(ExecutableResolutionResult::NoPid));
        assert_eq!(resolver.calls(), 0);

        let target = X11TargetIdentity {
            window_id: id.window_id,
            pid: None,
            wm_class: id.wm_class.clone(),
            executable: None,
            resolution_error: None,
        };
        assert_eq!(
            validate_target(&target, None),
            Err(TargetClassificationError::UnsupportedTarget(
                "executable path unavailable".into()
            ))
        );
    }

    #[test]
    fn test_resolved_path_not_in_allowlist_unsupported_target() {
        let id = sample_identity();
        let resolver = MockProcExeResolver::new(vec![Ok(PathBuf::from("/usr/bin/bash"))]);
        let res = resolve_target_executable(&id, &resolver, || Ok(Some(id.clone()))).unwrap();
        assert_eq!(
            res,
            ExecutableResolutionResult::Resolved("/usr/bin/bash".into())
        );

        let target = X11TargetIdentity {
            window_id: id.window_id,
            pid: id.pid,
            wm_class: id.wm_class,
            executable: res.executable().map(str::to_string),
            resolution_error: None,
        };
        let val = validate_target(&target, Some(CODEX_EXPECTED_EXECUTABLE));
        assert!(matches!(
            val,
            Err(TargetClassificationError::UnsupportedTarget(exe)) if exe == "/usr/bin/bash"
        ));
    }

    #[test]
    fn test_diagnostic_error_kinds() {
        let resolver = MockProcExeResolver::with_proc_exists(
            vec![
                Err(std::io::Error::new(ErrorKind::NotFound, "not found")),
                Err(std::io::Error::new(ErrorKind::PermissionDenied, "denied")),
                Err(std::io::Error::new(ErrorKind::NotFound, "gone")),
            ],
            vec![true, true, false],
        );

        // /proc/<pid> существует, но ссылка не читается -> TransientSymlinkUnavailable
        let err1 = std::io::Error::new(ErrorKind::NotFound, "transient");
        assert_eq!(
            classify_fs_error(&resolver, 100, &err1),
            ExecutableResolutionErrorKind::TransientSymlinkUnavailable
        );

        // PermissionDenied -> PermissionDenied
        let err2 = std::io::Error::new(ErrorKind::PermissionDenied, "denied");
        assert_eq!(
            classify_fs_error(&resolver, 100, &err2),
            ExecutableResolutionErrorKind::PermissionDenied
        );

        // /proc/<pid> не существует -> ProcessDisappeared
        let resolver_gone = MockProcExeResolver::with_proc_exists(
            vec![Err(std::io::Error::new(ErrorKind::NotFound, "gone"))],
            vec![false],
        );
        let _ = resolver_gone.read_exe_link(100);
        let err3 = std::io::Error::new(ErrorKind::NotFound, "gone");
        assert_eq!(
            classify_fs_error(&resolver_gone, 100, &err3),
            ExecutableResolutionErrorKind::ProcessDisappeared
        );
    }

    #[test]
    fn test_total_budget_exhaustion() {
        let id = sample_identity();
        let resolver = MockProcExeResolver::new(vec![
            Err(std::io::Error::new(ErrorKind::NotFound, "err 1")),
            Err(std::io::Error::new(ErrorKind::NotFound, "err 2")),
            Ok(PathBuf::from(CODEX_EXPECTED_EXECUTABLE)),
        ]);

        // Бюджет равен 0 мс: после первой неудачной попытки повторы не выполняются
        let res = resolve_target_executable_with_budget(
            &id,
            &resolver,
            || Ok(Some(id.clone())),
            2,
            Duration::from_millis(50),
            Duration::ZERO,
        );
        assert_eq!(
            res,
            Ok(ExecutableResolutionResult::Failed(
                ExecutableResolutionErrorKind::TransientSymlinkUnavailable
            ))
        );
        assert_eq!(resolver.calls(), 1);
    }

    #[test]
    fn test_validate_target_with_fallback_scenarios() {
        let expected_exe = CODEX_EXPECTED_EXECUTABLE;
        let fallback_wm = ("chatgpt (/opt/example/.config/Codex)", "Chatgpt");
        let resolver = MockProcExeResolver::with_uids(vec![], Ok(1000), Ok(1000));

        let stop_target = X11TargetIdentity {
            window_id: 0x100,
            pid: Some(5000),
            wm_class: Some((fallback_wm.0.into(), fallback_wm.1.into())),
            executable: None,
            resolution_error: Some(ExecutableResolutionErrorKind::PermissionDenied),
        };

        // 1. Exact readable executable: always succeeds with ExactExecutable
        let exact_target = X11TargetIdentity {
            window_id: 0x100,
            pid: Some(5000),
            wm_class: Some((fallback_wm.0.into(), fallback_wm.1.into())),
            executable: Some(expected_exe.into()),
            resolution_error: None,
        };
        let res = validate_target_with_fallback(
            &exact_target,
            Some(expected_exe),
            Some(fallback_wm),
            Some(&stop_target),
            &resolver,
        );
        assert_eq!(res, Ok(TargetAuthorization::ExactExecutable));

        // 2. Readable wrong executable: fails without fallback even if WM_CLASS matches
        let wrong_exe_target = X11TargetIdentity {
            window_id: 0x100,
            pid: Some(5000),
            wm_class: Some((fallback_wm.0.into(), fallback_wm.1.into())),
            executable: Some("/usr/bin/bash".into()),
            resolution_error: None,
        };
        let res = validate_target_with_fallback(
            &wrong_exe_target,
            Some(expected_exe),
            Some(fallback_wm),
            Some(&stop_target),
            &resolver,
        );
        assert_eq!(
            res,
            Err(TargetClassificationError::UnsupportedTarget(
                "/usr/bin/bash".into()
            ))
        );

        // 3. PermissionDenied fallback PASS: exact WM_CLASS + same UID + stable identity
        let fallback_ok_target = X11TargetIdentity {
            window_id: 0x100,
            pid: Some(5000),
            wm_class: Some((fallback_wm.0.into(), fallback_wm.1.into())),
            executable: None,
            resolution_error: Some(ExecutableResolutionErrorKind::PermissionDenied),
        };
        let res = validate_target_with_fallback(
            &fallback_ok_target,
            Some(expected_exe),
            Some(fallback_wm),
            Some(&stop_target),
            &resolver,
        );
        assert_eq!(res, Ok(TargetAuthorization::StructuralFallback));

        // 4. Fallback disabled when unconfigured: returns permission_denied error
        let res = validate_target_with_fallback(
            &fallback_ok_target,
            Some(expected_exe),
            None,
            Some(&stop_target),
            &resolver,
        );
        assert_eq!(
            res,
            Err(TargetClassificationError::UnsupportedTarget(
                "permission_denied".into()
            ))
        );

        // 5. Fallback disabled when empty string configured
        let res = validate_target_with_fallback(
            &fallback_ok_target,
            Some(expected_exe),
            Some(("", "Chatgpt")),
            Some(&stop_target),
            &resolver,
        );
        assert_eq!(
            res,
            Err(TargetClassificationError::UnsupportedTarget(
                "permission_denied".into()
            ))
        );

        // 6. Missing stop target: fail-closed
        let res = validate_target_with_fallback(
            &fallback_ok_target,
            Some(expected_exe),
            Some(fallback_wm),
            None,
            &resolver,
        );
        assert!(matches!(
            res,
            Err(TargetClassificationError::UnsupportedTarget(msg)) if msg.contains("missing stop target")
        ));

        // 7. Stop/initial mismatch (window_id): fail-closed
        let mismatched_stop = X11TargetIdentity {
            window_id: 0x200,
            pid: Some(5000),
            wm_class: Some((fallback_wm.0.into(), fallback_wm.1.into())),
            executable: None,
            resolution_error: Some(ExecutableResolutionErrorKind::PermissionDenied),
        };
        let res = validate_target_with_fallback(
            &fallback_ok_target,
            Some(expected_exe),
            Some(fallback_wm),
            Some(&mismatched_stop),
            &resolver,
        );
        assert!(matches!(
            res,
            Err(TargetClassificationError::IdentityMismatch { .. })
        ));

        // 8. Stop/initial mismatch (pid): fail-closed
        let mismatched_pid_stop = X11TargetIdentity {
            window_id: 0x100,
            pid: Some(5001),
            wm_class: Some((fallback_wm.0.into(), fallback_wm.1.into())),
            executable: None,
            resolution_error: Some(ExecutableResolutionErrorKind::PermissionDenied),
        };
        let res = validate_target_with_fallback(
            &fallback_ok_target,
            Some(expected_exe),
            Some(fallback_wm),
            Some(&mismatched_pid_stop),
            &resolver,
        );
        assert!(matches!(
            res,
            Err(TargetClassificationError::IdentityMismatch { .. })
        ));

        // 9. Missing PID: fail-closed
        let no_pid_target = X11TargetIdentity {
            window_id: 0x100,
            pid: None,
            wm_class: Some((fallback_wm.0.into(), fallback_wm.1.into())),
            executable: None,
            resolution_error: Some(ExecutableResolutionErrorKind::PermissionDenied),
        };
        let res = validate_target_with_fallback(
            &no_pid_target,
            Some(expected_exe),
            Some(fallback_wm),
            Some(&no_pid_target),
            &resolver,
        );
        assert!(matches!(
            res,
            Err(TargetClassificationError::UnsupportedTarget(msg)) if msg.contains("pid > 0")
        ));

        // 10. PID == 0: fail-closed
        let zero_pid_target = X11TargetIdentity {
            window_id: 0x100,
            pid: Some(0),
            wm_class: Some((fallback_wm.0.into(), fallback_wm.1.into())),
            executable: None,
            resolution_error: Some(ExecutableResolutionErrorKind::PermissionDenied),
        };
        let res = validate_target_with_fallback(
            &zero_pid_target,
            Some(expected_exe),
            Some(fallback_wm),
            Some(&zero_pid_target),
            &resolver,
        );
        assert!(matches!(
            res,
            Err(TargetClassificationError::UnsupportedTarget(msg)) if msg.contains("pid > 0")
        ));

        // 11. Different UID: fail-closed
        let diff_uid_resolver = MockProcExeResolver::with_uids(vec![], Ok(1001), Ok(1000));
        let res = validate_target_with_fallback(
            &fallback_ok_target,
            Some(expected_exe),
            Some(fallback_wm),
            Some(&stop_target),
            &diff_uid_resolver,
        );
        assert!(matches!(
            res,
            Err(TargetClassificationError::UnsupportedTarget(msg)) if msg.contains("does not match daemon uid")
        ));

        // 12. Cannot determine process UID: fail-closed
        let err_uid_resolver = MockProcExeResolver::with_uids(
            vec![],
            Err(std::io::Error::new(ErrorKind::NotFound, "gone")),
            Ok(1000),
        );
        let res = validate_target_with_fallback(
            &fallback_ok_target,
            Some(expected_exe),
            Some(fallback_wm),
            Some(&stop_target),
            &err_uid_resolver,
        );
        assert!(matches!(
            res,
            Err(TargetClassificationError::UnsupportedTarget(msg)) if msg.contains("cannot determine process uid")
        ));

        // 13. Wrong WM_CLASS instance: fail-closed
        let wrong_inst_target = X11TargetIdentity {
            window_id: 0x100,
            pid: Some(5000),
            wm_class: Some(("wrong_instance".into(), fallback_wm.1.into())),
            executable: None,
            resolution_error: Some(ExecutableResolutionErrorKind::PermissionDenied),
        };
        let res = validate_target_with_fallback(
            &wrong_inst_target,
            Some(expected_exe),
            Some(fallback_wm),
            Some(&wrong_inst_target),
            &resolver,
        );
        assert!(matches!(
            res,
            Err(TargetClassificationError::UnsupportedTarget(msg)) if msg.contains("wm_class")
        ));

        // 14. Wrong WM_CLASS class: fail-closed
        let wrong_cls_target = X11TargetIdentity {
            window_id: 0x100,
            pid: Some(5000),
            wm_class: Some((fallback_wm.0.into(), "WrongClass".into())),
            executable: None,
            resolution_error: Some(ExecutableResolutionErrorKind::PermissionDenied),
        };
        let res = validate_target_with_fallback(
            &wrong_cls_target,
            Some(expected_exe),
            Some(fallback_wm),
            Some(&wrong_cls_target),
            &resolver,
        );
        assert!(matches!(
            res,
            Err(TargetClassificationError::UnsupportedTarget(msg)) if msg.contains("wm_class")
        ));

        // 15. Missing WM_CLASS: fail-closed
        let no_class_target = X11TargetIdentity {
            window_id: 0x100,
            pid: Some(5000),
            wm_class: None,
            executable: None,
            resolution_error: Some(ExecutableResolutionErrorKind::PermissionDenied),
        };
        let res = validate_target_with_fallback(
            &no_class_target,
            Some(expected_exe),
            Some(fallback_wm),
            Some(&no_class_target),
            &resolver,
        );
        assert!(matches!(
            res,
            Err(TargetClassificationError::UnsupportedTarget(msg)) if msg.contains("missing wm_class")
        ));

        // 16. NotFound / ProcessDisappeared: fail-closed without fallback
        let disappeared_target = X11TargetIdentity {
            window_id: 0x100,
            pid: Some(5000),
            wm_class: Some((fallback_wm.0.into(), fallback_wm.1.into())),
            executable: None,
            resolution_error: Some(ExecutableResolutionErrorKind::ProcessDisappeared),
        };
        let res = validate_target_with_fallback(
            &disappeared_target,
            Some(expected_exe),
            Some(fallback_wm),
            Some(&disappeared_target),
            &resolver,
        );
        assert_eq!(
            res,
            Err(TargetClassificationError::UnsupportedTarget(
                "process_disappeared".into()
            ))
        );

        // 17. TransientSymlinkUnavailable / Generic I/O: fail-closed without fallback
        let transient_target = X11TargetIdentity {
            window_id: 0x100,
            pid: Some(5000),
            wm_class: Some((fallback_wm.0.into(), fallback_wm.1.into())),
            executable: None,
            resolution_error: Some(ExecutableResolutionErrorKind::TransientSymlinkUnavailable),
        };
        let res = validate_target_with_fallback(
            &transient_target,
            Some(expected_exe),
            Some(fallback_wm),
            Some(&transient_target),
            &resolver,
        );
        assert_eq!(
            res,
            Err(TargetClassificationError::UnsupportedTarget(
                "transient_symlink_unavailable".into()
            ))
        );
    }
}
