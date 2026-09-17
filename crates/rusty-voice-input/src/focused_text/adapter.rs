//! Адаптеры взаимодействия с подсистемой AT-SPI.
//!
//! Предоставляет трейт `AtspiTextAdapter`, детерминированный `MockAtspiTextAdapter` для тестов,
//! а также `LiveAtspiTextAdapter` для работы с реальным процессом-хелпером через Unix domain socket.

use crate::focused_text::context::{
    slice_by_char_indices, ProcessIdentity, RawTextReading, SourceIdentity, UnavailableReason,
    MAX_AFTER_CARET_CHARS, MAX_BEFORE_CARET_CHARS,
};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Write};
use std::ops::Range;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

/// Состояние активного источника событий AT-SPI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveSourceState {
    pub identity: SourceIdentity,
    pub process_identity: ProcessIdentity,
    pub is_focused: bool,
    pub has_text_iface: bool,
    pub focus_epoch: u64,
    #[serde(default = "SystemTime::now")]
    pub observed_at: SystemTime,
}

/// Абстракция адаптера взаимодействия с AT-SPI.
///
/// Обратите внимание: трейт намеренно НЕ содержит методов глобального обхода
/// или сканирования дерева доступности (`crawl_tree`, `find_by_predicate` и т.п.),
/// гарантируя соблюдение границы: доступ только к сфокусированному источнику событий.
pub trait AtspiTextAdapter: Send + Sync {
    /// Получает текущий активный источник из live-слушателя событий.
    fn get_active_source(&self) -> Result<Option<ActiveSourceState>, UnavailableReason>;

    /// Выполняет свежее ограниченное чтение текста и положения каретки из источника.
    fn read_text_context(
        &self,
        source: &SourceIdentity,
        max_before: usize,
        max_after: usize,
    ) -> Result<RawTextReading, UnavailableReason>;

    /// Проверяет актуальное состояние фокуса источника.
    fn validate_source_focus(&self, source: &SourceIdentity) -> Result<bool, UnavailableReason>;

    /// Возвращает текущую эпоху фокуса адаптера.
    fn current_epoch(&self) -> u64;
}

// ----------------------------------------------------------------------------
// MockAtspiTextAdapter для детерминированного тестирования
// ----------------------------------------------------------------------------

#[derive(Default)]
struct MockState {
    active_source: Option<ActiveSourceState>,
    full_text: String,
    caret_offset: usize,
    selection_range: Option<Range<usize>>,
    focus_epoch: u64,
    focus_lost_during_read: bool,
    epoch_increment_during_read: bool,
    source_change_during_read: Option<ActiveSourceState>,
    simulate_read_error: Option<UnavailableReason>,
    has_text_iface: bool,
    global_scan_attempted: bool,
}

/// Детерминированный мок-адаптер AT-SPI для unit-тестов.
#[derive(Clone, Default)]
pub struct MockAtspiTextAdapter {
    state: Arc<Mutex<MockState>>,
}

impl MockAtspiTextAdapter {
    pub fn new() -> Self {
        let mock = Self::default();
        mock.state.lock().unwrap().has_text_iface = true;
        mock
    }

    /// Устанавливает активный источник событий.
    pub fn set_active_source(&self, source: Option<ActiveSourceState>) {
        let mut st = self.state.lock().unwrap();
        if let Some(ref s) = source {
            st.focus_epoch = s.focus_epoch;
            st.has_text_iface = s.has_text_iface;
        }
        st.active_source = source;
    }

    /// Задаёт полный текст поля, смещение каретки и выделение.
    pub fn set_text_content(
        &self,
        text: impl Into<String>,
        caret_offset: usize,
        selection_range: Option<Range<usize>>,
    ) {
        let mut st = self.state.lock().unwrap();
        st.full_text = text.into();
        st.caret_offset = caret_offset;
        st.selection_range = selection_range;
    }

    /// Управляет флагом потери фокуса во время чтения.
    pub fn set_focus_lost_during_read(&self, lost: bool) {
        self.state.lock().unwrap().focus_lost_during_read = lost;
    }

    /// Управляет симуляцией изменения эпохи фокуса во время чтения.
    pub fn set_epoch_increment_during_read(&self, inc: bool) {
        self.state.lock().unwrap().epoch_increment_during_read = inc;
    }

