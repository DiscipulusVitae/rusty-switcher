use super::atoms::{is_service_atom, X11Atoms};
use super::payload::{
    X11ClipboardSnapshot, X11TargetPayload, INCR_CHUNK_SIZE, INCR_CHUNK_TIMEOUT,
    MAX_CLIPBOARD_MEMORY, TRANSFER_TIMEOUT,
};
use super::target::{ProcExeResolver, RealProcExeResolver};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ChangeWindowAttributesAux, ConnectionExt as _, CreateWindowAux, EventMask,
    PropMode, Property, SelectionClearEvent, SelectionNotifyEvent, SelectionRequestEvent, Window,
    WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum X11ClipboardError {
    #[error("Ошибка снапшота X11 clipboard: {0}")]
    SnapshotFailed(String),
    #[error("Таймаут X11 операции: {0}")]
    Timeout(String),
    #[error("Selection owner исчез во время операции")]
    OwnerDisappeared,
    #[error("Race detected: selection owner изменился до установки временного текста")]
    RaceDetected,
    #[error("Не доказано текущее владение временным CLIPBOARD")]
    TemporaryOwnershipUnproven,
    #[error("Превышен лимит памяти clipboard: {0} байт")]
    MemoryCapExceeded(usize),
    #[error("Ошибка X11 соединения: {0}")]
    Connection(String),
}

/// Свежая структурная гарантия перед единственным `InjectPaste`.
/// Payload и содержимое selection в proof не входят.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TemporaryClipboardProof {
    pub owner: Window,
    pub generation: u64,
}

/// Классификация владельца clipboard:
/// `self` только при равенстве owner window manager own X11 window;
/// `none` только для X11 `NONE`;
/// иначе `external`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnerClassification {
    SelfOwner,
    External,
    None,
}

impl OwnerClassification {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::SelfOwner => "self",
            Self::External => "external",
            Self::None => "none",
        }
    }
}

pub fn classify_clipboard_owner(owner: Option<u32>, manager_window: u32) -> OwnerClassification {
    match owner {
        None | Some(x11rb::NONE) => OwnerClassification::None,
        Some(w) if w == manager_window => OwnerClassification::SelfOwner,
        Some(_) => OwnerClassification::External,
    }
}

pub fn format_owner_window(owner: Option<u32>) -> String {
    match owner {
        None | Some(x11rb::NONE) => "NONE".to_string(),
        Some(w) => format!("0x{:x}", w),
    }
}

/// Структурная резолюция метаданных внешнего владельца clipboard (bounded best-effort)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalOwnerResolution {
    pub window_id: u32,
    pub pid: Option<u32>,
    pub wm_class: Option<(String, String)>,
    pub executable: Option<String>,
}

impl ExternalOwnerResolution {
    pub fn unresolved(window_id: u32) -> Self {
        Self {
            window_id,
            pid: None,
            wm_class: None,
            executable: None,
        }
    }

    pub fn is_unresolved(&self) -> bool {
        self.pid.is_none() && self.wm_class.is_none() && self.executable.is_none()
    }

    pub fn format_resolution(&self) -> String {
        if self.is_unresolved() {
            "unresolved_external".to_string()
        } else {
            let wm_class_str = match &self.wm_class {
                Some((inst, cls)) => format!("\"{inst}\", \"{cls}\""),
                None => "".to_string(),
            };
            format!(
                "window_id=0x{:x} pid={} wm_class=[{}] exe={}",
                self.window_id,
                self.pid.map_or("none".into(), |p| p.to_string()),
                wm_class_str,
                self.executable.as_deref().unwrap_or("none"),
            )
        }
    }
}

pub fn query_window_pid<C: Connection>(conn: &C, atoms: &X11Atoms, window: Window) -> Option<u32> {
    conn.get_property(false, window, atoms.net_wm_pid, AtomEnum::CARDINAL, 0, 1)
        .ok()
        .and_then(|c| c.reply().ok())
        .and_then(|reply| {
            if reply.value.len() >= 4 {
                let pid_val = u32::from_ne_bytes(reply.value[0..4].try_into().unwrap_or_default());
                if pid_val > 0 {
                    Some(pid_val)
                } else {
                    None
                }
            } else {
                None
            }
        })
}

