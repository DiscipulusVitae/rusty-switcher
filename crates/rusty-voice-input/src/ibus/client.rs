use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const DEFAULT_IBUS_SOCKET_PATH: &str = "/tmp/rusty_voice_ibus.sock";
pub const DEFAULT_IPC_TIMEOUT: Duration = Duration::from_millis(2_000);
pub const ENGINE_HELPER_SCRIPT: &str = include_str!("engine_helper.py");

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct IBusEngineStatus {
    pub enabled: bool,
    pub has_focus: bool,
    pub focus_in_count: usize,
    pub focus_out_count: usize,
    pub epoch: usize,
    pub key_events_passed: usize,
    pub object_path: Option<String>,
    pub engines: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct IBusPeerAttribution {
    #[serde(default)]
    pub command_type: Option<String>,
    #[serde(default)]
    pub peer_pid: Option<u32>,
    #[serde(default)]
    pub peer_uid: Option<u32>,
    #[serde(default)]
    pub peer_gid: Option<u32>,
    #[serde(default)]
    pub helper_pid: Option<u32>,
    #[serde(default)]
    pub connection_id: Option<String>,
    #[serde(default)]
    pub protocol_version: Option<u32>,
    #[serde(default)]
    pub peer_executable: Option<String>,
    #[serde(default)]
    pub peer_executable_hash: Option<String>,
    #[serde(default)]
    pub parent_pid: Option<u32>,
    #[serde(default)]
    pub parent_executable: Option<String>,
    #[serde(default)]
    pub service_lineage: Option<String>,
    #[serde(default)]
    pub operation_id: Option<String>,
    #[serde(default)]
    pub timestamp: Option<f64>,
}

impl IBusPeerAttribution {
    pub fn timestamp_ms(&self) -> Option<u64> {
        self.timestamp.map(|t| (t * 1000.0) as u64)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum IBusCommandPath {
    Correlated,
    LegacyExpectedState,
    LegacyUtf8,
    Status,
    Handshake,
    Ping,
    Activate,
    Restore,
    Deactivate,
    Quit,
    Unknown,
}

impl IBusCommandPath {
    pub fn classify(command_line: &str) -> Self {
        let trimmed = command_line.trim_start();
        if trimmed.starts_with("COMMIT_CORRELATED ") {
            Self::Correlated
        } else if trimmed.starts_with("COMMIT_WITH_EXPECTED_STATE ") {
            Self::LegacyExpectedState
        } else if trimmed.starts_with("COMMIT_UTF8 ") {
            Self::LegacyUtf8
        } else if trimmed == "STATUS" || trimmed.starts_with("STATUS ") {
            Self::Status
        } else if trimmed == "HANDSHAKE" || trimmed.starts_with("HANDSHAKE ") {
            Self::Handshake
        } else if trimmed == "PING" || trimmed.starts_with("PING ") {
            Self::Ping
        } else if trimmed == "ACTIVATE" || trimmed.starts_with("ACTIVATE ") {
            Self::Activate
        } else if trimmed == "RESTORE" || trimmed.starts_with("RESTORE ") {
            Self::Restore
        } else if trimmed == "DEACTIVATE" || trimmed.starts_with("DEACTIVATE ") {
            Self::Deactivate
        } else if trimmed == "QUIT" || trimmed.starts_with("QUIT ") {
            Self::Quit
        } else {
            Self::Unknown
        }
    }

    pub fn is_legacy_commit(&self) -> bool {
        matches!(self, Self::LegacyExpectedState | Self::LegacyUtf8)
    }

    pub fn is_correlated_commit(&self) -> bool {
        matches!(self, Self::Correlated)
    }

    pub fn default_operation_id(&self) -> Option<&'static str> {
        match self {
            Self::LegacyExpectedState => Some("legacy-expected"),
            Self::LegacyUtf8 => Some("legacy-utf8"),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IBusCommitResult {
    pub ok: bool,
    pub committed_chars: usize,
    pub object_path: Option<String>,
    pub error: Option<String>,
    #[serde(default)]
    pub helper_pid: Option<u32>,
    #[serde(default)]
    pub engine_generation: Option<usize>,
    #[serde(default)]
    pub invocation_ordinal: Option<usize>,
    #[serde(default)]
    pub operation_id: Option<String>,
    #[serde(default)]
    pub commit_duration_ms: Option<u64>,
    #[serde(default)]
    pub attribution: Option<IBusPeerAttribution>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IBusHelperCapabilities {
    pub ok: bool,
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub pid: Option<u32>,
    #[serde(default)]
    pub engine: Option<String>,
}

impl IBusHelperCapabilities {
    pub fn has_correlation(&self) -> bool {
        self.version >= 2 || self.capabilities.iter().any(|c| c == "correlation_v1")
    }
}

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum IBusClientError {
    #[error("IBus helper IPC connection failed: {0}")]
    ConnectionFailed(String),
    #[error("IBus helper IPC timeout: {0}")]
    Timeout(String),
    #[error("IBus helper command failed: {0}")]
    CommandFailed(String),
    #[error("IBus helper reported error: {0}")]
    HelperError(String),
}

pub trait IBusClient: Send + Sync {
    fn status(&self) -> Result<IBusEngineStatus, IBusClientError>;
    fn activate(&self) -> Result<(), IBusClientError>;
    fn restore_engine(&self, engine: &str) -> Result<(), IBusClientError>;
    fn get_current_engine(&self) -> Result<String, IBusClientError>;
    fn commit_utf8(&self, text: &str) -> Result<IBusCommitResult, IBusClientError>;
    fn commit_with_expected_state(
        &self,
        expected_path: &str,
        text: &str,
    ) -> Result<IBusCommitResult, IBusClientError>;
    fn ping(&self) -> Result<bool, IBusClientError>;

    fn handshake(&self) -> Result<IBusHelperCapabilities, IBusClientError> {
        Ok(IBusHelperCapabilities {
            ok: true,
            version: 2,
            capabilities: vec!["correlation_v1".into()],
            pid: Some(std::process::id()),
            engine: Some("rusty-voice-delivery".into()),
        })
    }

    fn commit_correlated(
        &self,
        expected_path: &str,
        operation_id: &str,
        text: &str,
    ) -> Result<IBusCommitResult, IBusClientError> {
        let _ = operation_id;
        self.commit_with_expected_state(expected_path, text)
    }
}

#[derive(Debug, Clone)]
pub struct SocketIBusClient {
    socket_path: PathBuf,
    timeout: Duration,
}

impl Default for SocketIBusClient {
    fn default() -> Self {
        Self::with_default_path()
    }
}

impl SocketIBusClient {
    pub fn with_default_path() -> Self {
        Self::new(PathBuf::from(DEFAULT_IBUS_SOCKET_PATH), DEFAULT_IPC_TIMEOUT)
    }

    pub fn new(socket_path: impl Into<PathBuf>, timeout: Duration) -> Self {
        Self {
            socket_path: socket_path.into(),
            timeout,
        }
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    fn send_command(&self, command: &str) -> Result<serde_json::Value, IBusClientError> {
        let mut stream = UnixStream::connect(&self.socket_path).map_err(|e| {
            IBusClientError::ConnectionFailed(format!(
                "failed to connect to socket {:?}: {e}",
                self.socket_path
            ))
        })?;

        stream
            .set_read_timeout(Some(self.timeout))
            .map_err(|e| IBusClientError::Timeout(e.to_string()))?;
        stream
            .set_write_timeout(Some(self.timeout))
            .map_err(|e| IBusClientError::Timeout(e.to_string()))?;

        writeln!(stream, "{command}").map_err(|e| {
            IBusClientError::CommandFailed(format!("failed to send command to IBus helper: {e}"))
        })?;

        let mut reader = BufReader::new(stream);
        let mut response_line = String::new();
        reader.read_line(&mut response_line).map_err(|e| {
            if e.kind() == std::io::ErrorKind::TimedOut
                || e.kind() == std::io::ErrorKind::WouldBlock
            {
                IBusClientError::Timeout(format!("read timed out after {:?}", self.timeout))
            } else {
                IBusClientError::CommandFailed(format!(
                    "failed to read response from IBus helper: {e}"
                ))
            }
        })?;

        let val: serde_json::Value = serde_json::from_str(&response_line).map_err(|e| {
            IBusClientError::CommandFailed(format!("invalid JSON from helper: {e}"))
        })?;

        Ok(val)
    }
}

impl IBusClient for SocketIBusClient {
    fn status(&self) -> Result<IBusEngineStatus, IBusClientError> {
        let val = self.send_command("STATUS")?;
        let enabled = val["enabled"].as_bool().unwrap_or(false);
        let has_focus = val["has_focus"].as_bool().unwrap_or(false);
        let focus_in_count = val["focus_in_count"].as_u64().unwrap_or(0) as usize;
        let focus_out_count = val["focus_out_count"].as_u64().unwrap_or(0) as usize;
        let epoch = val["epoch"].as_u64().unwrap_or(0) as usize;
        let key_events_passed = val["key_events_passed"].as_u64().unwrap_or(0) as usize;
        let object_path = val["object_path"].as_str().map(str::to_string);
        let engines = val["engines"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();

        Ok(IBusEngineStatus {
            enabled,
            has_focus,
            focus_in_count,
            focus_out_count,
            epoch,
            key_events_passed,
            object_path,
            engines,
        })
    }

    fn activate(&self) -> Result<(), IBusClientError> {
        let val = self.send_command("ACTIVATE")?;
        if val["ok"].as_bool().unwrap_or(false) {
            Ok(())
        } else {
            let err = val["error"].as_str().unwrap_or("activation failed");
            Err(IBusClientError::HelperError(err.to_string()))
        }
    }

    fn restore_engine(&self, engine: &str) -> Result<(), IBusClientError> {
        let cmd = format!("RESTORE {engine}");
        let val = self.send_command(&cmd)?;
        if val["ok"].as_bool().unwrap_or(false) {
            Ok(())
        } else {
            let err = val["error"].as_str().unwrap_or("restore failed");
            Err(IBusClientError::HelperError(err.to_string()))
        }
    }

    fn get_current_engine(&self) -> Result<String, IBusClientError> {
        let val = self.send_command("GET_CURRENT_ENGINE")?;
        if let Some(engine) = val["engine"].as_str() {
            Ok(engine.to_string())
        } else {
            Err(IBusClientError::HelperError(
                "failed to get current engine".to_string(),
            ))
        }
    }

    fn commit_utf8(&self, text: &str) -> Result<IBusCommitResult, IBusClientError> {
        let cmd = format!("COMMIT_UTF8 {text}");
        let val = self.send_command(&cmd)?;
        let ok = val["ok"].as_bool().unwrap_or(false);
        let committed_chars = val["committed_chars"].as_u64().unwrap_or(0) as usize;
        let object_path = val["object_path"].as_str().map(str::to_string);
        let error = val["error"].as_str().map(str::to_string);
        let helper_pid = val["helper_pid"].as_u64().map(|p| p as u32);
        let engine_generation = val["engine_generation"].as_u64().map(|g| g as usize);
        let invocation_ordinal = val["invocation_ordinal"].as_u64().map(|o| o as usize);
        let operation_id = val["operation_id"].as_str().map(str::to_string);
        let commit_duration_ms = val["commit_duration_ms"].as_u64();
        let attribution =
            serde_json::from_value::<IBusPeerAttribution>(val["attribution"].clone()).ok();

        Ok(IBusCommitResult {
            ok,
            committed_chars,
            object_path,
            error,
            helper_pid,
            engine_generation,
            invocation_ordinal,
            operation_id,
            commit_duration_ms,
            attribution,
        })
    }

    fn commit_with_expected_state(
        &self,
        expected_path: &str,
        text: &str,
    ) -> Result<IBusCommitResult, IBusClientError> {
        let cmd = format!("COMMIT_WITH_EXPECTED_STATE {expected_path} {text}");
        let val = self.send_command(&cmd)?;
        let ok = val["ok"].as_bool().unwrap_or(false);
        let committed_chars = val["committed_chars"].as_u64().unwrap_or(0) as usize;
        let object_path = val["object_path"].as_str().map(str::to_string);
        let error = val["error"].as_str().map(str::to_string);
        let helper_pid = val["helper_pid"].as_u64().map(|p| p as u32);
        let engine_generation = val["engine_generation"].as_u64().map(|g| g as usize);
        let invocation_ordinal = val["invocation_ordinal"].as_u64().map(|o| o as usize);
        let operation_id = val["operation_id"].as_str().map(str::to_string);
        let commit_duration_ms = val["commit_duration_ms"].as_u64();
        let attribution =
            serde_json::from_value::<IBusPeerAttribution>(val["attribution"].clone()).ok();

        Ok(IBusCommitResult {
            ok,
            committed_chars,
            object_path,
            error,
            helper_pid,
            engine_generation,
            invocation_ordinal,
            operation_id,
            commit_duration_ms,
            attribution,
        })
    }

    fn commit_correlated(
        &self,
        expected_path: &str,
        operation_id: &str,
        text: &str,
    ) -> Result<IBusCommitResult, IBusClientError> {
        let cmd = format!("COMMIT_CORRELATED {expected_path} {operation_id} {text}");
        let val = self.send_command(&cmd)?;
        let ok = val["ok"].as_bool().unwrap_or(false);
        let committed_chars = val["committed_chars"].as_u64().unwrap_or(0) as usize;
        let object_path = val["object_path"].as_str().map(str::to_string);
        let error = val["error"].as_str().map(str::to_string);
        let helper_pid = val["helper_pid"].as_u64().map(|p| p as u32);
        let engine_generation = val["engine_generation"].as_u64().map(|g| g as usize);
        let invocation_ordinal = val["invocation_ordinal"].as_u64().map(|o| o as usize);
        let operation_id = val["operation_id"].as_str().map(str::to_string);
        let commit_duration_ms = val["commit_duration_ms"].as_u64();
        let attribution =
            serde_json::from_value::<IBusPeerAttribution>(val["attribution"].clone()).ok();

        Ok(IBusCommitResult {
            ok,
            committed_chars,
            object_path,
            error,
            helper_pid,
            engine_generation,
            invocation_ordinal,
            operation_id,
            commit_duration_ms,
            attribution,
        })
    }

    fn handshake(&self) -> Result<IBusHelperCapabilities, IBusClientError> {
        let val = self.send_command("HANDSHAKE")?;
        let ok = val["ok"].as_bool().unwrap_or(false);
        if !ok {
            let err = val["error"].as_str().unwrap_or("handshake rejected");
            return Err(IBusClientError::HelperError(format!(
                "IBus helper handshake failed: {err}"
            )));
        }
        let caps: IBusHelperCapabilities = serde_json::from_value(val)
            .map_err(|e| IBusClientError::CommandFailed(format!("invalid handshake JSON: {e}")))?;
        if !caps.has_correlation() {
            return Err(IBusClientError::HelperError(
                "IBus helper lacks correlation_v1 capability (fail-closed)".into(),
            ));
        }
        Ok(caps)
    }

    fn ping(&self) -> Result<bool, IBusClientError> {
        match self.send_command("PING") {
            Ok(val) => Ok(val["ok"].as_bool().unwrap_or(false)),
            Err(e) => Err(e),
        }
    }
}

#[derive(Debug)]
pub struct IBusHelperHandle {
    child: Option<Child>,
    socket_path: PathBuf,
}

impl IBusHelperHandle {
    pub fn new_external(socket_path: PathBuf) -> Self {
        Self {
            child: None,
            socket_path,
        }
    }

    pub fn new_spawned(child: Child, socket_path: PathBuf) -> Self {
        Self {
            child: Some(child),
            socket_path,
        }
    }

    pub fn is_spawned(&self) -> bool {
        self.child.is_some()
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    pub fn child_mut(&mut self) -> Option<&mut Child> {
        self.child.as_mut()
    }

    pub fn take_child(&mut self) -> Option<Child> {
        self.child.take()
    }

    pub fn is_alive(&mut self) -> bool {
        match self.child.as_mut() {
            Some(c) => matches!(c.try_wait(), Ok(None)),
            None => {
                let client =
                    SocketIBusClient::new(self.socket_path.clone(), Duration::from_millis(300));
                client.ping().is_ok()
            }
        }
    }

    pub fn shutdown(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
            if self.socket_path.exists() {
                let _ = std::fs::remove_file(&self.socket_path);
            }
        }
    }

    pub fn restart_if_owned(
        &mut self,
        engine_name: &str,
        default_restore: &str,
        readiness_timeout: Duration,
        custom_script_path: Option<&Path>,
    ) -> Result<(), IBusClientError> {
        if self.child.is_none() {
            return Err(IBusClientError::HelperError(
                "cannot restart external IBus helper not owned by this daemon (fail-closed)".into(),
            ));
        }
        self.shutdown();
        let mut handle = IBusEngineProcess::ensure_helper_running_bounded(
            &self.socket_path,
            engine_name,
            default_restore,
            readiness_timeout,
            custom_script_path,
        )?;
        self.child = handle.take_child();
        Ok(())
    }
}

impl Drop for IBusHelperHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

pub struct IBusEngineProcess;

impl IBusEngineProcess {
    /// Bounded/idempotently обеспечивает зарегистрированный IBus engine helper и удерживает spawned child живым.
    /// При недоступном IBus fail closed с диагностикой, не оставляя orphan helper/socket.
    pub fn ensure_helper_running(
        socket_path: &Path,
        engine_name: &str,
        default_restore: &str,
    ) -> Result<IBusHelperHandle, IBusClientError> {
        Self::ensure_helper_running_bounded(
            socket_path,
            engine_name,
            default_restore,
            Duration::from_millis(5_000),
            None,
        )
    }

    pub fn ensure_helper_running_bounded(
        socket_path: &Path,
        engine_name: &str,
        default_restore: &str,
        readiness_timeout: Duration,
        custom_script_path: Option<&Path>,
    ) -> Result<IBusHelperHandle, IBusClientError> {
        let client = SocketIBusClient::new(socket_path.to_path_buf(), Duration::from_millis(300));
        if matches!(client.ping(), Ok(true)) {
            match client.handshake() {
                Ok(caps) if caps.has_correlation() => {
                    return Ok(IBusHelperHandle::new_external(socket_path.to_path_buf()));
                }
                Ok(caps) => {
                    return Err(IBusClientError::HelperError(format!(
                        "existing IBus helper lacks correlation_v1 capability (fail-closed, caps={:?})",
                        caps.capabilities
                    )));
                }
                Err(e) => {
                    return Err(IBusClientError::HelperError(format!(
                        "existing IBus helper handshake failed (fail-closed): {e}"
                    )));
                }
            }
        }

        // Stale socket cleanup: remove dead socket before spawning
        if socket_path.exists() {
            let _ = std::fs::remove_file(socket_path);
        }

        let helper_script_path = match custom_script_path {
            Some(p) => p.to_path_buf(),
            None => {
                let p = std::env::temp_dir().join("rusty_voice_ibus_helper.py");
                std::fs::write(&p, ENGINE_HELPER_SCRIPT).map_err(|e| {
                    IBusClientError::ConnectionFailed(format!(
                        "failed to materialize IBus helper script at {:?}: {e}",
                        p
                    ))
                })?;
                p
            }
        };

        let mut child = Command::new("python3")
            .arg(&helper_script_path)
            .arg("--socket-path")
            .arg(socket_path)
            .arg("--engine-name")
            .arg(engine_name)
            .arg("--default-restore")
            .arg(default_restore)
            .env("PYTHONUNBUFFERED", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| {
                if socket_path.exists() {
                    let _ = std::fs::remove_file(socket_path);
                }
                IBusClientError::ConnectionFailed(format!("failed to spawn python helper: {e}"))
            })?;

        let stderr_pipe = child.stderr.take();
        let stderr_lines = Arc::new(Mutex::new(Vec::new()));
        let stderr_lines_clone = Arc::clone(&stderr_lines);
        let reader_thread = stderr_pipe.map(|pipe| {
            std::thread::spawn(move || {
                let reader = BufReader::new(pipe);
                for line in reader.lines().map_while(Result::ok) {
                    eprintln!("{line}");
                    if let Ok(mut lock) = stderr_lines_clone.lock() {
                        if lock.len() < 50 {
                            lock.push(line);
                        }
                    }
                }
            })
        });

        let start = std::time::Instant::now();
        let mut ready = false;
        let mut last_handshake_err = None;

        while start.elapsed() < readiness_timeout {
            match child.try_wait() {
                Ok(Some(status)) => {
                    if let Some(t) = reader_thread {
                        let _ = t.join();
                    }
                    let stderr_msg = stderr_lines
                        .lock()
                        .map(|l| l.join("\n"))
                        .unwrap_or_default();
                    let stderr_trimmed = stderr_msg.trim();
                    if socket_path.exists() {
                        let _ = std::fs::remove_file(socket_path);
                    }
                    return Err(IBusClientError::HelperError(format!(
                        "IBus engine helper exited prematurely with status {status}: {stderr_trimmed}"
                    )));
                }
                Ok(None) => {
                    if matches!(client.ping(), Ok(true)) {
                        match client.handshake() {
                            Ok(caps) if caps.has_correlation() => {
                                ready = true;
                                break;
                            }
                            Ok(caps) => {
                                let _ = child.kill();
                                let _ = child.wait();
                                if let Some(t) = reader_thread {
                                    let _ = t.join();
                                }
                                if socket_path.exists() {
                                    let _ = std::fs::remove_file(socket_path);
                                }
                                return Err(IBusClientError::HelperError(format!(
                                    "IBus helper lacks correlation_v1 capability (fail-closed, got: {:?})",
                                    caps.capabilities
                                )));
                            }
                            Err(e) => {
                                last_handshake_err = Some(e.to_string());
                            }
                        }
                    }
                }
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    if let Some(t) = reader_thread {
                        let _ = t.join();
                    }
                    if socket_path.exists() {
                        let _ = std::fs::remove_file(socket_path);
                    }
                    return Err(IBusClientError::HelperError(format!(
                        "error waiting on IBus engine helper: {e}"
                    )));
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }

        if !ready {
            let _ = child.kill();
            let _ = child.wait();
            if let Some(t) = reader_thread {
                let _ = t.join();
            }
            let stderr_msg = stderr_lines
                .lock()
                .map(|l| l.join("\n"))
                .unwrap_or_default();
            let stderr_trimmed = stderr_msg.trim();
            if socket_path.exists() {
                let _ = std::fs::remove_file(socket_path);
            }
            let detail = if let Some(err) = last_handshake_err {
                format!("handshake error: {err}")
            } else if !stderr_trimmed.is_empty() {
                stderr_trimmed.to_string()
            } else {
                "socket not ready within timeout".to_string()
            };
            return Err(IBusClientError::Timeout(format!(
                "timed out waiting for IBus helper socket readiness (process killed, socket cleaned up): {detail}"
            )));
        }

        Ok(IBusHelperHandle::new_spawned(
            child,
            socket_path.to_path_buf(),
        ))
    }
}

pub fn probe_ibus_helper_readiness(config: &crate::IBusConfig) -> (String, bool) {
    if !config.enabled {
        return ("disabled in configuration".to_string(), true);
    }
    let socket_path = config
        .socket_path
        .clone()
        .unwrap_or_else(|| PathBuf::from(DEFAULT_IBUS_SOCKET_PATH));
    if !socket_path.exists() {
        return (
            format!("UNAVAILABLE (socket absent: {})", socket_path.display()),
            false,
        );
    }
    let client = SocketIBusClient::new(socket_path, Duration::from_millis(300));
    match client.ping() {
        Ok(true) => match client.handshake() {
            Ok(caps) if caps.has_correlation() => (
                format!(
                    "OK (ready, version={}, capabilities={:?})",
                    caps.version, caps.capabilities
                ),
                true,
            ),
            Ok(caps) => (
                format!(
                    "FAIL (incompatible handshake: lacks correlation_v1 capability, caps={:?})",
                    caps.capabilities
                ),
                false,
            ),
            Err(e) => (format!("FAIL (handshake failed: {e})"), false),
        },
        Ok(false) => ("FAIL (ping returned ok: false)".to_string(), false),
        Err(e) => (format!("FAIL (ping failed: {e})"), false),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MockIBusClientBehavior {
    Success,
    ActivationError(String),
    ActivationTimeout,
    CommitError(String),
    CommitTimeout,
    StaleFocus(String),
    NotFocused,
    Disabled,
    RestoreError(String),
    RestoreTimeout,
    EpochMismatch(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MockCommitInvocation {
    pub object_path: String,
    pub operation_id: String,
    pub text_len: usize,
    pub ordinal: usize,
}

#[derive(Debug, Clone)]
pub struct MockIBusClient {
    pub behavior: Arc<Mutex<MockIBusClientBehavior>>,
    pub current_engine: Arc<Mutex<String>>,
    pub status: Arc<Mutex<IBusEngineStatus>>,
    pub activations: Arc<AtomicUsize>,
    pub restorations: Arc<Mutex<Vec<String>>>,
    pub commits: Arc<Mutex<Vec<(String, String)>>>,
    pub invocations: Arc<Mutex<Vec<MockCommitInvocation>>>,
    pub invocation_counter: Arc<AtomicUsize>,
    pub key_events_passed: Arc<AtomicUsize>,
    pub status_call_count: Arc<AtomicUsize>,
}

impl Default for MockIBusClient {
    fn default() -> Self {
        Self::new(MockIBusClientBehavior::Success)
    }
}

impl MockIBusClient {
    pub fn new(behavior: MockIBusClientBehavior) -> Self {
        let status = IBusEngineStatus {
            enabled: true,
            has_focus: true,
            focus_in_count: 1,
            focus_out_count: 0,
            epoch: 1,
            key_events_passed: 0,
            object_path: Some("/org/freedesktop/IBus/Engine/1".into()),
            engines: vec!["/org/freedesktop/IBus/Engine/1".into()],
        };

        Self {
            behavior: Arc::new(Mutex::new(behavior)),
            current_engine: Arc::new(Mutex::new("xkb:us::eng".into())),
            status: Arc::new(Mutex::new(status)),
            activations: Arc::new(AtomicUsize::new(0)),
            restorations: Arc::new(Mutex::new(Vec::new())),
            commits: Arc::new(Mutex::new(Vec::new())),
            invocations: Arc::new(Mutex::new(Vec::new())),
            invocation_counter: Arc::new(AtomicUsize::new(0)),
            key_events_passed: Arc::new(AtomicUsize::new(0)),
            status_call_count: Arc::new(AtomicUsize::new(0)),
        }
    }

    pub fn set_behavior(&self, behavior: MockIBusClientBehavior) {
        *self.behavior.lock().unwrap() = behavior;
    }

    pub fn set_has_focus(&self, has_focus: bool) {
        self.status.lock().unwrap().has_focus = has_focus;
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.status.lock().unwrap().enabled = enabled;
    }

    pub fn set_object_path(&self, object_path: Option<String>) {
        self.status.lock().unwrap().object_path = object_path;
    }

    pub fn set_epoch(&self, epoch: usize) {
        self.status.lock().unwrap().epoch = epoch;
    }

    pub fn simulate_key_event(&self) -> bool {
        self.key_events_passed.fetch_add(1, Ordering::SeqCst);
        self.status.lock().unwrap().key_events_passed += 1;
        // process_key_event contract: returns false
        false
    }
}

impl IBusClient for MockIBusClient {
    fn status(&self) -> Result<IBusEngineStatus, IBusClientError> {
        let call_idx = self.status_call_count.fetch_add(1, Ordering::SeqCst);
        let beh = self.behavior.lock().unwrap().clone();
        match beh {
            MockIBusClientBehavior::NotFocused => {
                let mut st = self.status.lock().unwrap().clone();
                st.has_focus = false;
                Ok(st)
            }
            MockIBusClientBehavior::Disabled => {
                let mut st = self.status.lock().unwrap().clone();
                st.enabled = false;
                Ok(st)
            }
            MockIBusClientBehavior::EpochMismatch(new_epoch) => {
                let mut st = self.status.lock().unwrap().clone();
                // Return new_epoch on subsequent calls (pre-commit check)
                if call_idx > 0 {
                    st.epoch = new_epoch;
                }
                Ok(st)
            }
            _ => Ok(self.status.lock().unwrap().clone()),
        }
    }

    fn activate(&self) -> Result<(), IBusClientError> {
        let beh = self.behavior.lock().unwrap().clone();
        match beh {
            MockIBusClientBehavior::ActivationError(err) => Err(IBusClientError::HelperError(err)),
            MockIBusClientBehavior::ActivationTimeout => {
                Err(IBusClientError::Timeout("activation timeout".into()))
            }
            _ => {
                self.activations.fetch_add(1, Ordering::SeqCst);
                *self.current_engine.lock().unwrap() = "rusty-voice-delivery".into();
                Ok(())
            }
        }
    }

    fn restore_engine(&self, engine: &str) -> Result<(), IBusClientError> {
        let beh = self.behavior.lock().unwrap().clone();
        match beh {
            MockIBusClientBehavior::RestoreError(err) => Err(IBusClientError::HelperError(err)),
            MockIBusClientBehavior::RestoreTimeout => {
                Err(IBusClientError::Timeout("restore timeout (2000 ms)".into()))
            }
            _ => {
                self.restorations.lock().unwrap().push(engine.to_string());
                *self.current_engine.lock().unwrap() = engine.to_string();
                Ok(())
            }
        }
    }

    fn get_current_engine(&self) -> Result<String, IBusClientError> {
        Ok(self.current_engine.lock().unwrap().clone())
    }

    fn commit_utf8(&self, text: &str) -> Result<IBusCommitResult, IBusClientError> {
        let status_snapshot = self.status.lock().unwrap().clone();
        let beh = self.behavior.lock().unwrap().clone();
        match beh {
            MockIBusClientBehavior::CommitError(err) => Ok(IBusCommitResult {
                ok: false,
                committed_chars: 0,
                object_path: status_snapshot.object_path.clone(),
                error: Some(err),
                helper_pid: Some(9999),
                engine_generation: Some(status_snapshot.epoch),
                invocation_ordinal: None,
                operation_id: None,
                commit_duration_ms: None,
                attribution: None,
            }),
            MockIBusClientBehavior::CommitTimeout => {
                Err(IBusClientError::Timeout("commit timeout".into()))
            }
            MockIBusClientBehavior::NotFocused => Ok(IBusCommitResult {
                ok: false,
                committed_chars: 0,
                object_path: status_snapshot.object_path.clone(),
                error: Some("FAIL_CLOSED_NO_FOCUS".into()),
                helper_pid: Some(9999),
                engine_generation: Some(status_snapshot.epoch),
                invocation_ordinal: None,
                operation_id: None,
                commit_duration_ms: None,
                attribution: None,
            }),
            MockIBusClientBehavior::StaleFocus(reason) => Ok(IBusCommitResult {
                ok: false,
                committed_chars: 0,
                object_path: status_snapshot.object_path.clone(),
                error: Some(reason),
                helper_pid: Some(9999),
                engine_generation: Some(status_snapshot.epoch),
                invocation_ordinal: None,
                operation_id: None,
                commit_duration_ms: None,
                attribution: None,
            }),
            _ => {
                let path = self
                    .status
                    .lock()
                    .unwrap()
                    .object_path
                    .clone()
                    .unwrap_or_default();
                self.commits
                    .lock()
                    .unwrap()
                    .push((path.clone(), text.to_string()));
                Ok(IBusCommitResult {
                    ok: true,
                    committed_chars: text.chars().count(),
                    object_path: Some(path),
                    error: None,
                    helper_pid: Some(9999),
                    engine_generation: Some(status_snapshot.epoch),
                    invocation_ordinal: None,
                    operation_id: None,
                    commit_duration_ms: Some(1),
                    attribution: Some(IBusPeerAttribution {
                        command_type: Some("commit_utf8".into()),
                        peer_pid: Some(std::process::id()),
                        peer_uid: Some(1000),
                        peer_gid: Some(1000),
                        helper_pid: Some(9999),
                        connection_id: Some("conn-mock-1".into()),
                        protocol_version: Some(2),
                        peer_executable: Some("/mock/proc".into()),
                        peer_executable_hash: None,
                        parent_pid: Some(1),
                        parent_executable: None,
                        service_lineage: None,
                        operation_id: Some("legacy-utf8".into()),
                        timestamp: Some(1725890000.0),
                    }),
                })
            }
        }
    }

    fn commit_with_expected_state(
        &self,
        expected_path: &str,
        text: &str,
    ) -> Result<IBusCommitResult, IBusClientError> {
        let status_snapshot = self.status.lock().unwrap().clone();
        let beh = self.behavior.lock().unwrap().clone();
        match beh {
            MockIBusClientBehavior::StaleFocus(reason) => Ok(IBusCommitResult {
                ok: false,
                committed_chars: 0,
                object_path: status_snapshot.object_path.clone(),
                error: Some(reason),
                helper_pid: Some(9999),
                engine_generation: Some(status_snapshot.epoch),
                invocation_ordinal: None,
                operation_id: None,
                commit_duration_ms: None,
                attribution: None,
            }),
            _ => {
                let cur_path = status_snapshot.object_path.clone();
                if cur_path.as_deref() != Some(expected_path) {
                    return Ok(IBusCommitResult {
                        ok: false,
                        committed_chars: 0,
                        object_path: cur_path,
                        error: Some("STALE_FOCUS_REJECTED".into()),
                        helper_pid: Some(9999),
                        engine_generation: Some(status_snapshot.epoch),
                        invocation_ordinal: None,
                        operation_id: None,
                        commit_duration_ms: None,
                        attribution: None,
                    });
                }
                let mut res = self.commit_utf8(text)?;
                if let Some(ref mut attr) = res.attribution {
                    attr.command_type = Some("commit_expected_state".into());
                    attr.operation_id = Some("legacy-expected".into());
                }
                Ok(res)
            }
        }
    }

    fn commit_correlated(
        &self,
        expected_path: &str,
        operation_id: &str,
        text: &str,
    ) -> Result<IBusCommitResult, IBusClientError> {
        let ordinal = self.invocation_counter.fetch_add(1, Ordering::SeqCst) + 1;
        self.invocations.lock().unwrap().push(MockCommitInvocation {
            object_path: expected_path.to_string(),
            operation_id: operation_id.to_string(),
            text_len: text.chars().count(),
            ordinal,
        });
        let mut res = self.commit_with_expected_state(expected_path, text)?;
        res.helper_pid = Some(9999);
        res.engine_generation = Some(self.status.lock().unwrap().epoch);
        res.invocation_ordinal = Some(ordinal);
        res.operation_id = Some(operation_id.to_string());
        res.commit_duration_ms = Some(1);
        if let Some(ref mut attr) = res.attribution {
            attr.command_type = Some("commit_correlated".into());
            attr.operation_id = Some(operation_id.to_string());
        }
        Ok(res)
    }

    fn ping(&self) -> Result<bool, IBusClientError> {
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, Write};

    #[cfg(unix)]
    fn fake_helper_probe_server(
        socket_path: &Path,
        handshake_response: &'static str,
    ) -> std::thread::JoinHandle<()> {
        use std::os::unix::net::UnixListener;

        let _ = std::fs::remove_file(socket_path);
        let listener = UnixListener::bind(socket_path).expect("fake helper socket should bind");
        std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().expect("probe client should connect");
                let mut command = String::new();
                BufReader::new(&stream)
                    .read_line(&mut command)
                    .expect("probe command should be readable");
                let response = if command.trim() == "PING" {
                    r#"{"ok":true}"#
                } else {
                    handshake_response
                };
                writeln!(stream, "{response}").expect("fake helper response should be writable");
            }
        })
    }

    #[test]
    fn mock_client_records_lifecycle() {
        let mock = MockIBusClient::default();
        assert_eq!(mock.get_current_engine().unwrap(), "xkb:us::eng");
        assert!(mock.activate().is_ok());
        assert_eq!(mock.activations.load(Ordering::SeqCst), 1);
        assert_eq!(mock.get_current_engine().unwrap(), "rusty-voice-delivery");

        let res = mock.commit_utf8("Hello Привет").unwrap();
        assert!(res.ok);
        assert_eq!(res.committed_chars, 12);
        assert_eq!(mock.commits.lock().unwrap().len(), 1);

        assert!(mock.restore_engine("xkb:us::eng").is_ok());
        assert_eq!(mock.get_current_engine().unwrap(), "xkb:us::eng");
        assert_eq!(
            mock.restorations.lock().unwrap().as_slice(),
            &["xkb:us::eng"]
        );
    }

    #[test]
    fn mock_client_key_event_returns_false() {
        let mock = MockIBusClient::default();
        assert!(!mock.simulate_key_event());
        assert_eq!(mock.key_events_passed.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn mock_client_stale_rejection() {
        let mock = MockIBusClient::default();
        let res = mock
            .commit_with_expected_state("/wrong/path", "test")
            .unwrap();
        assert!(!res.ok);
        assert_eq!(res.error.as_deref(), Some("STALE_FOCUS_REJECTED"));
        assert!(mock.commits.lock().unwrap().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn helper_readiness_probe_requires_compatible_handshake() {
        let temp_dir = tempfile::tempdir().expect("temporary directory should be available");
        let socket_path = temp_dir.path().join("helper.sock");
        let config = crate::IBusConfig {
            enabled: true,
            socket_path: Some(socket_path.clone()),
            ..Default::default()
        };

        let server = fake_helper_probe_server(
            &socket_path,
            r#"{"ok":true,"version":2,"capabilities":["correlation_v1"],"pid":123,"engine":"rusty-voice-delivery"}"#,
        );
        let (diagnostic, ready) = probe_ibus_helper_readiness(&config);
        server.join().expect("fake helper should finish");
        assert!(ready);
        assert!(diagnostic.contains("OK (ready"));

        let server = fake_helper_probe_server(
            &socket_path,
            r#"{"ok":true,"version":1,"capabilities":[],"pid":123,"engine":"rusty-voice-delivery"}"#,
        );
        let (diagnostic, ready) = probe_ibus_helper_readiness(&config);
        server.join().expect("fake helper should finish");
        assert!(!ready);
        assert!(
            diagnostic.contains("lacks correlation"),
            "unexpected diagnostic: {diagnostic}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn helper_readiness_probe_reports_absent_socket() {
        let temp_dir = tempfile::tempdir().expect("temporary directory should be available");
        let socket_path = temp_dir.path().join("missing.sock");
        let config = crate::IBusConfig {
            enabled: true,
            socket_path: Some(socket_path),
            ..Default::default()
        };

        let (diagnostic, ready) = probe_ibus_helper_readiness(&config);
        assert!(!ready);
        assert!(diagnostic.contains("socket absent"));
    }

    #[cfg(unix)]
    #[test]
    fn spawned_helper_is_ready_only_after_socket_and_handshake() {
        let temp_dir = tempfile::tempdir().expect("temporary directory should be available");
        let socket_path = temp_dir.path().join("helper.sock");
        let script_path = temp_dir.path().join("helper.py");
        std::fs::write(
            &script_path,
            r#"
import os, socket, sys
path = sys.argv[sys.argv.index('--socket-path') + 1]
try:
    os.unlink(path)
except FileNotFoundError:
    pass
server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
server.bind(path)
server.listen(4)
while True:
    conn, _ = server.accept()
    command = conn.recv(4096).decode().strip()
    if command == 'PING':
        response = '{"ok":true}'
    elif command == 'HANDSHAKE':
        response = '{"ok":true,"version":2,"capabilities":["correlation_v1"],"pid":123,"engine":"rusty-voice-delivery"}'
    else:
        response = '{"ok":false}'
    conn.sendall((response + '\n').encode())
    conn.close()
"#,
        )
        .expect("fake helper script should be writable");

        let mut handle = IBusEngineProcess::ensure_helper_running_bounded(
            &socket_path,
            "rusty-voice-delivery",
            "xkb:ru::rus",
            Duration::from_secs(2),
            Some(&script_path),
        )
        .expect("helper should pass socket and handshake readiness");
        assert!(handle.is_spawned());
        assert!(handle.is_alive());
        assert!(socket_path.exists());
        handle.shutdown();
        assert!(!socket_path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn helper_exit_before_socket_is_reported_and_cleaned() {
        let temp_dir = tempfile::tempdir().expect("temporary directory should be available");
        let socket_path = temp_dir.path().join("helper.sock");
        let script_path = temp_dir.path().join("helper.py");
        std::fs::write(
            &script_path,
            "import sys\nprint('helper-exit-before-readiness', file=sys.stderr, flush=True)\nsys.exit(7)\n",
        )
        .expect("fake helper script should be writable");

        let error = IBusEngineProcess::ensure_helper_running_bounded(
            &socket_path,
            "rusty-voice-delivery",
            "xkb:ru::rus",
            Duration::from_millis(500),
            Some(&script_path),
        )
        .expect_err("early helper exit must fail readiness");
        let diagnostic = error.to_string();
        assert!(
            diagnostic.contains("exited prematurely"),
            "unexpected diagnostic: {diagnostic}"
        );
        assert!(diagnostic.contains("helper-exit-before-readiness"));
        assert!(!socket_path.exists());
    }
}