    /// Симулирует замену live source между чтением и post-read validation.
    pub fn set_source_change_during_read(&self, source: Option<ActiveSourceState>) {
        self.state.lock().unwrap().source_change_during_read = source;
    }

    /// Устанавливает принудительную ошибку чтения текста.
    pub fn set_simulate_read_error(&self, err: Option<UnavailableReason>) {
        self.state.lock().unwrap().simulate_read_error = err;
    }

    /// Управляет наличием интерфейса `Atspi.Text`.
    pub fn set_has_text_interface(&self, has: bool) {
        let mut st = self.state.lock().unwrap();
        st.has_text_iface = has;
        if let Some(ref mut act) = st.active_source {
            act.has_text_iface = has;
        }
    }

    /// Принудительно инкрементирует эпоху фокуса.
    pub fn increment_epoch(&self) {
        let mut st = self.state.lock().unwrap();
        st.focus_epoch += 1;
        let ep = st.focus_epoch;
        if let Some(ref mut act) = st.active_source {
            act.focus_epoch = ep;
        }
    }

    /// Проверяет, что глобальный обход дерева никогда не вызывался.
    pub fn was_global_scan_attempted(&self) -> bool {
        self.state.lock().unwrap().global_scan_attempted
    }
}

impl AtspiTextAdapter for MockAtspiTextAdapter {
    fn get_active_source(&self) -> Result<Option<ActiveSourceState>, UnavailableReason> {
        let st = self.state.lock().unwrap();
        Ok(st.active_source.clone())
    }

    fn read_text_context(
        &self,
        source: &SourceIdentity,
        max_before: usize,
        max_after: usize,
    ) -> Result<RawTextReading, UnavailableReason> {
        let mut st = self.state.lock().unwrap();

        // Проверка симуляции ошибки
        if let Some(ref err) = st.simulate_read_error {
            return Err(err.clone());
        }

        if !st.has_text_iface {
            return Err(UnavailableReason::TextInterfaceMissing);
        }

        // Проверка совпадения PID активного источника
        if let Some(ref act) = st.active_source {
            if act.identity.pid != source.pid {
                return Err(UnavailableReason::PidMismatch {
                    expected: act.identity.pid,
                    actual: source.pid,
                });
            }
        }

        // Симуляция гонки изменения эпохи во время чтения
        if st.epoch_increment_during_read {
            st.focus_epoch += 1;
        }

        let full_text = st.full_text.clone();
        let total_chars = full_text.chars().count();
        let caret = st.caret_offset;

        if caret > total_chars {
            return Err(UnavailableReason::InvalidCaretOffset {
                offset: caret,
                total_chars,
            });
        }

        let start_char = caret.saturating_sub(max_before);
        let end_char = (caret + max_after).min(total_chars);

        let before = slice_by_char_indices(&full_text, start_char, caret)
            .unwrap_or("")
            .to_string();
        let after = slice_by_char_indices(&full_text, caret, end_char)
            .unwrap_or("")
            .to_string();

        if let Some(replacement) = st.source_change_during_read.take() {
            st.active_source = Some(replacement);
        }

        Ok(RawTextReading {
            text_before_caret: before,
            text_after_caret: after,
            caret_offset: caret,
            selection_range: st.selection_range.clone(),
            total_chars,
        })
    }

    fn validate_source_focus(&self, _source: &SourceIdentity) -> Result<bool, UnavailableReason> {
        let st = self.state.lock().unwrap();
        if st.focus_lost_during_read {
            Ok(false)
        } else if let Some(ref act) = st.active_source {
            Ok(act.is_focused)
        } else {
            Ok(false)
        }
    }

    fn current_epoch(&self) -> u64 {
        self.state.lock().unwrap().focus_epoch
    }
}

// ----------------------------------------------------------------------------
// LiveAtspiTextAdapter для реального взаимодействия через Unix domain socket
// ----------------------------------------------------------------------------

pub const DEFAULT_ATSPI_SOCKET_PATH: &str = "/tmp/rusty_focused_text_atspi.sock";
pub const ATSPI_HELPER_SCRIPT: &str = include_str!("atspi_helper.py");

/// Команды протокола IPC с хелпером AT-SPI.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "cmd")]
enum HelperCommand {
    #[serde(rename = "PING")]
    Ping,
    #[serde(rename = "GET_STATE")]
    GetState,
    #[serde(rename = "READ_CONTEXT")]
    ReadContext { max_before: usize, max_after: usize },
    #[serde(rename = "VALIDATE_FOCUS")]
    ValidateFocus,
    #[serde(rename = "SHUTDOWN")]
    Shutdown,
}