pub fn query_window_wm_class<C: Connection>(
    conn: &C,
    atoms: &X11Atoms,
    window: Window,
) -> Option<(String, String)> {
    conn.get_property(false, window, atoms.wm_class, AtomEnum::STRING, 0, 1024)
        .ok()
        .and_then(|c| c.reply().ok())
        .and_then(|reply| {
            if reply.value.is_empty() {
                None
            } else {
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
        })
}

pub fn resolve_external_owner_with_resolver<C: Connection, R: ProcExeResolver + ?Sized>(
    conn: &C,
    atoms: &X11Atoms,
    window: Window,
    resolver: &R,
) -> ExternalOwnerResolution {
    let pid = query_window_pid(conn, atoms, window);
    let wm_class = query_window_wm_class(conn, atoms, window);
    let executable = pid
        .and_then(|p| resolver.read_exe_link(p).ok())
        .map(|path| path.to_string_lossy().into_owned());

    ExternalOwnerResolution {
        window_id: window,
        pid,
        wm_class,
        executable,
    }
}

/// Запись структурной attribution-диагностики clipboard transaction attempt
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardDiagRecord {
    pub attempt: usize,
    pub manager_window: u32,
    pub snapshot_owner: Option<u32>,
    pub offer_current_owner: Option<u32>,
    pub snapshot_owner_class: OwnerClassification,
    pub offer_owner_class: OwnerClassification,
    pub manager_state: &'static str,
    pub snapshot_owner_resolution: Option<String>,
    pub offer_owner_resolution: Option<String>,
}

impl ClipboardDiagRecord {
    pub fn new(
        attempt: usize,
        manager_window: u32,
        manager_state: &'static str,
        snapshot_owner: Option<u32>,
        offer_current_owner: Option<u32>,
        snapshot_owner_resolution: Option<String>,
        offer_owner_resolution: Option<String>,
    ) -> Self {
        let snapshot_owner_class = classify_clipboard_owner(snapshot_owner, manager_window);
        let offer_owner_class = classify_clipboard_owner(offer_current_owner, manager_window);
        Self {
            attempt,
            manager_window,
            snapshot_owner,
            offer_current_owner,
            snapshot_owner_class,
            offer_owner_class,
            manager_state,
            snapshot_owner_resolution,
            offer_owner_resolution,
        }
    }

    pub fn format(&self) -> String {
        format_clipboard_diag(
            self.attempt,
            self.manager_window,
            self.manager_state,
            self.snapshot_owner,
            self.offer_current_owner,
            self.snapshot_owner_resolution.as_deref(),
            self.offer_owner_resolution.as_deref(),
        )
    }
}

pub fn format_clipboard_diag(
    attempt: usize,
    manager_window: u32,
    manager_state: &str,
    snapshot_owner: Option<u32>,
    offer_current_owner: Option<u32>,
    snapshot_owner_resolution: Option<&str>,
    offer_owner_resolution: Option<&str>,
) -> String {
    let snap_class = classify_clipboard_owner(snapshot_owner, manager_window);
    let curr_class = classify_clipboard_owner(offer_current_owner, manager_window);
    let snap_owner_str = format_owner_window(snapshot_owner);
    let curr_owner_str = format_owner_window(offer_current_owner);

    let mut out = format!(
        "clipboard_diag:\n  attempt={attempt}\n  manager_window=0x{manager_window:x}\n  snapshot_owner={snap_owner_str}\n  offer_current_owner={curr_owner_str}\n  snapshot_owner_class={}\n  offer_owner_class={}\n  manager_state={manager_state}",
        snap_class.as_str(),
        curr_class.as_str(),
    );

    if snap_class == OwnerClassification::External {
        let res = snapshot_owner_resolution.unwrap_or("unresolved_external");
        out.push_str(&format!("\n  snapshot_owner_resolution={res}"));
    }
    if curr_class == OwnerClassification::External {
        let res = offer_owner_resolution.unwrap_or("unresolved_external");
        out.push_str(&format!("\n  offer_owner_resolution={res}"));
    }
    out
}

pub fn log_clipboard_diag(
    attempt: usize,
    manager_window: u32,
    manager_state: &str,
    snapshot_owner: Option<u32>,
    offer_current_owner: Option<u32>,
    snapshot_owner_resolution: Option<&str>,
    offer_owner_resolution: Option<&str>,
) {
    eprintln!(
        "{}",
        format_clipboard_diag(
            attempt,
            manager_window,
            manager_state,
            snapshot_owner,
            offer_current_owner,
            snapshot_owner_resolution,
            offer_owner_resolution,
        )
    );
}

#[derive(Debug)]
enum ManagerCommand {
    Snapshot {
        response: SyncSender<Result<X11ClipboardSnapshot, X11ClipboardError>>,
    },
    OfferTemporaryText {
        text: String,
        expected_owner: Option<u32>,
        attempt: usize,
        response: SyncSender<Result<(), X11ClipboardError>>,
    },
    RestoreSnapshot {
        snapshot: X11ClipboardSnapshot,
        response: SyncSender<Result<(), X11ClipboardError>>,
    },
    Clear {
        response: SyncSender<Result<(), X11ClipboardError>>,
    },
    GetState {
        response: SyncSender<ManagerStateSummary>,
    },
    ProveTemporaryTextCurrent {
        response: SyncSender<Result<TemporaryClipboardProof, X11ClipboardError>>,
    },
    GetWindow {
        response: SyncSender<Window>,
    },
    Shutdown {
        response: SyncSender<()>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManagerStateSummary {
    Idle,
    ServingTemporaryText,
    ServingRestored { target_count: usize },
    Cleared,
}

impl ManagerStateSummary {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Idle => "Idle",
            Self::ServingTemporaryText => "ServingTemporaryText",
            Self::ServingRestored { .. } => "ServingRestored",
            Self::Cleared => "Cleared",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ManagerState {
    Idle,
    ServingTemporaryText { text: String },
    ServingRestored { snapshot: X11ClipboardSnapshot },
    Cleared,
}

impl ManagerState {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Idle => "Idle",
            Self::ServingTemporaryText { .. } => "ServingTemporaryText",
            Self::ServingRestored { .. } => "ServingRestored",
            Self::Cleared => "Cleared",
        }
    }
}

pub struct X11ClipboardManager {
    sender: Sender<ManagerCommand>,
    thread_handle: Option<JoinHandle<()>>,
}

impl X11ClipboardManager {
    pub fn new(display_name: Option<&str>) -> Result<Self, X11ClipboardError> {
        let (conn, screen_num) = x11rb::connect(display_name)
            .map_err(|e| X11ClipboardError::Connection(e.to_string()))?;

        let (tx, rx) = mpsc::channel();

        let handle = thread::Builder::new()
            .name("x11-clipboard-manager".into())
            .spawn(move || {
                let mut runner = match ManagerRunner::new(conn, screen_num) {
                    Ok(r) => r,
                    Err(e) => {
                        eprintln!("x11-clipboard-manager initialization failed: {e}");
                        return;
                    }
                };
                runner.run(rx);
            })
            .map_err(|e| X11ClipboardError::Connection(format!("spawn thread failed: {e}")))?;

        Ok(Self {
            sender: tx,
            thread_handle: Some(handle),
        })
    }

    pub fn snapshot(&self) -> Result<X11ClipboardSnapshot, X11ClipboardError> {
        let (resp_tx, resp_rx) = mpsc::sync_channel(1);
        self.sender
            .send(ManagerCommand::Snapshot { response: resp_tx })
            .map_err(|e| X11ClipboardError::Connection(format!("manager send failed: {e}")))?;
        resp_rx
            .recv_timeout(TRANSFER_TIMEOUT + Duration::from_secs(2))
            .map_err(|e| X11ClipboardError::Timeout(format!("snapshot recv timeout: {e}")))?
    }

    pub fn offer_temporary_text(
        &self,
        text: &str,
        expected_owner: Option<u32>,
    ) -> Result<(), X11ClipboardError> {
        self.offer_temporary_text_with_attempt(text, expected_owner, 1)
    }

    pub fn offer_temporary_text_with_attempt(
        &self,
        text: &str,
        expected_owner: Option<u32>,
        attempt: usize,
    ) -> Result<(), X11ClipboardError> {
        let (resp_tx, resp_rx) = mpsc::sync_channel(1);
        self.sender
            .send(ManagerCommand::OfferTemporaryText {
                text: text.to_string(),
                expected_owner,
                attempt,
                response: resp_tx,
            })
            .map_err(|e| X11ClipboardError::Connection(format!("manager send failed: {e}")))?;
        resp_rx
            .recv_timeout(Duration::from_secs(3))
            .map_err(|e| X11ClipboardError::Timeout(format!("offer text recv timeout: {e}")))?
    }

    pub fn restore_snapshot(
        &self,
        snapshot: X11ClipboardSnapshot,
    ) -> Result<(), X11ClipboardError> {
        let (resp_tx, resp_rx) = mpsc::sync_channel(1);
        self.sender
            .send(ManagerCommand::RestoreSnapshot {
                snapshot,
                response: resp_tx,
            })
            .map_err(|e| X11ClipboardError::Connection(format!("manager send failed: {e}")))?;
        resp_rx
            .recv_timeout(Duration::from_secs(3))
            .map_err(|e| X11ClipboardError::Timeout(format!("restore recv timeout: {e}")))?
    }

    pub fn clear(&self) -> Result<(), X11ClipboardError> {
        let (resp_tx, resp_rx) = mpsc::sync_channel(1);
        self.sender
            .send(ManagerCommand::Clear { response: resp_tx })
            .map_err(|e| X11ClipboardError::Connection(format!("manager send failed: {e}")))?;
        resp_rx
            .recv_timeout(Duration::from_secs(3))
            .map_err(|e| X11ClipboardError::Timeout(format!("clear recv timeout: {e}")))?
    }

    pub fn get_state(&self) -> Result<ManagerStateSummary, X11ClipboardError> {
        let (resp_tx, resp_rx) = mpsc::sync_channel(1);
        self.sender
            .send(ManagerCommand::GetState { response: resp_tx })
            .map_err(|e| X11ClipboardError::Connection(format!("manager send failed: {e}")))?;
        resp_rx
            .recv_timeout(Duration::from_secs(3))
            .map_err(|e| X11ClipboardError::Timeout(format!("get_state recv timeout: {e}")))
    }

    pub fn prove_temporary_text_current(
        &self,
    ) -> Result<TemporaryClipboardProof, X11ClipboardError> {
        let (resp_tx, resp_rx) = mpsc::sync_channel(1);
        self.sender
            .send(ManagerCommand::ProveTemporaryTextCurrent { response: resp_tx })
            .map_err(|e| X11ClipboardError::Connection(format!("manager send failed: {e}")))?;
        resp_rx.recv_timeout(Duration::from_secs(3)).map_err(|e| {
            X11ClipboardError::Timeout(format!("temporary ownership proof recv timeout: {e}"))
        })?
    }

    pub fn window(&self) -> Result<Window, X11ClipboardError> {
        let (resp_tx, resp_rx) = mpsc::sync_channel(1);
        self.sender
            .send(ManagerCommand::GetWindow { response: resp_tx })
            .map_err(|e| X11ClipboardError::Connection(format!("manager send failed: {e}")))?;
        resp_rx
            .recv_timeout(Duration::from_secs(3))
            .map_err(|e| X11ClipboardError::Timeout(format!("get_window recv timeout: {e}")))
    }
}

impl Drop for X11ClipboardManager {
    fn drop(&mut self) {
        let (resp_tx, resp_rx) = mpsc::sync_channel(1);
        let _ = self
            .sender
            .send(ManagerCommand::Shutdown { response: resp_tx });
        let _ = resp_rx.recv_timeout(Duration::from_millis(500));
        if let Some(handle) = self.thread_handle.take() {
            let _ = handle.join();
        }
    }
}

struct ManagerRunner {
    conn: RustConnection,
    _screen_num: usize,
    atoms: X11Atoms,
    window: Window,
    state: ManagerState,
    selection_timestamp: u32,
    transaction_generation: u64,
    transfer_prop: Atom,
}

impl ManagerRunner {
    fn new(conn: RustConnection, screen_num: usize) -> Result<Self, X11ClipboardError> {
        let atoms = X11Atoms::intern_all(&conn)
            .map_err(|e| X11ClipboardError::Connection(e.to_string()))?;

        let screen = &conn.setup().roots[screen_num];
        let window = conn
            .generate_id()
            .map_err(|e| X11ClipboardError::Connection(e.to_string()))?;

        conn.create_window(
            x11rb::COPY_DEPTH_FROM_PARENT,
            window,
            screen.root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_OUTPUT,
            screen.root_visual,
            &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
        )
        .map_err(|e| X11ClipboardError::Connection(e.to_string()))?;

        let transfer_prop = conn
            .intern_atom(false, b"_RUSTY_TRANSFER_PROP")
            .map_err(|e| X11ClipboardError::Connection(e.to_string()))?
            .reply()
            .map_err(|e| X11ClipboardError::Connection(e.to_string()))?
            .atom;

        conn.flush()
            .map_err(|e| X11ClipboardError::Connection(e.to_string()))?;

        Ok(Self {
            conn,
            _screen_num: screen_num,
            atoms,
            window,
            state: ManagerState::Idle,
            selection_timestamp: 0,
            transaction_generation: 0,
            transfer_prop,
        })
    }

    fn run(&mut self, rx: Receiver<ManagerCommand>) {
        loop {
            // 1. Проверяем команды от основного потока
            match rx.recv_timeout(Duration::from_millis(10)) {
                Ok(cmd) => match cmd {
                    ManagerCommand::Snapshot { response } => {
                        let res = self.execute_snapshot();
                        let _ = response.send(res);
                    }
                    ManagerCommand::OfferTemporaryText {
                        text,
                        expected_owner,
                        attempt,
                        response,
                    } => {
                        let res = self.execute_offer_temporary_text(text, expected_owner, attempt);
                        let _ = response.send(res);
                    }
                    ManagerCommand::RestoreSnapshot { snapshot, response } => {
                        let res = self.execute_restore(snapshot);
                        let _ = response.send(res);
                    }
                    ManagerCommand::Clear { response } => {
                        let res = self.execute_clear();
                        let _ = response.send(res);
                    }
                    ManagerCommand::GetState { response } => {
                        let summary = match &self.state {
                            ManagerState::Idle => ManagerStateSummary::Idle,
                            ManagerState::ServingTemporaryText { .. } => {
                                ManagerStateSummary::ServingTemporaryText
                            }
                            ManagerState::ServingRestored { snapshot } => {
                                ManagerStateSummary::ServingRestored {
                                    target_count: snapshot.targets.len(),
                                }
                            }
                            ManagerState::Cleared => ManagerStateSummary::Cleared,
                        };
                        let _ = response.send(summary);
                    }
                    ManagerCommand::ProveTemporaryTextCurrent { response } => {
                        let proof = self.execute_prove_temporary_text_current();
                        let _ = response.send(proof);
                    }
                    ManagerCommand::GetWindow { response } => {
                        let _ = response.send(self.window);
                    }
                    ManagerCommand::Shutdown { response } => {
                        let _ = self.execute_clear();
                        let _ = response.send(());
                        return;
                    }
                },
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }

            // 2. Обрабатываем входящие X11 события
            while let Ok(Some(event)) = self.conn.poll_for_event() {
                self.handle_x11_event(event);
            }
        }
    }

    fn handle_x11_event(&mut self, event: x11rb::protocol::Event) {
        match event {
            x11rb::protocol::Event::SelectionRequest(req) => {
                self.handle_selection_request(req);
            }
            x11rb::protocol::Event::SelectionClear(clear) => {
                self.handle_selection_clear(clear);
            }
            _ => {}
        }
    }

    fn handle_selection_clear(&mut self, event: SelectionClearEvent) {
        if event.selection == self.atoms.clipboard && event.owner == self.window {
            // Другой процесс захватил CLIPBOARD (новый Copy пользователя побеждает)
            // Освобождаем payload из RAM и переходим в Cleared состояние.
            // Инвариант: НЕ восстанавливать ownership!
            self.state = ManagerState::Cleared;
            self.transaction_generation = self.transaction_generation.saturating_add(1);
        }
    }

    fn handle_selection_request(&mut self, req: SelectionRequestEvent) {
        if req.selection != self.atoms.clipboard {
            self.send_selection_notify(req, x11rb::NONE);
            return;
        }

        let property = if req.property == x11rb::NONE {
            req.target
        } else {
            req.property
        };

        // 1. Запрос TARGETS
        if req.target == self.atoms.targets {
            let mut advertised: Vec<Atom> = vec![self.atoms.targets, self.atoms.timestamp];
            match &self.state {
                ManagerState::ServingTemporaryText { .. } => {
                    advertised.push(self.atoms.utf8_string);
                    advertised.push(self.atoms.text_plain_utf8);
                    advertised.push(self.atoms.text_plain);
                    advertised.push(self.atoms.string);
                    advertised.push(self.atoms.text);
                }
                ManagerState::ServingRestored { snapshot } => {
                    for target in &snapshot.targets {
                        if let Some(atom) = self.atoms.name_to_atom(&self.conn, &target.target) {
                            if !advertised.contains(&atom) {
                                advertised.push(atom);
                            }
                        }
                    }
                }
                ManagerState::Idle | ManagerState::Cleared => {
                    self.send_selection_notify(req, x11rb::NONE);
                    return;
                }
            }

            let _ = self.conn.change_property32(
                PropMode::REPLACE,
                req.requestor,
                property,
                self.atoms.atom_type,
                &advertised,
            );
            self.send_selection_notify(req, property);
            return;
        }

        // 2. Запрос TIMESTAMP
        if req.target == self.atoms.timestamp {
            let _ = self.conn.change_property32(
                PropMode::REPLACE,
                req.requestor,
                property,
                self.atoms.integer,
                &[self.selection_timestamp],
            );
            self.send_selection_notify(req, property);
            return;
        }

        // 3. Запрос конкретного payload
        let payload_to_serve: Option<(Atom, u8, Vec<u8>)> = match &self.state {
            ManagerState::ServingTemporaryText { text } => {
                let is_text_target = req.target == self.atoms.utf8_string
                    || req.target == self.atoms.text_plain_utf8
                    || req.target == self.atoms.text_plain
                    || req.target == self.atoms.string
                    || req.target == self.atoms.text;

                if !is_text_target {
                    None
                } else {
                    let type_atom = if req.target == self.atoms.string {
                        self.atoms.string
                    } else {
                        self.atoms.utf8_string
                    };
                    Some((type_atom, 8, text.as_bytes().to_vec()))
                }
            }
            ManagerState::ServingRestored { snapshot } => {
                let target_name = self.atoms.atom_to_name(&self.conn, req.target);
                target_name.as_ref().and_then(|name| {
                    snapshot
                        .targets
                        .iter()
                        .find(|t| &t.target == name)
                        .map(|p| {
                            let type_atom = self
                                .atoms
                                .name_to_atom(&self.conn, &p.type_atom)
                                .unwrap_or(req.target);
                            (type_atom, p.format, p.bytes.clone())
                        })
                })
            }
            ManagerState::Idle | ManagerState::Cleared => None,
        };

        if let Some((type_atom, format, bytes)) = payload_to_serve {
            self.serve_payload(req, property, type_atom, format, &bytes);
        } else {
            self.send_selection_notify(req, x11rb::NONE);
        }
    }

    fn serve_payload(
        &mut self,
        req: SelectionRequestEvent,
        property: Atom,
        type_atom: Atom,
        format: u8,
        bytes: &[u8],
    ) {
        let data_len = match format {
            16 => (bytes.len() / 2) as u32,
            32 => (bytes.len() / 4) as u32,
            _ => bytes.len() as u32,
        };

        if bytes.len() <= INCR_CHUNK_SIZE {
            // Direct transfer
            let _ = self.conn.change_property(
                PropMode::REPLACE,
                req.requestor,
                property,
                type_atom,
                format,
                data_len,
                bytes,
            );
            let _ = self.conn.flush();
            self.send_selection_notify(req, property);
        } else {
            // INCR transfer
            self.serve_incr(req, property, type_atom, format, bytes);
        }
    }

    fn serve_incr(
        &mut self,
        req: SelectionRequestEvent,
        property: Atom,
        type_atom: Atom,
        format: u8,
        bytes: &[u8],
    ) {
        // 1. Выбираем PropertyChangeMask и StructureNotifyMask на окне requestor
        let _ = self.conn.change_window_attributes(
            req.requestor,
            &ChangeWindowAttributesAux::new()
                .event_mask(EventMask::PROPERTY_CHANGE | EventMask::STRUCTURE_NOTIFY),
        );
        let _ = self.conn.flush();

        // 2. Объявляем INCR transfer
        let len_u32 = bytes.len() as u32;
        let _ = self.conn.change_property32(
            PropMode::REPLACE,
            req.requestor,
            property,
            self.atoms.incr,
            &[len_u32],
        );
        self.send_selection_notify(req, property);
        let _ = self.conn.flush();

        // 3. Отправляем чанки по мере удаления свойства requestor'ом
        let mut offset = 0;
        let total = bytes.len();

        while offset < total {
            // Ждем, пока requestor удалит свойство (Property::DELETE)
            if !self.wait_for_property_delete(req.requestor, property, INCR_CHUNK_TIMEOUT) {
                return;
            }

            let end = (offset + INCR_CHUNK_SIZE).min(total);
            let chunk = &bytes[offset..end];
            let data_len = match format {
                16 => (chunk.len() / 2) as u32,
                32 => (chunk.len() / 4) as u32,
                _ => chunk.len() as u32,
            };
            let _ = self.conn.change_property(
                PropMode::REPLACE,
                req.requestor,
                property,
                type_atom,
                format,
                data_len,
                chunk,
            );
            let _ = self.conn.flush();
            offset = end;
        }

        // 4. Завершающий нулевой чанк
        if !self.wait_for_property_delete(req.requestor, property, INCR_CHUNK_TIMEOUT) {
            return;
        }
        let _ = self.conn.change_property(
            PropMode::REPLACE,
            req.requestor,
            property,
            type_atom,
            format,
            0,
            &[],
        );
        let _ = self.conn.flush();

        // 5. Ожидаем подтверждения получения терминатора
        let _ = self.wait_for_property_delete(req.requestor, property, INCR_CHUNK_TIMEOUT);
    }

    fn wait_for_property_delete(
        &mut self,
        target_win: Window,
        property: Atom,
        timeout: Duration,
    ) -> bool {
        let start = Instant::now();
        while start.elapsed() < timeout {
            if self.state == ManagerState::Cleared {
                return false;
            }
            let event = self.conn.poll_for_event().ok().flatten();
            if let Some(event) = event {
                match event {
                    x11rb::protocol::Event::PropertyNotify(pn)
                        if pn.window == target_win
                            && pn.atom == property
                            && pn.state == Property::DELETE =>
                    {
                        return true;
                    }
                    x11rb::protocol::Event::DestroyNotify(dn) if dn.window == target_win => {
                        return false;
                    }
                    x11rb::protocol::Event::SelectionClear(clear) => {
                        self.handle_selection_clear(clear);
                        if self.state == ManagerState::Cleared {
                            return false;
                        }
                    }
                    x11rb::protocol::Event::SelectionRequest(req) => {
                        self.handle_selection_request(req);
                    }
                    _ => {}
                }
            }
            thread::sleep(Duration::from_millis(5));
        }
        false
    }

    fn send_selection_notify(&self, req: SelectionRequestEvent, property: Atom) {
        let event = SelectionNotifyEvent {
            response_type: x11rb::protocol::xproto::SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: req.time,
            requestor: req.requestor,
            selection: req.selection,
            target: req.target,
            property,
        };
        let _ = self
            .conn
            .send_event(false, req.requestor, EventMask::NO_EVENT, event);
        let _ = self.conn.flush();
    }

    fn execute_snapshot(&mut self) -> Result<X11ClipboardSnapshot, X11ClipboardError> {
        let owner_reply = self
            .conn
            .get_selection_owner(self.atoms.clipboard)
            .map_err(|e| X11ClipboardError::Connection(e.to_string()))?
            .reply()
            .map_err(|e| X11ClipboardError::Connection(e.to_string()))?;

        let owner = owner_reply.owner;
        if owner == x11rb::NONE {
            return Ok(X11ClipboardSnapshot::empty());
        }

        if owner == self.window {
            match &self.state {
                ManagerState::ServingRestored { snapshot } => {
                    let mut rebased = snapshot.clone();
                    rebased.source_owner = Some(self.window);
                    rebased.timestamp = self.selection_timestamp;
                    return Ok(rebased);
                }
                ManagerState::ServingTemporaryText { text } => {
                    let text_bytes = text.as_bytes().to_vec();
                    let targets = vec![
                        X11TargetPayload {
                            target: "UTF8_STRING".into(),
                            type_atom: "UTF8_STRING".into(),
                            format: 8,
                            bytes: text_bytes.clone(),
                        },
                        X11TargetPayload {
                            target: "text/plain;charset=utf-8".into(),
                            type_atom: "UTF8_STRING".into(),
                            format: 8,
                            bytes: text_bytes.clone(),
                        },
                        X11TargetPayload {
                            target: "text/plain".into(),
                            type_atom: "UTF8_STRING".into(),
                            format: 8,
                            bytes: text_bytes.clone(),
                        },
                        X11TargetPayload {
                            target: "STRING".into(),
                            type_atom: "STRING".into(),
                            format: 8,
                            bytes: text_bytes.clone(),
                        },
                        X11TargetPayload {
                            target: "TEXT".into(),
                            type_atom: "UTF8_STRING".into(),
                            format: 8,
                            bytes: text_bytes,
                        },
                    ];
                    return Ok(X11ClipboardSnapshot {
                        targets,
                        source_owner: Some(self.window),
                        timestamp: self.selection_timestamp,
                    });
                }
                _ => {}
            }
        }

        // 1. Запрашиваем TARGETS
        let convert_time = x11rb::CURRENT_TIME;
        self.conn
            .convert_selection(
                self.window,
                self.atoms.clipboard,
                self.atoms.targets,
                self.transfer_prop,
                convert_time,
            )
            .map_err(|e| X11ClipboardError::Connection(e.to_string()))?;
        self.conn
            .flush()
            .map_err(|e| X11ClipboardError::Connection(e.to_string()))?;

        let notify = self.wait_for_selection_notify(owner, self.atoms.targets, TRANSFER_TIMEOUT)?;
        if notify.property == x11rb::NONE {
            return Err(X11ClipboardError::SnapshotFailed(
                "owner отклонил запрос TARGETS (fail-closed)".into(),
            ));
        }

        let targets_prop = self
            .conn
            .get_property(
                true,
                self.window,
                self.transfer_prop,
                AtomEnum::ANY,
                0,
                1024,
            )
            .map_err(|e| X11ClipboardError::Connection(e.to_string()))?
            .reply()
            .map_err(|e| X11ClipboardError::Connection(e.to_string()))?;

        let mut target_atoms = Vec::new();
        let (chunks, _) = targets_prop.value.as_chunks::<4>();
        for chunk in chunks {
            let atom = Atom::from(u32::from_ne_bytes(*chunk));
            target_atoms.push(atom);
        }

        let mut payloads = Vec::new();
        let mut total_bytes = 0;

        // 2. Считываем каждый payload target
        for target_atom in target_atoms {
            let name = match self.atoms.atom_to_name(&self.conn, target_atom) {
                Some(n) => n,
                None => continue,
            };

            // Пропускаем служебные атомы
            if is_service_atom(&name) {
                continue;
            }

            // Проверяем, что owner не изменился и не исчез
            let curr_owner = self
                .conn
                .get_selection_owner(self.atoms.clipboard)
                .map_err(|e| X11ClipboardError::Connection(e.to_string()))?
                .reply()
                .map_err(|e| X11ClipboardError::Connection(e.to_string()))?
                .owner;
            if curr_owner != owner {
                return Err(X11ClipboardError::OwnerDisappeared);
            }

            self.conn
                .convert_selection(
                    self.window,
                    self.atoms.clipboard,
                    target_atom,
                    self.transfer_prop,
                    convert_time,
                )
                .map_err(|e| X11ClipboardError::Connection(e.to_string()))?;
            self.conn
                .flush()
                .map_err(|e| X11ClipboardError::Connection(e.to_string()))?;

            let notify = self.wait_for_selection_notify(owner, target_atom, TRANSFER_TIMEOUT)?;
            if notify.property == x11rb::NONE {
                return Err(X11ClipboardError::SnapshotFailed(format!(
                    "owner отклонил чтение target '{name}' (fail-closed)"
                )));
            }

            let initial_prop = self
                .conn
                .get_property(
                    false,
                    self.window,
                    self.transfer_prop,
                    AtomEnum::ANY,
                    0,
                    1024,
                )
                .map_err(|e| X11ClipboardError::Connection(e.to_string()))?
                .reply()
                .map_err(|e| X11ClipboardError::Connection(e.to_string()))?;

            let target_payload = if initial_prop.type_ == self.atoms.incr {
                // INCR receive state machine
                self.receive_incr(owner, &name, &mut total_bytes)?
            } else {
                // Direct transfer: удаляем свойство и забираем байты
                let prop_del = self
                    .conn
                    .get_property(
                        true,
                        self.window,
                        self.transfer_prop,
                        AtomEnum::ANY,
                        0,
                        (MAX_CLIPBOARD_MEMORY / 4) as u32,
                    )
                    .map_err(|e| X11ClipboardError::Connection(e.to_string()))?
                    .reply()
                    .map_err(|e| X11ClipboardError::Connection(e.to_string()))?;

                if prop_del.bytes_after > 0 {
                    return Err(X11ClipboardError::MemoryCapExceeded(
                        total_bytes + prop_del.value.len() + prop_del.bytes_after as usize,
                    ));
                }

                total_bytes += prop_del.value.len();
                if total_bytes > MAX_CLIPBOARD_MEMORY {
                    return Err(X11ClipboardError::MemoryCapExceeded(total_bytes));
                }

                let type_name = self
                    .atoms
                    .atom_to_name(&self.conn, prop_del.type_)
                    .unwrap_or_else(|| name.clone());

                X11TargetPayload {
                    target: name,
                    type_atom: type_name,
                    format: prop_del.format,
                    bytes: prop_del.value,
                }
            };

            payloads.push(target_payload);
        }

        // Финальная проверка целостности owner
        let final_owner = self
            .conn
            .get_selection_owner(self.atoms.clipboard)
            .map_err(|e| X11ClipboardError::Connection(e.to_string()))?
            .reply()
            .map_err(|e| X11ClipboardError::Connection(e.to_string()))?
            .owner;
        if final_owner != owner {
            return Err(X11ClipboardError::OwnerDisappeared);
        }

        Ok(X11ClipboardSnapshot {
            targets: payloads,
            source_owner: Some(owner),
            timestamp: notify.time,
        })
    }

    fn receive_incr(
        &mut self,
        expected_owner: Window,
        target_name: &str,
        total_memory: &mut usize,
    ) -> Result<X11TargetPayload, X11ClipboardError> {
        // Читаем заявленный размер
        let initial = self
            .conn
            .get_property(true, self.window, self.transfer_prop, AtomEnum::ANY, 0, 1)
            .map_err(|e| X11ClipboardError::Connection(e.to_string()))?
            .reply()
            .map_err(|e| X11ClipboardError::Connection(e.to_string()))?;

        if initial.value.len() >= 4 {
            let announced = u32::from_ne_bytes(initial.value[0..4].try_into().unwrap()) as usize;
            if *total_memory + announced > MAX_CLIPBOARD_MEMORY {
                return Err(X11ClipboardError::MemoryCapExceeded(
                    *total_memory + announced,
                ));
            }
        }

        self.conn
            .flush()
            .map_err(|e| X11ClipboardError::Connection(e.to_string()))?;

        let mut accumulated = Vec::new();
        let mut actual_type = self.atoms.string;
        let mut actual_format = 8;

        let start = Instant::now();
        loop {
            if start.elapsed() > TRANSFER_TIMEOUT {
                return Err(X11ClipboardError::Timeout("INCR receive timeout".into()));
            }

            // Проверяем статус owner
            let curr_owner = self
                .conn
                .get_selection_owner(self.atoms.clipboard)
                .map_err(|e| X11ClipboardError::Connection(e.to_string()))?
                .reply()
                .map_err(|e| X11ClipboardError::Connection(e.to_string()))?
                .owner;
            if curr_owner != expected_owner {
                return Err(X11ClipboardError::OwnerDisappeared);
            }

            // Ждем PropertyNotify::NewValue
            let chunk_arrived = self.wait_for_property_new_value(
                expected_owner,
                self.transfer_prop,
                INCR_CHUNK_TIMEOUT,
            )?;
            if !chunk_arrived {
                return Err(X11ClipboardError::Timeout(
                    "INCR chunk arrival timeout".into(),
                ));
            }

            let chunk_prop = self
                .conn
                .get_property(
                    true,
                    self.window,
                    self.transfer_prop,
                    AtomEnum::ANY,
                    0,
                    (MAX_CLIPBOARD_MEMORY / 4) as u32,
                )
                .map_err(|e| X11ClipboardError::Connection(e.to_string()))?
                .reply()
                .map_err(|e| X11ClipboardError::Connection(e.to_string()))?;

            if chunk_prop.type_ != self.atoms.incr && chunk_prop.type_ != x11rb::NONE {
                actual_type = chunk_prop.type_;
                actual_format = chunk_prop.format;
            }

            if chunk_prop.value.is_empty() {
                // Нулевой чанк-терминатор: подтверждаем удаление и завершаем прием
                self.conn
                    .flush()
                    .map_err(|e| X11ClipboardError::Connection(e.to_string()))?;
                break;
            }

            *total_memory += chunk_prop.value.len();
            if *total_memory > MAX_CLIPBOARD_MEMORY {
                return Err(X11ClipboardError::MemoryCapExceeded(*total_memory));
            }

            accumulated.extend_from_slice(&chunk_prop.value);
            self.conn
                .flush()
                .map_err(|e| X11ClipboardError::Connection(e.to_string()))?;
        }

        let type_name = self
            .atoms
            .atom_to_name(&self.conn, actual_type)
            .unwrap_or_else(|| target_name.to_string());

        Ok(X11TargetPayload {
            target: target_name.to_string(),
            type_atom: type_name,
            format: actual_format,
            bytes: accumulated,
        })
    }

    fn wait_for_property_new_value(
        &mut self,
        expected_owner: Window,
        property: Atom,
        timeout: Duration,
    ) -> Result<bool, X11ClipboardError> {
        let start = Instant::now();
        while start.elapsed() < timeout {
            let curr_owner = self
                .conn
                .get_selection_owner(self.atoms.clipboard)
                .map_err(|e| X11ClipboardError::Connection(e.to_string()))?
                .reply()
                .map_err(|e| X11ClipboardError::Connection(e.to_string()))?
                .owner;
            if curr_owner != expected_owner {
                return Err(X11ClipboardError::OwnerDisappeared);
            }

            let event = self.conn.poll_for_event().ok().flatten();
            if let Some(event) = event {
                match event {
                    x11rb::protocol::Event::PropertyNotify(pn)
                        if pn.window == self.window
                            && pn.atom == property
                            && pn.state == Property::NEW_VALUE =>
                    {
                        return Ok(true);
                    }
                    x11rb::protocol::Event::SelectionClear(clear) => {
                        self.handle_selection_clear(clear);
                    }
                    x11rb::protocol::Event::SelectionRequest(req) => {
                        self.handle_selection_request(req);
                    }
                    _ => {}
                }
            }
            thread::sleep(Duration::from_millis(5));
        }
        Ok(false)
    }

    fn wait_for_selection_notify(
        &mut self,
        expected_owner: Window,
        target: Atom,
        timeout: Duration,
    ) -> Result<SelectionNotifyEvent, X11ClipboardError> {
        let start = Instant::now();
        while start.elapsed() < timeout {
            let curr_owner = self
                .conn
                .get_selection_owner(self.atoms.clipboard)
                .map_err(|e| X11ClipboardError::Connection(e.to_string()))?
                .reply()
                .map_err(|e| X11ClipboardError::Connection(e.to_string()))?
                .owner;
            if curr_owner != expected_owner {
                return Err(X11ClipboardError::OwnerDisappeared);
            }

            let event = self.conn.poll_for_event().ok().flatten();
            if let Some(event) = event {
                match event {
                    x11rb::protocol::Event::SelectionNotify(sn)
                        if sn.requestor == self.window
                            && sn.selection == self.atoms.clipboard
                            && sn.target == target =>
                    {
                        return Ok(sn);
                    }
                    x11rb::protocol::Event::SelectionClear(clear) => {
                        self.handle_selection_clear(clear);
                    }
                    x11rb::protocol::Event::SelectionRequest(req) => {
                        self.handle_selection_request(req);
                    }
                    _ => {}
                }
            }
            thread::sleep(Duration::from_millis(5));
        }
        Err(X11ClipboardError::Timeout("SelectionNotify timeout".into()))
    }

    fn resolve_external_owner(&self, window: Window) -> ExternalOwnerResolution {
        resolve_external_owner_with_resolver(&self.conn, &self.atoms, window, &RealProcExeResolver)
    }

    fn execute_offer_temporary_text(
        &mut self,
        text: String,
        expected_owner: Option<u32>,
        attempt: usize,
    ) -> Result<(), X11ClipboardError> {
        let curr_owner = self
            .conn
            .get_selection_owner(self.atoms.clipboard)
            .map_err(|e| X11ClipboardError::Connection(e.to_string()))?
            .reply()
            .map_err(|e| X11ClipboardError::Connection(e.to_string()))?
            .owner;

        let snap_owner_class = classify_clipboard_owner(expected_owner, self.window);
        let curr_owner_opt = if curr_owner == x11rb::NONE {
            None
        } else {
            Some(curr_owner)
        };
        let curr_owner_class = classify_clipboard_owner(curr_owner_opt, self.window);

        let snap_res = if snap_owner_class == OwnerClassification::External {
            expected_owner.map(|w| self.resolve_external_owner(w).format_resolution())
        } else {
            None
        };
        let curr_res = if curr_owner_class == OwnerClassification::External {
            curr_owner_opt.map(|w| self.resolve_external_owner(w).format_resolution())
        } else {
            None
        };

        let record = ClipboardDiagRecord {
            attempt,
            manager_window: self.window,
            snapshot_owner: expected_owner,
            offer_current_owner: curr_owner_opt,
            snapshot_owner_class: snap_owner_class,
            offer_owner_class: curr_owner_class,
            manager_state: self.state.as_str(),
            snapshot_owner_resolution: snap_res,
            offer_owner_resolution: curr_res,
        };
        eprintln!("{}", record.format());

        // Race check
        let expected = expected_owner.unwrap_or(x11rb::NONE);
        if curr_owner != expected {
            return Err(X11ClipboardError::RaceDetected);
        }

        // Становимся owner CLIPBOARD
        let now = x11rb::CURRENT_TIME;
        self.conn
            .set_selection_owner(self.window, self.atoms.clipboard, now)
            .map_err(|e| X11ClipboardError::Connection(e.to_string()))?;
        self.conn
            .flush()
            .map_err(|e| X11ClipboardError::Connection(e.to_string()))?;

        let confirmed_owner = self
            .conn
            .get_selection_owner(self.atoms.clipboard)
            .map_err(|e| X11ClipboardError::Connection(e.to_string()))?
            .reply()
            .map_err(|e| X11ClipboardError::Connection(e.to_string()))?
            .owner;

        if confirmed_owner != self.window {
            return Err(X11ClipboardError::SnapshotFailed(
                "не удалось захватить владение CLIPBOARD".into(),
            ));
        }

        self.selection_timestamp = now;
        self.state = ManagerState::ServingTemporaryText { text };
        self.transaction_generation = self.transaction_generation.saturating_add(1);
        Ok(())
    }

    fn execute_prove_temporary_text_current(
        &mut self,
    ) -> Result<TemporaryClipboardProof, X11ClipboardError> {
        let owner = self
            .conn
            .get_selection_owner(self.atoms.clipboard)
            .map_err(|e| X11ClipboardError::Connection(e.to_string()))?
            .reply()
            .map_err(|e| X11ClipboardError::Connection(e.to_string()))?
            .owner;

        if !matches!(self.state, ManagerState::ServingTemporaryText { .. }) || owner != self.window
        {
            if matches!(self.state, ManagerState::ServingTemporaryText { .. }) {
                self.state = ManagerState::Cleared;
                self.transaction_generation = self.transaction_generation.saturating_add(1);
            }
            return Err(X11ClipboardError::TemporaryOwnershipUnproven);
        }

        Ok(TemporaryClipboardProof {
            owner,
            generation: self.transaction_generation,
        })
    }

    fn execute_restore(&mut self, snapshot: X11ClipboardSnapshot) -> Result<(), X11ClipboardError> {
        // Проверяем: не было ли нового пользовательского Copy во время paste
        let curr_owner = self
            .conn
            .get_selection_owner(self.atoms.clipboard)
            .map_err(|e| X11ClipboardError::Connection(e.to_string()))?
            .reply()
            .map_err(|e| X11ClipboardError::Connection(e.to_string()))?
            .owner;

        // Если владение уже потеряно (SelectionClear или другой owner во время временного владения),
        // новый Copy пользователя побеждает: НЕ перезахватывать ownership!
        if self.state == ManagerState::Cleared
            || (matches!(self.state, ManagerState::ServingTemporaryText { .. })
                && curr_owner != self.window)
        {
            self.state = ManagerState::Cleared;
            self.transaction_generation = self.transaction_generation.saturating_add(1);
            return Ok(());
        }

        if snapshot.is_empty() {
            let _ = self.conn.set_selection_owner(
                x11rb::NONE,
                self.atoms.clipboard,
                x11rb::CURRENT_TIME,
            );
            let _ = self.conn.flush();
            self.state = ManagerState::Idle;
            self.transaction_generation = self.transaction_generation.saturating_add(1);
            return Ok(());
        }

        let now = x11rb::CURRENT_TIME;
        self.conn
            .set_selection_owner(self.window, self.atoms.clipboard, now)
            .map_err(|e| X11ClipboardError::Connection(e.to_string()))?;
        self.conn
            .flush()
            .map_err(|e| X11ClipboardError::Connection(e.to_string()))?;

        let confirmed_owner = self
            .conn
            .get_selection_owner(self.atoms.clipboard)
            .map_err(|e| X11ClipboardError::Connection(e.to_string()))?
            .reply()
            .map_err(|e| X11ClipboardError::Connection(e.to_string()))?
            .owner;

        if confirmed_owner != self.window {
            return Err(X11ClipboardError::SnapshotFailed(
                "не удалось восстановить владение CLIPBOARD".into(),
            ));
        }

        self.selection_timestamp = now;
        self.state = ManagerState::ServingRestored { snapshot };
        self.transaction_generation = self.transaction_generation.saturating_add(1);
        Ok(())
    }

    fn execute_clear(&mut self) -> Result<(), X11ClipboardError> {
        let _ =
            self.conn
                .set_selection_owner(x11rb::NONE, self.atoms.clipboard, x11rb::CURRENT_TIME);
        let _ = self.conn.flush();
        self.state = ManagerState::Idle;
        self.transaction_generation = self.transaction_generation.saturating_add(1);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_telemetry_manager_owner_is_self() {
        let manager_win: u32 = 0x1200001;

        // 1. Классификация Some(manager_win) должна возвращать SelfOwner ("self")
        let class = classify_clipboard_owner(Some(manager_win), manager_win);
        assert_eq!(class, OwnerClassification::SelfOwner);
        assert_eq!(class.as_str(), "self");

        // Форматирование окна менеджера
        let formatted = format_owner_window(Some(manager_win));
        assert_eq!(formatted, "0x1200001");

        // Диагностика отражает manager owner -> self
        let diag = format_clipboard_diag(
            1,
            manager_win,
            "Idle",
            Some(manager_win),
            Some(manager_win),
            None,
            None,
        );

        assert!(diag.contains("attempt=1"));
        assert!(diag.contains("manager_window=0x1200001"));
        assert!(diag.contains("snapshot_owner=0x1200001"));
        assert!(diag.contains("offer_current_owner=0x1200001"));
        assert!(diag.contains("snapshot_owner_class=self"));
        assert!(diag.contains("offer_owner_class=self"));
    }

    #[test]
    fn test_telemetry_x11_none_is_none() {
        let manager_win: u32 = 0x1200001;

        // 2. Классификация Some(0) и None должна возвращать None ("none")
        let class_none = classify_clipboard_owner(None, manager_win);
        assert_eq!(class_none, OwnerClassification::None);
        assert_eq!(class_none.as_str(), "none");

        let class_zero = classify_clipboard_owner(Some(x11rb::NONE), manager_win);
        assert_eq!(class_zero, OwnerClassification::None);
        assert_eq!(class_zero.as_str(), "none");

        // Форматирование окна NONE
        assert_eq!(format_owner_window(None), "NONE");
        assert_eq!(format_owner_window(Some(x11rb::NONE)), "NONE");

        // Диагностика отражает X11 NONE -> none
        let diag =
            format_clipboard_diag(1, manager_win, "Idle", None, Some(x11rb::NONE), None, None);

        assert!(diag.contains("snapshot_owner=NONE"));
        assert!(diag.contains("offer_current_owner=NONE"));
        assert!(diag.contains("snapshot_owner_class=none"));
        assert!(diag.contains("offer_owner_class=none"));
    }

    #[test]
    fn test_telemetry_other_window_is_external() {
        let manager_win: u32 = 0x1200001;
        let other_win: u32 = 0x340000a;

        // 3. Другой window ID -> external
        let class = classify_clipboard_owner(Some(other_win), manager_win);
        assert_eq!(class, OwnerClassification::External);
        assert_eq!(class.as_str(), "external");

        assert_eq!(format_owner_window(Some(other_win)), "0x340000a");

        // Без метаданных: unresolved_external, без угадывания
        let unresolved = ExternalOwnerResolution::unresolved(other_win);
        assert!(unresolved.is_unresolved());
        assert_eq!(unresolved.format_resolution(), "unresolved_external");

        let diag_unresolved = format_clipboard_diag(
            1,
            manager_win,
            "Idle",
            Some(other_win),
            Some(other_win),
            Some(&unresolved.format_resolution()),
            Some(&unresolved.format_resolution()),
        );

        assert!(diag_unresolved.contains("snapshot_owner=0x340000a"));
        assert!(diag_unresolved.contains("offer_current_owner=0x340000a"));
        assert!(diag_unresolved.contains("snapshot_owner_class=external"));
        assert!(diag_unresolved.contains("offer_owner_class=external"));
        assert!(diag_unresolved.contains("snapshot_owner_resolution=unresolved_external"));
        assert!(diag_unresolved.contains("offer_owner_resolution=unresolved_external"));

        // Со структурными метаданными
        let resolved = ExternalOwnerResolution {
            window_id: other_win,
            pid: Some(4242),
            wm_class: Some(("chatgpt".into(), "ChatGPT".into())),
            executable: Some("/usr/lib/example-desktop/ExampleDesktop".into()),
        };
        assert!(!resolved.is_unresolved());
        let res_str = resolved.format_resolution();
        assert!(res_str.contains("window_id=0x340000a"));
        assert!(res_str.contains("pid=4242"));
        assert!(res_str.contains("wm_class=[\"chatgpt\", \"ChatGPT\"]"));
        assert!(res_str.contains("exe=/usr/lib/example-desktop/ExampleDesktop"));
    }

    #[test]
    fn test_telemetry_manager_state_reflected_correctly() {
        // 4. Корректное отражение всех состояний менеджера
        assert_eq!(ManagerState::Idle.as_str(), "Idle");
        assert_eq!(
            ManagerState::ServingTemporaryText {
                text: "test".into()
            }
            .as_str(),
            "ServingTemporaryText"
        );
        assert_eq!(
            ManagerState::ServingRestored {
                snapshot: X11ClipboardSnapshot::empty()
            }
            .as_str(),
            "ServingRestored"
        );
        assert_eq!(ManagerState::Cleared.as_str(), "Cleared");

        assert_eq!(ManagerStateSummary::Idle.as_str(), "Idle");
        assert_eq!(
            ManagerStateSummary::ServingTemporaryText.as_str(),
            "ServingTemporaryText"
        );
        assert_eq!(
            ManagerStateSummary::ServingRestored { target_count: 5 }.as_str(),
            "ServingRestored"
        );
        assert_eq!(ManagerStateSummary::Cleared.as_str(), "Cleared");

        // Проверяем отражение в телеметрии каждого состояния
        for state in [
            ManagerState::Idle.as_str(),
            ManagerState::ServingTemporaryText { text: "x".into() }.as_str(),
            ManagerState::ServingRestored {
                snapshot: X11ClipboardSnapshot::empty(),
            }
            .as_str(),
            ManagerState::Cleared.as_str(),
        ] {
            let diag = format_clipboard_diag(1, 0x1000, state, None, None, None, None);
            assert!(diag.contains(&format!("manager_state={state}")));
        }
    }

    #[test]
    fn test_telemetry_exact_multiline_format() {
        let diag = format_clipboard_diag(
            2,
            0x1200001,
            "Idle",
            Some(0x2400005),
            Some(0x1200001),
            Some("unresolved_external"),
            None,
        );

        let expected = "\
clipboard_diag:
  attempt=2
  manager_window=0x1200001
  snapshot_owner=0x2400005
  offer_current_owner=0x1200001
  snapshot_owner_class=external
  offer_owner_class=self
  manager_state=Idle
  snapshot_owner_resolution=unresolved_external";

        assert_eq!(diag, expected);
    }

    #[test]
    fn test_privacy_contract_no_payload_in_clipboard_diag() {
        let diag = format_clipboard_diag(
            1,
            0x100,
            "Idle",
            Some(0x200),
            Some(0x300),
            Some("unresolved_external"),
            Some("unresolved_external"),
        );

        // Проверяем отсутствие payload, audio, mime, transcript, token, secret
        for forbidden in [
            "payload",
            "audio",
            "mime",
            "transcript",
            "token",
            "secret",
            "TARGETS",
            "bytes",
            "gemini",
        ] {
            assert!(
                !diag.to_lowercase().contains(forbidden),
                "Диагностика не должна содержать '{forbidden}'"
            );
        }
    }

    #[test]
    fn test_clipboard_diag_record_constructor_and_format() {
        let record = ClipboardDiagRecord::new(
            1,
            0x100,
            "Idle",
            Some(0x100),
            Some(0x200),
            None,
            Some("unresolved_external".to_string()),
        );

        assert_eq!(record.snapshot_owner_class, OwnerClassification::SelfOwner);
        assert_eq!(record.offer_owner_class, OwnerClassification::External);
        let formatted = record.format();
        assert!(formatted.contains("snapshot_owner_class=self"));
        assert!(formatted.contains("offer_owner_class=external"));
        assert!(formatted.contains("offer_owner_resolution=unresolved_external"));
    }
}