/// Ответы от хелпера AT-SPI.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "status")]
enum HelperResponse {
    #[serde(rename = "OK")]
    Ok {
        #[serde(default)]
        state: Box<Option<ActiveSourceState>>,
        #[serde(default)]
        text_before: Option<String>,
        #[serde(default)]
        text_after: Option<String>,
        #[serde(default)]
        caret_offset: Option<usize>,
        #[serde(default)]
        selection_start: Option<usize>,
        #[serde(default)]
        selection_end: Option<usize>,
        #[serde(default)]
        total_chars: Option<usize>,
        #[serde(default)]
        is_focused: Option<bool>,
        #[serde(default)]
        epoch: Option<u64>,
    },
    #[serde(rename = "UNAVAILABLE")]
    Unavailable { reason: String },
    #[serde(rename = "ERROR")]
    Error { message: String },
}

/// Адаптер для взаимодействия с live-слушателем событий AT-SPI (Python-хелпером).
pub struct LiveAtspiTextAdapter {
    socket_path: PathBuf,
    current_epoch_cache: Arc<Mutex<u64>>,
}

impl LiveAtspiTextAdapter {
    pub fn new(socket_path: impl Into<PathBuf>) -> Self {
        Self {
            socket_path: socket_path.into(),
            current_epoch_cache: Arc::new(Mutex::new(0)),
        }
    }

    /// Запускает хелпер в отдельном процессе, если сокет ещё не активен.
    pub fn spawn_helper_if_needed(
        socket_path: &Path,
        script_path: Option<&Path>,
    ) -> Result<Option<Child>, UnavailableReason> {
        if socket_path.exists() {
            // Проверяем доступность
            if let Ok(mut stream) = UnixStream::connect(socket_path) {
                let ping = serde_json::to_string(&HelperCommand::Ping).unwrap() + "\n";
                if stream.write_all(ping.as_bytes()).is_ok() {
                    let mut reader = BufReader::new(stream);
                    let mut resp = String::new();
                    if reader.read_line(&mut resp).is_ok() && resp.contains("\"OK\"") {
                        return Ok(None);
                    }
                }
            }
            let _ = std::fs::remove_file(socket_path);
        }

        let child = if let Some(script_file) = script_path {
            Command::new("python3")
                .arg(script_file)
                .arg("--socket")
                .arg(socket_path)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|_| UnavailableReason::AdapterUnavailable)?
        } else {
            // Не материализуем embedded helper в фиксированный файл /tmp:
            // при service startup этот промежуточный файл мог остаться пустым,
            // и child завершался до создания сокета. Передача через stdin
            // сохраняет self-contained runtime и исключает такой race.
            let mut child = Command::new("python3")
                .arg("-")
                .arg("--socket")
                .arg(socket_path)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|_| UnavailableReason::AdapterUnavailable)?;
            let mut stdin = child
                .stdin
                .take()
                .ok_or(UnavailableReason::AdapterUnavailable)?;
            stdin
                .write_all(ATSPI_HELPER_SCRIPT.as_bytes())
                .map_err(|_| UnavailableReason::AdapterUnavailable)?;
            drop(stdin);
            child
        };

        // Ожидание сокета и готовности GLib event loop с bounded timeout.
        let start = std::time::Instant::now();
        while start.elapsed() <= Duration::from_millis(3_000) {
            if let Ok(mut stream) = UnixStream::connect(socket_path) {
                let ping = serde_json::to_string(&HelperCommand::Ping).unwrap() + "\n";
                if stream.write_all(ping.as_bytes()).is_ok() {
                    let mut reader = BufReader::new(stream);
                    let mut response = String::new();
                    if reader.read_line(&mut response).is_ok() {
                        let ready = match serde_json::from_str::<serde_json::Value>(&response) {
                            Ok(value) => {
                                value.get("status").and_then(|v| v.as_str()) == Some("OK")
                                    && value.get("ready").and_then(|v| v.as_bool()) == Some(true)
                            }
                            Err(_) => false,
                        };
                        if ready {
                            return Ok(Some(child));
                        }
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }

        let mut child = child;
        let _ = child.kill();
        let _ = child.wait();
        Err(UnavailableReason::AdapterUnavailable)
    }

    fn send_command(&self, cmd: &HelperCommand) -> Result<HelperResponse, UnavailableReason> {
        let mut stream = UnixStream::connect(&self.socket_path)
            .map_err(|_| UnavailableReason::AdapterUnavailable)?;
        stream
            .set_read_timeout(Some(Duration::from_millis(2_000)))
            .map_err(|_| UnavailableReason::AdapterUnavailable)?;
        stream
            .set_write_timeout(Some(Duration::from_millis(2_000)))
            .map_err(|_| UnavailableReason::AdapterUnavailable)?;

        let line =
            serde_json::to_string(cmd).map_err(|_| UnavailableReason::AdapterUnavailable)? + "\n";
        stream
            .write_all(line.as_bytes())
            .map_err(|_| UnavailableReason::AdapterUnavailable)?;

        let mut reader = BufReader::new(stream);
        let mut response_str = String::new();
        reader
            .read_line(&mut response_str)
            .map_err(|_| UnavailableReason::AdapterUnavailable)?;

        serde_json::from_str(&response_str).map_err(|_| UnavailableReason::AdapterUnavailable)
    }
}

impl AtspiTextAdapter for LiveAtspiTextAdapter {
    fn get_active_source(&self) -> Result<Option<ActiveSourceState>, UnavailableReason> {
        let resp = self.send_command(&HelperCommand::GetState)?;
        match resp {
            HelperResponse::Ok { state, epoch, .. } => {
                if let Some(ep) = epoch {
                    *self.current_epoch_cache.lock().unwrap() = ep;
                }
                Ok(*state)
            }
            HelperResponse::Unavailable { reason } => {
                let _ = reason;
                Err(UnavailableReason::AdapterUnavailable)
            }
            HelperResponse::Error { .. } => Err(UnavailableReason::ReadFailed),
        }
    }

    fn read_text_context(
        &self,
        _source: &SourceIdentity,
        max_before: usize,
        max_after: usize,
    ) -> Result<RawTextReading, UnavailableReason> {
        let max_before = max_before.min(MAX_BEFORE_CARET_CHARS);
        let max_after = max_after.min(MAX_AFTER_CARET_CHARS);
        let resp = self.send_command(&HelperCommand::ReadContext {
            max_before,
            max_after,
        })?;
        match resp {
            HelperResponse::Ok {
                text_before,
                text_after,
                caret_offset,
                selection_start,
                selection_end,
                total_chars,
                epoch,
                ..
            } => {
                if let Some(ep) = epoch {
                    *self.current_epoch_cache.lock().unwrap() = ep;
                }
                let before = text_before.unwrap_or_default();
                let after = text_after.unwrap_or_default();
                let caret = caret_offset.unwrap_or(0);
                let sel = match (selection_start, selection_end) {
                    (Some(s), Some(e)) if s != e => Some(s..e),
                    _ => None,
                };
                let total = total_chars.unwrap_or(before.chars().count() + after.chars().count());

                Ok(RawTextReading {
                    text_before_caret: before,
                    text_after_caret: after,
                    caret_offset: caret,
                    selection_range: sel,
                    total_chars: total,
                })
            }
            HelperResponse::Unavailable { reason } => {
                if reason.contains("TextInterfaceMissing") {
                    Err(UnavailableReason::TextInterfaceMissing)
                } else if reason.contains("SourceNotFocused") {
                    Err(UnavailableReason::SourceNotFocused)
                } else {
                    let _ = reason;
                    Err(UnavailableReason::ReadFailed)
                }
            }
            HelperResponse::Error { .. } => Err(UnavailableReason::ReadFailed),
        }
    }

    fn validate_source_focus(&self, _source: &SourceIdentity) -> Result<bool, UnavailableReason> {
        let resp = self.send_command(&HelperCommand::ValidateFocus)?;
        match resp {
            HelperResponse::Ok {
                is_focused, epoch, ..
            } => {
                if let Some(ep) = epoch {
                    *self.current_epoch_cache.lock().unwrap() = ep;
                }
                Ok(is_focused.unwrap_or(false))
            }
            _ => Ok(false),
        }
    }

    fn current_epoch(&self) -> u64 {
        *self.current_epoch_cache.lock().unwrap()
    }
}
