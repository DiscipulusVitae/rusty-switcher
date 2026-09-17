pub mod audio;
pub mod clipboard;
pub mod focus_guard;
pub mod focused_text;
pub mod fragment_postprocessor;
pub mod ibus;
pub mod injection;
pub mod led_indicator;
pub mod routing;
pub mod safe_inserter;
pub mod x11;

pub use fragment_postprocessor::{
    ContextBoundary, DeclineReason, FragmentPostprocessor, PostprocessOutcome,
};

pub use focused_text::{
    slice_by_char_indices, ActiveSourceState, AtspiTextAdapter, FocusedTextAcquisition,
    FocusedTextContext, FocusedTextSnapshot, LiveAtspiTextAdapter, MockAtspiTextAdapter,
    ProcessIdentity, RawTextReading, SourceIdentity, TargetSpec, UnavailableReason,
    MAX_AFTER_CARET_CHARS, MAX_BEFORE_CARET_CHARS,
};

pub use clipboard::{
    fixtures as clipboard_fixtures, ClipboardBackend, ClipboardError, ClipboardSnapshot, MimeEntry,
    MockClipboardBackend, MultiMimeClipboardGuard, WlClipboardBackend,
};
pub use focus_guard::{
    check_focus_match, emit_actionable_notification, emit_focus_mismatch_notification,
    notification_disposition, DbusFocusProvider, FocusProvider, MockFocusProvider,
    NotificationDisposition, VoiceNotificationKind, X11FocusProvider,
    RESIDUAL_RISK_INTRA_WINDOW_CARET,
};
pub use ibus::{
    authorize_wayland_target, authorize_wayland_target_with_fallback,
    authorize_wayland_target_with_policy, derive_operation_id, format_ibus_timing_diagnostic,
    format_wayland_permission_denied_structural_fallback_diagnostic, is_codex_desktop_executable,
    is_codex_desktop_wm_class, is_google_chrome_family_wm_class,
    is_ordinary_google_chrome_wm_class, is_proven_chrome_pwa_wm_class,
    is_proven_google_chrome_executable, is_telegram_desktop_executable,
    is_telegram_desktop_wm_class, is_telegram_desktop_wm_class_str, log_ibus_structural_timings,
    probe_ibus_helper_readiness, IBusClient, IBusClientError, IBusCommandPath, IBusCommitResult,
    IBusDeliveryBackend, IBusDeliveryError, IBusDeliveryOutcome, IBusEngineProcess,
    IBusEngineStatus, IBusHelperCapabilities, IBusHelperHandle, IBusPeerAttribution,
    IBusStructuralTimings, MockCommitInvocation, MockIBusClient, MockIBusClientBehavior,
    PromptDeskPwaIdentityPolicy, SocketIBusClient, WaylandAuthorizationKind,
    WaylandTargetAuthorization, WaylandTargetFamily, WaylandTargetIdentity,
    CHROME_CHROMIUM_IDENTIFIERS, CODEX_DESKTOP_EXECUTABLE, CODEX_DESKTOP_WM_CLASS,
    DEFAULT_IBUS_SOCKET_PATH, GOOGLE_CHROME_WM_CLASSES, PROMPT_DESK_PWA_APP_ID,
    PROMPT_DESK_PWA_WM_CLASS_PREFIX, TELEGRAM_DESKTOP_WM_CLASS_PREFIX,
};
pub use injection::{
    DbusPasteInjector, InjectionError, MockInjectorBehavior, MockPasteInjector, PasteInjector,
};
pub use led_indicator::{LayoutLedState, VoiceLedOverlay, VoiceLedStateMachine};
pub use routing::{parse_compositor_client_type, route_active_target, ActiveDeliveryTarget};
pub use safe_inserter::{InsertionError, InsertionOutcome, SafeInserter, DEFAULT_PASTE_SETTLE};

use anyhow::{anyhow, Context, Result};
use base64::Engine;
use evdev::InputEvent;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tokio::time::timeout;
use tokio_tungstenite::{connect_async, tungstenite::Message};

pub const SAMPLE_RATE: u32 = 16_000;
pub const CHANNELS: u16 = 1;
pub const BYTES_PER_SAMPLE: usize = 2;
pub const AUDIO_CHUNK_BYTES: usize = 3_200;
pub const INITIAL_BUFFER_BYTES: usize = 64 * 1024;
pub const AUDIO_CHANNEL_CAPACITY: usize = INITIAL_BUFFER_BYTES.div_ceil(AUDIO_CHUNK_BYTES);
pub const HOLD_THRESHOLD: Duration = Duration::from_millis(350);
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
pub const FINALIZATION_TIMEOUT: Duration = Duration::from_millis(2_500);
pub const POST_ACTIVITY_END_QUIESCENCE: Duration = Duration::from_millis(1_000);
/// Интервал до reconciliation фактического состояния клавиши.
/// Обычно остановка происходит физическим отпусканием клавиши; reconciliation
/// не является синтезом пользовательского события.
pub const VOICE_ATTEMPT_RECONCILIATION_AFTER: Duration = Duration::from_secs(30);
/// Последний bounded failsafe; не ограничивает обычную длительную latch-попытку.
pub const VOICE_ATTEMPT_FINAL_SAFETY_TIMEOUT: Duration = Duration::from_secs(600);

/// Решает, нужно ли завершить попытку по authoritative состоянию evdev-клавиши.
/// `None` консервативно означает «состояние неизвестно» и не завершает попытку,
/// пока не истёк отдельный финальный safety timeout.
pub const fn should_recover_after_key_reconciliation(
    key_is_down: Option<bool>,
    final_safety_expired: bool,
) -> bool {
    final_safety_expired || matches!(key_is_down, Some(false))
}

pub const STARTER_VOCABULARY: &[&str] = &[
    "Визор",
    "Мастер",
    "Разраб",
    "Prompt Desk",
    "Codex",
    "Agy",
    "Rusty",
    "Cargo",
    "systemd",
    "Wayland",
    "GNOME",
    "project-marker",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyAction {
    Start,
    Stop,
    Ignore,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandMessage {
    Start,
    StartSession(u64),
    Stop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HotkeyMode {
    Idle,
    Holding { started: Instant },
    Latched,
}

#[derive(Debug, Clone, Copy)]
pub struct HotkeyStateMachine {
    mode: HotkeyMode,
    threshold: Duration,
}

impl Default for HotkeyStateMachine {
    fn default() -> Self {
        Self::new(HOLD_THRESHOLD)
    }
}

impl HotkeyStateMachine {
    pub const fn new(threshold: Duration) -> Self {
        Self {
            mode: HotkeyMode::Idle,
            threshold,
        }
    }
    pub fn key_down(&mut self, now: Instant, is_repeat: bool) -> HotkeyAction {
        if is_repeat {
            return HotkeyAction::Ignore;
        }
        match self.mode {
            HotkeyMode::Idle => {
                self.mode = HotkeyMode::Holding { started: now };
                HotkeyAction::Start
            }
            HotkeyMode::Latched => {
                self.mode = HotkeyMode::Idle;
                HotkeyAction::Stop
            }
            HotkeyMode::Holding { .. } => HotkeyAction::Ignore,
        }
    }
    pub fn key_up(&mut self, now: Instant) -> HotkeyAction {
        match self.mode {
            HotkeyMode::Holding { started } if now.duration_since(started) < self.threshold => {
                self.mode = HotkeyMode::Latched;
                HotkeyAction::Ignore
            }
            HotkeyMode::Holding { .. } => {
                self.mode = HotkeyMode::Idle;
                HotkeyAction::Stop
            }
            HotkeyMode::Idle | HotkeyMode::Latched => HotkeyAction::Ignore,
        }
    }
    pub fn is_recording(&self) -> bool {
        !matches!(self.mode, HotkeyMode::Idle)
    }

    /// Принудительно завершает текущую попытку и возвращает state machine в idle.
    /// Используется только внутренним bounded recovery при потере KEY_UP.
    pub fn force_stop(&mut self) -> HotkeyAction {
        if self.is_recording() {
            self.mode = HotkeyMode::Idle;
            HotkeyAction::Stop
        } else {
            HotkeyAction::Ignore
        }
    }

    /// Structural state label for diagnostics; does not expose timing or payload data.
    pub fn state_label(&self) -> &'static str {
        match self.mode {
            HotkeyMode::Idle => "idle",
            HotkeyMode::Holding { .. } => "holding",
            HotkeyMode::Latched => "latched",
        }
    }
}

pub const KEY_SCROLLLOCK: u16 = 70;
pub const DEFAULT_PHYSICAL_SCAN_CODE: u32 = 0x70046;
pub const DEFAULT_PHYSICAL_KEY_CODE: u16 = 99; // KEY_SYSRQ
pub const EV_KEY_CODE: u16 = 1;
pub const EV_MSC_CODE: u16 = 4;
pub const MSC_SCAN_CODE: u16 = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhysicalFallbackRule {
    pub device_name: String,
    pub device_phys: Option<String>,
    pub scan_code: u32,
    pub key_code: u16,
}

impl PhysicalFallbackRule {
    pub fn from_config(config: &HotkeyConfig) -> Option<Self> {
        let name = config.physical_device_name.as_ref()?.trim();
        if name.is_empty() {
            return None;
        }
        Some(Self {
            device_name: name.to_string(),
            device_phys: config
                .physical_device_phys
                .as_ref()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            scan_code: config.effective_physical_scan_code(),
            key_code: config.effective_physical_key_code(),
        })
    }

    pub fn matches_device(&self, name: Option<&str>, phys: Option<&str>) -> bool {
        let name_match = match name {
            Some(dev_name) => dev_name == self.device_name,
            None => false,
        };
        let phys_match = match &self.device_phys {
            Some(expected_phys) => phys == Some(expected_phys.as_str()),
            None => true,
        };
        name_match && phys_match
    }
}

#[derive(Debug, Clone)]
pub struct DeviceEventNormalizer {
    is_fallback_device: bool,
    target_scan_code: u32,
    target_key_code: u16,
    pending_scan: bool,
    fallback_key_down: bool,
}

impl DeviceEventNormalizer {
    pub fn new(
        device_name: Option<&str>,
        device_phys: Option<&str>,
        fallback_rule: Option<&PhysicalFallbackRule>,
    ) -> Self {
        let is_fallback = fallback_rule
            .as_ref()
            .map(|r| r.matches_device(device_name, device_phys))
            .unwrap_or(false);
        let scan_code = fallback_rule
            .map(|r| r.scan_code)
            .unwrap_or(DEFAULT_PHYSICAL_SCAN_CODE);
        let key_code = fallback_rule
            .map(|r| r.key_code)
            .unwrap_or(DEFAULT_PHYSICAL_KEY_CODE);

        Self {
            is_fallback_device: is_fallback,
            target_scan_code: scan_code,
            target_key_code: key_code,
            pending_scan: false,
            fallback_key_down: false,
        }
    }

    pub fn standard() -> Self {
        Self {
            is_fallback_device: false,
            target_scan_code: DEFAULT_PHYSICAL_SCAN_CODE,
            target_key_code: DEFAULT_PHYSICAL_KEY_CODE,
            pending_scan: false,
            fallback_key_down: false,
        }
    }

    pub fn reset(&mut self) {
        self.pending_scan = false;
        self.fallback_key_down = false;
    }

    pub fn is_fallback_device(&self) -> bool {
        self.is_fallback_device
    }

    pub fn pending_scan(&self) -> bool {
        self.pending_scan
    }

    pub fn fallback_key_down(&self) -> bool {
        self.fallback_key_down
    }

    pub fn process_event(&mut self, event: &InputEvent) -> Option<i32> {
        self.process_raw_event(event.event_type().0, event.code(), event.value())
    }

    pub fn process_raw_event(&mut self, event_type: u16, code: u16, value: i32) -> Option<i32> {
        match event_type {
            EV_MSC_CODE if code == MSC_SCAN_CODE => {
                if self.is_fallback_device {
                    self.pending_scan = value >= 0 && (value as u32) == self.target_scan_code;
                }
                None
            }
            EV_KEY_CODE => {
                if code == KEY_SCROLLLOCK {
                    self.pending_scan = false;
                    self.fallback_key_down = false;
                    return Some(value);
                }

                if self.is_fallback_device {
                    if self.pending_scan && code == self.target_key_code {
                        self.pending_scan = false;
                        if value == 1 {
                            self.fallback_key_down = true;
                        } else if value == 0 {
                            self.fallback_key_down = false;
                        }
                        return Some(value);
                    }

                    if self.fallback_key_down && code == self.target_key_code && value == 0 {
                        self.pending_scan = false;
                        self.fallback_key_down = false;
                        return Some(0);
                    }

                    if self.fallback_key_down && code == self.target_key_code && value == 2 {
                        self.pending_scan = false;
                        return Some(2);
                    }
                }

                // Any other key event resets pending_scan
                self.pending_scan = false;
                self.fallback_key_down = false;
                None
            }
            _ => None,
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct TranscriptAccumulator {
    finals: Vec<String>,
    interim: Option<String>,
}

impl TranscriptAccumulator {
    pub fn push_interim(&mut self, text: &str) {
        let text = text.trim();
        if !text.is_empty() {
            self.interim = Some(text.to_owned());
        }
    }
    pub fn push_final(&mut self, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        if let Some(previous) = self.finals.last_mut() {
            if text.starts_with(previous.as_str()) {
                *previous = text.to_owned();
                return;
            }
            if previous.starts_with(text) {
                return;
            }
        }
        self.finals.push(text.to_owned());
    }
    pub fn finish(&self) -> String {
        let mut text = self.finals.join(" ");
        if text.is_empty() {
            if let Some(interim) = &self.interim {
                text.clone_from(interim);
            }
        }
        text.trim().to_owned()
    }
    pub fn final_segments(&self) -> &[String] {
        &self.finals
    }
}

#[derive(Debug)]
pub struct InitialAudioBuffer {
    bytes: VecDeque<u8>,
    capacity: usize,
}

impl InitialAudioBuffer {
    pub fn new(capacity: usize) -> Self {
        Self {
            bytes: VecDeque::with_capacity(capacity),
            capacity,
        }
    }
    pub fn push(&mut self, chunk: &[u8]) {
        let overflow = self
            .bytes
            .len()
            .saturating_add(chunk.len())
            .saturating_sub(self.capacity);
        self.bytes.drain(..overflow);
        self.bytes.extend(chunk.iter().copied());
    }
    pub fn drain(&mut self) -> Vec<u8> {
        self.bytes.drain(..).collect()
    }
}

#[derive(Default, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceConfig {
    #[serde(default)]
    pub transcription: TranscriptionConfig,
    #[serde(default)]
    pub hotkey: HotkeyConfig,
    #[serde(default)]
    pub target: TargetConfig,
    #[serde(default)]
    pub ibus: IBusConfig,
}

impl VoiceConfig {
    /// Возвращает эффективный словарь Gemini Live (равен `transcription.vocabulary` ровно).
    pub fn effective_vocabulary(&self) -> Vec<String> {
        self.transcription.effective_vocabulary()
    }
}

pub const RESTART_SERVICE_CMD: &str = "systemctl --user restart rusty-voice-input.service";

/// Конфигурация распознавания речи через Gemini Live API.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptionConfig {
    #[serde(default = "default_mode")]
    pub mode: String,
    /// Канонический словарь терминов Gemini Live.
    /// Полностью настраивается в файле конфигурации; в runtime built-in термины не добавляются.
    #[serde(default)]
    pub vocabulary: Vec<String>,
    /// Rollout gate для context-aware постобработки фрагментов (fragment_postprocessor).
    /// Default — true (при недоступности контекста консервативный fallback на обычный SMART).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_postprocessing: Option<bool>,
}

fn default_mode() -> String {
    "SMART".to_string()
}

pub fn starter_vocabulary() -> Vec<String> {
    STARTER_VOCABULARY
        .iter()
        .map(|s| (*s).to_string())
        .collect()
}

pub fn default_vocabulary() -> Vec<String> {
    starter_vocabulary()
}

/// Объединяет статические defaults (`STARTER_VOCABULARY`) и пользовательские добавления.
///
/// Правила:
/// - Статические entries идут первыми в исходном порядке.
/// - Пользовательские добавления следуют за ними с сохранением порядка.
/// - Пустые строки и строки, состоящие только из пробелов, исключаются.
/// - Пробелы по краям каждого элемента отсекаются (`trim()`).
/// - Повторяющиеся элементы (как дубликаты статических defaults, так и повторы внутри
///   пользовательских additions) удаляются по точному триммированному значению.
pub fn merge_custom_vocabulary<S: AsRef<str>>(user_additions: &[S]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut merged = Vec::with_capacity(STARTER_VOCABULARY.len() + user_additions.len());

    for item in STARTER_VOCABULARY {
        let trimmed = item.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
            merged.push(trimmed.to_string());
        }
    }

    for item in user_additions {
        let trimmed = item.as_ref().trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
            merged.push(trimmed.to_string());
        }
    }

    merged
}

impl Default for TranscriptionConfig {
    fn default() -> Self {
        Self {
            mode: default_mode(),
            vocabulary: Vec::new(),
            context_postprocessing: None,
        }
    }
}

impl TranscriptionConfig {
    /// Возвращает эффективный итоговый словарь для Gemini Live:
    /// равен каноническому `vocabulary` ровно без добавления неявных built-in entries.
    pub fn effective_vocabulary(&self) -> Vec<String> {
        self.vocabulary.clone()
    }

    /// Проверяет, включена ли context-aware постобработка фрагментов (по умолчанию true).
    pub fn context_postprocessing_enabled(&self) -> bool {
        self.context_postprocessing.unwrap_or(true)
    }
}

/// Проверяет и преобразует legacy-конфигурацию (`custom_vocabulary` или отсутствие `transcription.vocabulary`)
/// в каноническую конфигурацию с явным `transcription.vocabulary`.
///
/// Семантика миграции:
/// - Если в `[transcription]` уже задано поле `vocabulary` (включая пустой список `vocabulary = []`),
///   миграция НЕ выполняется (idempotent, возвращает `Ok(None)`).
/// - Если `vocabulary` отсутствует:
///   - Извлекаются элементы legacy `custom_vocabulary` (если присутствуют).
///   - Формируется новый список: former static defaults + `project-marker` + `custom_vocabulary`
///     с сохранением исходного порядка, trim пробелов и дедупликацией.
///   - В тексте конфигурации заменяется блок `custom_vocabulary` на `vocabulary = [...]`.
///   - Проверяется/добавляется заголовочный комментарий с точной командой перезапуска сервиса.
///   - Результат валидируется десериализацией в `VoiceConfig`.
pub fn migrate_legacy_config_str(content: &str) -> Result<Option<String>> {
    let parsed: toml::Value =
        toml::from_str(content).context("cannot parse config TOML for migration")?;

    // 1. Если `transcription.vocabulary` уже присутствует — миграция не требуется.
    if let Some(trans) = parsed.get("transcription").and_then(|t| t.as_table()) {
        if trans.contains_key("vocabulary") {
            return Ok(None);
        }
    }

    // 2. Извлекаем legacy `custom_vocabulary`, если оно есть.
    let mut user_additions = Vec::new();
    if let Some(trans) = parsed.get("transcription") {
        if let Some(custom) = trans.get("custom_vocabulary") {
            if let Some(arr) = custom.as_array() {
                for item in arr {
                    if let Some(s) = item.as_str() {
                        user_additions.push(s.to_string());
                    }
                }
            }
        }
    }

    let merged_vocab = merge_custom_vocabulary(&user_additions);

    // 3. Форматируем блок `vocabulary = [...]`
    let mut vocab_block = String::from("# Канонический словарь терминов Gemini Live.\n# Словарь полностью настраивается здесь; встроенные (built-in) термины в runtime не добавляются.\nvocabulary = [\n");
    for term in &merged_vocab {
        vocab_block.push_str(&format!("    {},\n", serde_json::to_string(term)?));
    }
    vocab_block.push(']');

    // 4. Заменяем в тексте legacy блок или добавляем vocabulary
    let mut new_content = content.to_string();

    if let Some(custom_idx) = new_content.find("custom_vocabulary") {
        let prefix = &new_content[..custom_idx];

        let lines: Vec<&str> = prefix.split('\n').collect();
        let mut backtrack_len = 0;
        for line in lines.iter().rev() {
            let t = line.trim();
            if t.starts_with('#')
                && (t.contains("Пользовательские добавления")
                    || t.contains("custom additions")
                    || t.contains("Статические defaults")
                    || t.contains("CUSTOM_VOCABULARY"))
            {
                backtrack_len += line.len() + 1;
            } else {
                break;
            }
        }
        let replace_start = custom_idx.saturating_sub(backtrack_len);

        let remainder = &new_content[custom_idx..];
        let mut replace_end = custom_idx;
        if let Some(bracket_start) = remainder.find('[') {
            let after_bracket = &remainder[bracket_start..];
            let mut in_quote = false;
            let mut escape = false;
            let mut bracket_end = None;
            for (i, ch) in after_bracket.char_indices() {
                if escape {
                    escape = false;
                    continue;
                }
                if ch == '\\' && in_quote {
                    escape = true;
                    continue;
                }
                if ch == '"' {
                    in_quote = !in_quote;
                    continue;
                }
                if ch == ']' && !in_quote {
                    bracket_end = Some(i);
                    break;
                }
            }
            if let Some(b_end) = bracket_end {
                let abs_end = custom_idx + bracket_start + b_end + 1;
                if abs_end < new_content.len() && new_content.as_bytes()[abs_end] == b'\n' {
                    replace_end = abs_end + 1;
                } else if abs_end + 1 < new_content.len()
                    && &new_content[abs_end..abs_end + 2] == "\r\n"
                {
                    replace_end = abs_end + 2;
                } else {
                    replace_end = abs_end;
                }
            }
        }

        if replace_end > replace_start {
            new_content.replace_range(replace_start..replace_end, &format!("{}\n", vocab_block));
        } else {
            new_content = new_content.replace("custom_vocabulary", "vocabulary");
        }
    } else if let Some(tr_idx) = new_content.find("[transcription]") {
        let after_tr = tr_idx + "[transcription]".len();
        let newline_pos = new_content[after_tr..]
            .find('\n')
            .map(|p| after_tr + p + 1)
            .unwrap_or(after_tr);
        new_content.insert_str(newline_pos, &format!("\n{}\n", vocab_block));
    } else {
        new_content.push_str(&format!(
            "\n[transcription]\nmode = \"SMART\"\n{}\n",
            vocab_block
        ));
    }

    // 5. Обеспечиваем наличие заголовочного комментария с точной командой перезапуска
    if !new_content.contains(RESTART_SERVICE_CMD) {
        let header = format!(
            "# Конфигурация для Rusty Voice Input daemon\n# Конфиг читается при старте daemon, а изменения применяются командой:\n# {}\n\n",
            RESTART_SERVICE_CMD
        );
        if new_content.starts_with("# Конфигурация для Rusty Voice Input daemon") {
            if let Some(first_section) = new_content.find("\n[") {
                new_content = format!("{}{}", header, &new_content[first_section + 1..]);
            } else {
                new_content = format!("{}{}", header, new_content);
            }
        } else {
            new_content = format!("{}{}", header, new_content);
        }
    }

    // 6. Валидируем полученный TOML десериализацией в VoiceConfig
    let re_parsed: VoiceConfig =
        toml::from_str(&new_content).context("migrated TOML failed to parse into VoiceConfig")?;
    if re_parsed.transcription.vocabulary != merged_vocab {
        anyhow::bail!(
            "migration verification failed: parsed vocabulary ({:?}) != expected ({:?})",
            re_parsed.transcription.vocabulary,
            merged_vocab
        );
    }

    Ok(Some(new_content))
}

pub fn migrate_config_file<P: AsRef<Path>>(path: P) -> Result<bool> {
    let path = path.as_ref();
    if !path.exists() {
        return Ok(false);
    }
    let content = std::fs::read_to_string(path)
        .with_context(|| format!("cannot read config file at {:?}", path))?;
    let migrated = migrate_legacy_config_str(&content)
        .with_context(|| format!("cannot migrate config file at {:?}", path))?;
    let Some(new_content) = migrated else {
        return Ok(false);
    };

    let temp_path = path.with_extension(format!("tmp.{}", std::process::id()));
    {
        use std::io::Write as _;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&temp_path)
            .with_context(|| format!("cannot create temp file {:?}", temp_path))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&temp_path, std::fs::Permissions::from_mode(0o600));
        }
        file.write_all(new_content.as_bytes())
            .with_context(|| format!("cannot write to temp file {:?}", temp_path))?;
        file.sync_all()?;
    }
    std::fs::rename(&temp_path, path)
        .with_context(|| format!("cannot rename {:?} to {:?}", temp_path, path))?;

    Ok(true)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotkeyConfig {
    #[serde(default = "default_hold_threshold_ms")]
    pub hold_threshold_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub physical_scan_code: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub physical_key_code: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub physical_device_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub physical_device_phys: Option<String>,
}

fn default_hold_threshold_ms() -> u64 {
    350
}

impl Default for HotkeyConfig {
    fn default() -> Self {
        Self {
            hold_threshold_ms: default_hold_threshold_ms(),
            physical_scan_code: None,
            physical_key_code: None,
            physical_device_name: None,
            physical_device_phys: None,
        }
    }
}

impl HotkeyConfig {
    pub fn is_fallback_enabled(&self) -> bool {
        self.physical_device_name
            .as_deref()
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
    }

    pub fn effective_physical_scan_code(&self) -> u32 {
        self.physical_scan_code
            .unwrap_or(DEFAULT_PHYSICAL_SCAN_CODE)
    }

    pub fn effective_physical_key_code(&self) -> u16 {
        self.physical_key_code.unwrap_or(DEFAULT_PHYSICAL_KEY_CODE)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetConfig {
    #[serde(default = "default_allowed_executable")]
    pub allowed_executable: String,
    #[serde(default = "default_paste_settle_ms")]
    pub paste_settle_ms: u64,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        alias = "fallback_wm_instance",
        alias = "fallback_instance"
    )]
    pub fallback_wm_class_instance: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        alias = "fallback_wm_class",
        alias = "fallback_class"
    )]
    pub fallback_wm_class_class: Option<String>,
}

fn default_allowed_executable() -> String {
    "/usr/lib/example-desktop/ExampleDesktop".to_string()
}

fn default_paste_settle_ms() -> u64 {
    200
}

impl Default for TargetConfig {
    fn default() -> Self {
        Self {
            allowed_executable: default_allowed_executable(),
            paste_settle_ms: default_paste_settle_ms(),
            fallback_wm_class_instance: None,
            fallback_wm_class_class: None,
        }
    }
}

impl TargetConfig {
    pub fn fallback_wm_class(&self) -> Option<(&str, &str)> {
        match (
            &self.fallback_wm_class_instance,
            &self.fallback_wm_class_class,
        ) {
            (Some(inst), Some(cls)) => {
                let inst = inst.trim();
                let cls = cls.trim();
                if !inst.is_empty() && !cls.is_empty() {
                    Some((inst, cls))
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    pub fn is_fallback_enabled(&self) -> bool {
        self.fallback_wm_class().is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IBusConfig {
    #[serde(default = "default_ibus_enabled")]
    pub enabled: bool,
    #[serde(default = "default_ibus_engine_name")]
    pub engine_name: String,
    #[serde(default = "default_ibus_restore_engine")]
    pub restore_engine: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub socket_path: Option<PathBuf>,
    #[serde(default = "default_ibus_activation_timeout_ms")]
    pub activation_timeout_ms: u64,
    #[serde(default = "default_ibus_focus_timeout_ms")]
    pub focus_timeout_ms: u64,
    #[serde(default = "default_ibus_commit_timeout_ms")]
    pub commit_timeout_ms: u64,
    #[serde(default = "default_ibus_settle_ms")]
    pub settle_ms: u64,
    #[serde(default = "default_prompt_desk_pwa_app_id")]
    pub prompt_desk_pwa_app_id: String,
}

fn default_prompt_desk_pwa_app_id() -> String {
    crate::ibus::target::PROMPT_DESK_PWA_APP_ID.to_string()
}

impl IBusConfig {
    pub fn prompt_desk_pwa_policy(&self) -> crate::ibus::target::PromptDeskPwaIdentityPolicy {
        if self.prompt_desk_pwa_app_id.trim().is_empty() {
            crate::ibus::target::PromptDeskPwaIdentityPolicy::default()
        } else {
            crate::ibus::target::PromptDeskPwaIdentityPolicy::new(
                self.prompt_desk_pwa_app_id.trim(),
            )
        }
    }
}

fn default_ibus_enabled() -> bool {
    false
}

fn default_ibus_engine_name() -> String {
    "rusty-voice-delivery".to_string()
}

fn default_ibus_restore_engine() -> String {
    "xkb:us::eng".to_string()
}

fn default_ibus_activation_timeout_ms() -> u64 {
    1500
}

fn default_ibus_focus_timeout_ms() -> u64 {
    2000
}

fn default_ibus_commit_timeout_ms() -> u64 {
    1500
}

fn default_ibus_settle_ms() -> u64 {
    50
}

impl Default for IBusConfig {
    fn default() -> Self {
        Self {
            enabled: default_ibus_enabled(),
            engine_name: default_ibus_engine_name(),
            restore_engine: default_ibus_restore_engine(),
            socket_path: None,
            activation_timeout_ms: default_ibus_activation_timeout_ms(),
            focus_timeout_ms: default_ibus_focus_timeout_ms(),
            commit_timeout_ms: default_ibus_commit_timeout_ms(),
            settle_ms: default_ibus_settle_ms(),
            prompt_desk_pwa_app_id: default_prompt_desk_pwa_app_id(),
        }
    }
}

pub fn default_config_path() -> Option<PathBuf> {
    if let Ok(d) = std::env::var("RUSTY_CONFIG_DIR") {
        let p = PathBuf::from(d.trim());
        if !p.as_os_str().is_empty() {
            return Some(p.join("rusty-voice-input.toml"));
        }
    }
    let home = std::env::var("HOME").ok()?;
    let config_dir = std::env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(home).join(".config"));
    Some(
        config_dir
            .join("rusty-switcher")
            .join("rusty-voice-input.toml"),
    )
}

pub fn default_env_path() -> Option<PathBuf> {
    if let Ok(d) = std::env::var("RUSTY_CONFIG_DIR") {
        let p = PathBuf::from(d.trim());
        if !p.as_os_str().is_empty() {
            return Some(p.join("rusty-voice-input.env"));
        }
    }
    let home = std::env::var("HOME").ok()?;
    let config_dir = std::env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(home).join(".config"));
    Some(
        config_dir
            .join("rusty-switcher")
            .join("rusty-voice-input.env"),
    )
}

pub fn resolve_gemini_api_key() -> Option<String> {
    resolve_gemini_api_key_from(default_env_path().as_deref())
}

pub fn resolve_gemini_api_key_from(env_path: Option<&Path>) -> Option<String> {
    if let Ok(k) = std::env::var("GEMINI_API_KEY") {
        let k = k.trim().to_owned();
        if !k.is_empty() {
            return Some(k);
        }
    }
    if let Ok(k) = std::env::var("GOOGLE_API_KEY") {
        let k = k.trim().to_owned();
        if !k.is_empty() {
            return Some(k);
        }
    }
    if let Some(env_path) = env_path {
        if env_path.is_file() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(meta) = std::fs::metadata(env_path) {
                    let mode = meta.permissions().mode();
                    if mode & 0o077 != 0 {
                        eprintln!(
                            "rusty-voice-input: WARNING: permissions on {:?} are {:o}, expected 0600",
                            env_path,
                            mode & 0o777
                        );
                    }
                }
            }
            if let Ok(content) = std::fs::read_to_string(env_path) {
                for line in content.lines() {
                    let line = line.trim();
                    if line.is_empty() || line.starts_with('#') {
                        continue;
                    }
                    if let Some((key, val)) = line.split_once('=') {
                        let key = key.trim();
                        let val = val.trim().trim_matches('"').trim_matches('\'').to_owned();
                        if (key == "GEMINI_API_KEY" || key == "GOOGLE_API_KEY") && !val.is_empty() {
                            return Some(val);
                        }
                    }
                }
            }
        }
    }
    None
}

impl VoiceConfig {
    pub fn load_from_file_or_default<P: AsRef<Path>>(path: Option<P>) -> Result<Self> {
        if let Some(path) = path {
            let path = path.as_ref();
            if !path.exists() {
                anyhow::bail!("config file not found at {:?}", path);
            }
            let content = std::fs::read_to_string(path)
                .with_context(|| format!("cannot read config file at {:?}", path))?;
            let config: VoiceConfig = toml::from_str(&content)
                .with_context(|| format!("cannot parse config file at {:?}", path))?;
            return Ok(config);
        }
        if let Some(path) = default_config_path() {
            if path.exists() {
                let content = std::fs::read_to_string(&path)
                    .with_context(|| format!("cannot read config file at {:?}", path))?;
                let config: VoiceConfig = toml::from_str(&content)
                    .with_context(|| format!("cannot parse config file at {:?}", path))?;
                return Ok(config);
            }
        }
        Ok(Self::default())
    }
}

#[derive(Clone)]
pub struct GeminiLiveConfig {
    pub api_key: String,
    pub model: String,
    pub vocabulary: Vec<String>,
    pub connect_timeout: Duration,
    pub finalization_timeout: Duration,
    pub post_activity_quiescence: Duration,
    pub mode: String,
    pub endpoint_url: Option<String>,
}

impl std::fmt::Debug for GeminiLiveConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GeminiLiveConfig")
            .field("api_key", &"<REDACTED>")
            .field("model", &self.model)
            .field("vocabulary", &self.vocabulary)
            .field("connect_timeout", &self.connect_timeout)
            .field("finalization_timeout", &self.finalization_timeout)
            .field("post_activity_quiescence", &self.post_activity_quiescence)
            .field("mode", &self.mode)
            .field("endpoint_url", &self.endpoint_url)
            .finish()
    }
}

impl GeminiLiveConfig {
    pub fn from_config(config: &VoiceConfig) -> Result<Self> {
        let api_key = resolve_gemini_api_key().context(
            "GEMINI_API_KEY or GOOGLE_API_KEY is required (in env or ~/.config/rusty-switcher/rusty-voice-input.env)",
        )?;
        Ok(Self::from_config_with_api_key(config, api_key))
    }

    pub fn from_config_with_api_key(config: &VoiceConfig, api_key: impl Into<String>) -> Self {
        let mode = if let Ok(m) = std::env::var("VOICE_MODE") {
            m.trim().to_uppercase()
        } else {
            config.transcription.mode.clone()
        };
        Self {
            api_key: api_key.into(),
            model: "gemini-3.5-transcribe-live".to_owned(),
            vocabulary: config.effective_vocabulary(),
            connect_timeout: CONNECT_TIMEOUT,
            finalization_timeout: FINALIZATION_TIMEOUT,
            post_activity_quiescence: POST_ACTIVITY_END_QUIESCENCE,
            mode,
            endpoint_url: None,
        }
    }

    pub fn from_environment() -> Result<Self> {
        let config = VoiceConfig::default();
        Self::from_config(&config)
    }
}

#[derive(Debug, Clone)]
pub struct TranscriptionResult {
    pub text: String,
    pub connect_latency: Duration,
    pub stop_to_final: Duration,
    pub audio_bytes: usize,
}

/// Гарантирует инициализацию совместимого Rustls `CryptoProvider` для процесса.
///
/// Безопасная и идемпотентная функция:
/// - Проверяет, установлен ли уже default provider (`CryptoProvider::get_default()`).
/// - Если нет, устанавливает provider `ring::default_provider()`.
/// - Игнорирует ошибку установки, если другой поток параллельно установил provider.
pub fn ensure_crypto_provider() {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
}

/// Проверяет, установлен ли process-level default `CryptoProvider` для Rustls.
pub fn is_crypto_provider_installed() -> bool {
    rustls::crypto::CryptoProvider::get_default().is_some()
}

pub struct GeminiLiveClient {
    config: GeminiLiveConfig,
}

impl GeminiLiveClient {
    pub fn new(config: GeminiLiveConfig) -> Self {
        ensure_crypto_provider();
        Self { config }
    }
    pub async fn transcribe_stream(
        &self,
        mut audio_rx: tokio::sync::mpsc::Receiver<Vec<u8>>,
    ) -> Result<TranscriptionResult> {
        let url = self.config.endpoint_url.clone().unwrap_or_else(|| {
            format!(
                "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent?key={}",
                self.config.api_key
            )
        });
        let connect_started = Instant::now();
        let (mut socket, _) = timeout(self.config.connect_timeout, connect_async(url))
            .await
            .context("Gemini Live connection timed out")??;
        let connect_latency = connect_started.elapsed();
        socket
            .send(Message::Text(
                setup_message(&self.config).to_string().into(),
            ))
            .await
            .context("Gemini Live setup send failed")?;
        wait_for_setup(&mut socket, self.config.connect_timeout).await?;
        socket
            .send(Message::Text(
                json!({ "realtimeInput": { "activityStart": {} } })
                    .to_string()
                    .into(),
            ))
            .await
            .context("Gemini Live activity start failed")?;

        let mut sent = 0;
        while let Some(chunk) = audio_rx.recv().await {
            if chunk.is_empty() {
                continue;
            }
            for bytes in chunk.chunks(AUDIO_CHUNK_BYTES) {
                sent += bytes.len();
                socket
                    .send(Message::Text(audio_message(bytes).to_string().into()))
                    .await
                    .context("Gemini Live audio send failed")?;
            }
        }
        let stop_started = Instant::now();
        socket
            .send(Message::Text(
                json!({ "realtimeInput": { "activityEnd": {} } })
                    .to_string()
                    .into(),
            ))
            .await
            .context("Gemini Live activity end failed")?;

        let mut transcripts = TranscriptAccumulator::default();
        let quiescence_duration = self.config.post_activity_quiescence;
        let receive = async {
            let mut activity_ended = false;
            let sleep = tokio::time::sleep(quiescence_duration);
            tokio::pin!(sleep);

            loop {
                tokio::select! {
                    _ = &mut sleep, if activity_ended => {
                        break;
                    }
                    maybe_message = socket.next() => {
                        let Some(message) = maybe_message else {
                            if !activity_ended {
                                return Err(anyhow!("Gemini Live closed before activity finalized"));
                            }
                            break;
                        };
                        let message = match message {
                            Ok(msg) => msg,
                            Err(e) => {
                                if activity_ended {
                                    break;
                                }
                                return Err(e).context("Gemini Live receive failed");
                            }
                        };
                        if let Message::Close(_) = message {
                            if activity_ended {
                                break;
                            }
                        }
                        let frame = decode_live_frame(message)?;
                        match frame {
                            DecodedFrame::Json(value) => {
                                let mut has_transcript_update = false;
                                if let Some((interim, final_text)) = extract_transcript_fields(&value) {
                                    if let Some(text) = interim {
                                        if !text.trim().is_empty() {
                                            transcripts.push_interim(&text);
                                            has_transcript_update = true;
                                        }
                                    }
                                    if let Some(text) = final_text {
                                        if !text.trim().is_empty() {
                                            transcripts.push_final(&text);
                                            has_transcript_update = true;
                                        }
                                    }
                                }
                                if is_voice_activity_end(&value)? {
                                    activity_ended = true;
                                    sleep.as_mut().reset(tokio::time::Instant::now() + quiescence_duration);
                                } else if activity_ended && has_transcript_update {
                                    sleep.as_mut().reset(tokio::time::Instant::now() + quiescence_duration);
                                }
                                if is_turn_complete(&value) {
                                    break;
                                }
                            }
                            DecodedFrame::Ping(payload) => {
                                let _ = socket.send(Message::Pong(payload)).await;
                            }
                            DecodedFrame::Pong | DecodedFrame::Other => {}
                        }
                    }
                }
            }
            Ok::<(), anyhow::Error>(())
        };
        timeout(self.config.finalization_timeout, receive)
            .await
            .context("Gemini Live finalization timed out")??;
        Ok(TranscriptionResult {
            text: transcripts.finish(),
            connect_latency,
            stop_to_final: stop_started.elapsed(),
            audio_bytes: sent,
        })
    }
    pub async fn transcribe_bytes(&self, audio: Vec<u8>) -> Result<TranscriptionResult> {
        let (sender, receiver) = tokio::sync::mpsc::channel(1);
        sender
            .send(audio)
            .await
            .context("cannot queue in-memory audio")?;
        drop(sender);
        self.transcribe_stream(receiver).await
    }
}

fn setup_message(config: &GeminiLiveConfig) -> Value {
    json!({
        "setup": {
            "model": format!("models/{}", config.model),
            "generationConfig": { "responseModalities": ["TEXT"] },
            "realtimeInputConfig": { "automaticActivityDetection": { "disabled": true } },
            "inputAudioTranscription": {
                "languageCodes": [], "customVocabulary": config.vocabulary, "mode": &config.mode
            }
        }
    })
}

fn audio_message(bytes: &[u8]) -> Value {
    json!({ "realtimeInput": { "audio": {
        "data": base64::engine::general_purpose::STANDARD.encode(bytes),
        "mimeType": "audio/pcm;rate=16000"
    }}})
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodedFrame {
    Json(Value),
    Ping(tokio_tungstenite::tungstenite::Bytes),
    Pong,
    Other,
}

pub fn decode_live_frame(message: Message) -> Result<DecodedFrame> {
    match message {
        Message::Text(text) => {
            let value: Value = serde_json::from_str(&text)
                .map_err(|e| anyhow!("Gemini Live sent invalid JSON: {e}"))?;
            Ok(DecodedFrame::Json(value))
        }
        Message::Binary(bytes) => {
            let text = std::str::from_utf8(&bytes)
                .map_err(|e| anyhow!("Gemini Live sent invalid UTF-8 in binary frame: {e}"))?;
            let value: Value = serde_json::from_str(text)
                .map_err(|e| anyhow!("Gemini Live sent invalid JSON in binary frame: {e}"))?;
            Ok(DecodedFrame::Json(value))
        }
        Message::Close(frame) => match frame {
            Some(close_frame) if !close_frame.reason.is_empty() => Err(anyhow!(
                "Gemini Live connection closed by peer (code={}, reason={})",
                close_frame.code,
                close_frame.reason
            )),
            Some(close_frame) => Err(anyhow!(
                "Gemini Live connection closed by peer (code={})",
                close_frame.code
            )),
            None => Err(anyhow!("Gemini Live connection closed by peer")),
        },
        Message::Ping(payload) => Ok(DecodedFrame::Ping(payload)),
        Message::Pong(_) => Ok(DecodedFrame::Pong),
        Message::Frame(_) => Ok(DecodedFrame::Other),
    }
}

async fn wait_for_setup<S>(socket: &mut S, wait: Duration) -> Result<()>
where
    S: futures_util::Sink<Message>
        + futures_util::Stream<
            Item = std::result::Result<Message, tokio_tungstenite::tungstenite::Error>,
        > + Unpin,
    <S as futures_util::Sink<Message>>::Error: std::fmt::Display,
{
    timeout(wait, async {
        while let Some(message) = socket.next().await {
            let message = message.context("Gemini Live setup receive failed")?;
            let frame = decode_live_frame(message)?;
            match frame {
                DecodedFrame::Json(value) => {
                    let Some(obj) = value.as_object() else {
                        return Err(anyhow!(
                            "Gemini Live setup failed: expected JSON object with setupComplete"
                        ));
                    };
                    if let Some(error) = obj.get("error") {
                        return Err(anyhow!("Gemini Live setup rejected: {error}"));
                    }
                    if obj.contains_key("setupComplete") {
                        return Ok::<(), anyhow::Error>(());
                    }
                    return Err(anyhow!(
                        "Gemini Live setup failed: unexpected message received before setupComplete"
                    ));
                }
                DecodedFrame::Ping(payload) => {
                    let _ = socket.send(Message::Pong(payload)).await;
                }
                DecodedFrame::Pong | DecodedFrame::Other => {}
            }
        }
        Err(anyhow!("Gemini Live closed before setup completed"))
    })
    .await
    .context("Gemini Live setup timed out")??;
    Ok(())
}

pub fn extract_transcript_fields(value: &Value) -> Option<(Option<String>, Option<String>)> {
    let content = value.get("serverContent")?;
    let interim = content
        .get("interimInputTranscription")
        .and_then(|v| v.get("text"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let final_text = content
        .get("inputTranscription")
        .and_then(|v| v.get("text"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    Some((interim, final_text))
}

pub fn is_turn_complete(value: &Value) -> bool {
    let check_content = |content: &Value| {
        content.get("turnComplete").and_then(Value::as_bool) == Some(true)
            || content.get("generationComplete").and_then(Value::as_bool) == Some(true)
    };
    value.get("serverContent").is_some_and(check_content) || check_content(value)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceActivitySignal {
    Start,
    End,
}

pub fn normalize_voice_activity_signal(s: &str) -> Option<VoiceActivitySignal> {
    let trimmed = s.trim();
    let upper = trimmed.to_ascii_uppercase();
    if upper == "ACTIVITY_END" || upper.ends_with("ACTIVITY_END") || upper.ends_with("_END") {
        Some(VoiceActivitySignal::End)
    } else if upper == "ACTIVITY_START"
        || upper.ends_with("ACTIVITY_START")
        || upper.ends_with("_START")
    {
        Some(VoiceActivitySignal::Start)
    } else {
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ResolvedAlias {
    Signal(VoiceActivitySignal),
    Unknown(String),
}

fn parse_va_object(
    obj: &serde_json::Map<String, Value>,
    container_name: &str,
) -> Result<Option<VoiceActivitySignal>> {
    let type_keys = [
        "type",
        "voiceActivityType",
        "voice_activity_type",
        "activityType",
        "activity_type",
    ];
    let mut resolved: Vec<(&str, ResolvedAlias)> = Vec::new();

    for &key in &type_keys {
        if let Some(val) = obj.get(key) {
            if let Some(s) = val.as_str() {
                let s_trim = s.trim();
                if !s_trim.is_empty() {
                    let alias_val = match normalize_voice_activity_signal(s_trim) {
                        Some(sig) => ResolvedAlias::Signal(sig),
                        None => ResolvedAlias::Unknown(s_trim.to_string()),
                    };
                    resolved.push((key, alias_val));
                }
            }
        }
    }

    for key in &["activityEnd", "activity_end"] {
        if let Some(val) = obj.get(*key) {
            let is_active = match val {
                Value::Bool(b) => *b,
                Value::Null => false,
                _ => true,
            };
            if is_active {
                resolved.push((*key, ResolvedAlias::Signal(VoiceActivitySignal::End)));
            }
        }
    }

    for key in &["activityStart", "activity_start"] {
        if let Some(val) = obj.get(*key) {
            let is_active = match val {
                Value::Bool(b) => *b,
                Value::Null => false,
                _ => true,
            };
            if is_active {
                resolved.push((*key, ResolvedAlias::Signal(VoiceActivitySignal::Start)));
            }
        }
    }

    if resolved.is_empty() {
        return Ok(None);
    }

    let first = &resolved[0];
    for other in &resolved[1..] {
        if first.1 != other.1 {
            return Err(anyhow!(
                "conflicting voiceActivity aliases in {container_name}: '{}' and '{}' give conflicting values",
                first.0,
                other.0
            ));
        }
    }

    match &first.1 {
        ResolvedAlias::Signal(sig) => Ok(Some(*sig)),
        ResolvedAlias::Unknown(_) => Ok(None),
    }
}

fn parse_vads_object(
    obj: &serde_json::Map<String, Value>,
    container_name: &str,
) -> Result<Option<VoiceActivitySignal>> {
    let type_keys = [
        "vadSignalType",
        "vad_signal_type",
        "signalType",
        "activityType",
        "type",
    ];
    let mut resolved: Vec<(&str, ResolvedAlias)> = Vec::new();

    for &key in &type_keys {
        if let Some(val) = obj.get(key) {
            if let Some(s) = val.as_str() {
                let s_trim = s.trim();
                if !s_trim.is_empty() {
                    let alias_val = match normalize_voice_activity_signal(s_trim) {
                        Some(sig) => ResolvedAlias::Signal(sig),
                        None => ResolvedAlias::Unknown(s_trim.to_string()),
                    };
                    resolved.push((key, alias_val));
                }
            }
        }
    }

    if resolved.is_empty() {
        return Ok(None);
    }

    let first = &resolved[0];
    for other in &resolved[1..] {
        if first.1 != other.1 {
            return Err(anyhow!(
                "conflicting voiceActivityDetectionSignal aliases in {container_name}: '{}' and '{}' give conflicting values",
                first.0,
                other.0
            ));
        }
    }

    match &first.1 {
        ResolvedAlias::Signal(sig) => Ok(Some(*sig)),
        ResolvedAlias::Unknown(_) => Ok(None),
    }
}

fn parse_va_entry(val: &Value, container_name: &str) -> Result<Option<VoiceActivitySignal>> {
    if let Some(s) = val.as_str() {
        return Ok(normalize_voice_activity_signal(s));
    }
    if let Some(obj) = val.as_object() {
        return parse_va_object(obj, container_name);
    }
    Ok(None)
}

pub fn detect_voice_activity(value: &Value) -> Result<Option<VoiceActivitySignal>> {
    let mut observed_signals: Vec<(&str, VoiceActivitySignal)> = Vec::new();

    if let Some(va) = value.get("voiceActivity") {
        if let Some(sig) = parse_va_entry(va, "voiceActivity")? {
            observed_signals.push(("voiceActivity", sig));
        }
    }
    if let Some(va) = value.get("voice_activity") {
        if let Some(sig) = parse_va_entry(va, "voice_activity")? {
            observed_signals.push(("voice_activity", sig));
        }
    }
    if let Some(sc) = value.get("serverContent").and_then(Value::as_object) {
        if let Some(va) = sc.get("voiceActivity") {
            if let Some(sig) = parse_va_entry(va, "serverContent.voiceActivity")? {
                observed_signals.push(("serverContent.voiceActivity", sig));
            }
        }
        if let Some(va) = sc.get("voice_activity") {
            if let Some(sig) = parse_va_entry(va, "serverContent.voice_activity")? {
                observed_signals.push(("serverContent.voice_activity", sig));
            }
        }
    }
    if let Some(vads) = value.get("voiceActivityDetectionSignal") {
        if let Some(obj) = vads.as_object() {
            if let Some(sig) = parse_vads_object(obj, "voiceActivityDetectionSignal")? {
                observed_signals.push(("voiceActivityDetectionSignal", sig));
            }
        }
    }
    if let Some(vads) = value.get("voice_activity_detection_signal") {
        if let Some(obj) = vads.as_object() {
            if let Some(sig) = parse_vads_object(obj, "voice_activity_detection_signal")? {
                observed_signals.push(("voice_activity_detection_signal", sig));
            }
        }
    }

    if observed_signals.is_empty() {
        return Ok(None);
    }

    let first = &observed_signals[0];
    for other in &observed_signals[1..] {
        if first.1 != other.1 {
            return Err(anyhow!(
                "conflicting voiceActivity signals in frame: '{}' and '{}' give conflicting values",
                first.0,
                other.0
            ));
        }
    }

    Ok(Some(first.1))
}

pub fn is_voice_activity_end(value: &Value) -> Result<bool> {
    detect_voice_activity(value).map(|signal| signal == Some(VoiceActivitySignal::End))
}

pub fn transcript_fields(text: &str) -> Option<(Option<String>, Option<String>)> {
    let value: Value = serde_json::from_str(text).ok()?;
    extract_transcript_fields(&value)
}

pub fn turn_complete(text: &str) -> bool {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return false;
    };
    is_turn_complete(&value)
}

pub fn voice_activity_signal(text: &str) -> Result<Option<VoiceActivitySignal>> {
    let value: Value =
        serde_json::from_str(text).map_err(|e| anyhow!("invalid JSON for voice activity: {e}"))?;
    detect_voice_activity(&value)
}

pub fn voice_activity_end(text: &str) -> bool {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return false;
    };
    is_voice_activity_end(&value).unwrap_or(false)
}

pub fn pcm_byte_rate() -> usize {
    SAMPLE_RATE as usize * CHANNELS as usize * BYTES_PER_SAMPLE
}

#[cfg(test)]
mod tests {
    use super::*;
    use evdev::{EventType, MiscType};
    #[test]
    fn hold_starts_immediately_and_stops_on_release() {
        let start = Instant::now();
        let mut state = HotkeyStateMachine::default();
        assert_eq!(state.key_down(start, false), HotkeyAction::Start);
        assert_eq!(state.key_down(start, true), HotkeyAction::Ignore);
        assert_eq!(state.key_up(start + HOLD_THRESHOLD), HotkeyAction::Stop);
        assert!(!state.is_recording());
    }
    #[test]
    fn short_tap_latches_until_next_press() {
        let start = Instant::now();
        let mut state = HotkeyStateMachine::default();
        assert_eq!(state.key_down(start, false), HotkeyAction::Start);
        assert_eq!(
            state.key_up(start + Duration::from_millis(100)),
            HotkeyAction::Ignore
        );
        assert!(state.is_recording());
        assert_eq!(
            state.key_down(start + Duration::from_secs(1), false),
            HotkeyAction::Stop
        );
        assert!(!state.is_recording());
    }
    #[test]
    fn repeated_key_down_does_not_toggle_latch() {
        let start = Instant::now();
        let mut state = HotkeyStateMachine::default();
        assert_eq!(state.key_down(start, false), HotkeyAction::Start);
        assert_eq!(
            state.key_up(start + Duration::from_millis(100)),
            HotkeyAction::Ignore
        );
        assert_eq!(
            state.key_down(start + Duration::from_millis(200), true),
            HotkeyAction::Ignore
        );
        assert!(state.is_recording());
    }
    #[test]
    fn all_final_segments_are_kept_and_interim_is_fallback() {
        let mut accumulator = TranscriptAccumulator::default();
        accumulator.push_final("Первый сегмент");
        accumulator.push_final("Второй сегмент");
        assert_eq!(accumulator.finish(), "Первый сегмент Второй сегмент");
        let mut fallback = TranscriptAccumulator::default();
        fallback.push_interim("последняя гипотеза");
        assert_eq!(fallback.finish(), "последняя гипотеза");
    }
    #[test]
    fn initial_buffer_is_bounded() {
        let mut buffer = InitialAudioBuffer::new(4);
        buffer.push(&[1, 2, 3]);
        buffer.push(&[4, 5, 6]);
        assert_eq!(buffer.drain(), vec![3, 4, 5, 6]);
    }
    #[test]
    fn pcm_contract_is_explicit() {
        assert_eq!(pcm_byte_rate(), 32_000);
        assert_eq!(AUDIO_CHUNK_BYTES, 3_200);
        assert_eq!(INITIAL_BUFFER_BYTES, 64 * 1024);
        assert_eq!(AUDIO_CHANNEL_CAPACITY, 21);
    }
    #[test]
    fn setup_contract_uses_smart_manual_transcription() {
        let config = GeminiLiveConfig {
            api_key: "test-key".to_owned(),
            model: "gemini-3.5-transcribe-live".to_owned(),
            vocabulary: vec!["Codex".to_owned()],
            connect_timeout: CONNECT_TIMEOUT,
            finalization_timeout: FINALIZATION_TIMEOUT,
            post_activity_quiescence: POST_ACTIVITY_END_QUIESCENCE,
            mode: "SMART".to_owned(),
            endpoint_url: None,
        };
        let setup = setup_message(&config);
        assert_eq!(setup["setup"]["model"], "models/gemini-3.5-transcribe-live");
        assert_eq!(
            setup["setup"]["realtimeInputConfig"]["automaticActivityDetection"]["disabled"],
            true
        );
        assert_eq!(setup["setup"]["inputAudioTranscription"]["mode"], "SMART");
        assert_eq!(
            setup["setup"]["inputAudioTranscription"]["customVocabulary"],
            json!(["Codex"])
        );
    }
    #[test]
    fn voice_config_defaults_and_toml_roundtrip() {
        let config = VoiceConfig::default();
        assert_eq!(config.transcription.mode, "SMART");
        assert_eq!(config.hotkey.hold_threshold_ms, 350);
        assert_eq!(config.hotkey.physical_scan_code, None);
        assert_eq!(config.hotkey.physical_key_code, None);
        assert_eq!(config.hotkey.physical_device_name, None);
        assert_eq!(config.hotkey.physical_device_phys, None);
        assert!(!config.hotkey.is_fallback_enabled());
        assert_eq!(config.hotkey.effective_physical_scan_code(), 0x70046);
        assert_eq!(config.hotkey.effective_physical_key_code(), 99);
        assert_eq!(
            config.target.allowed_executable,
            "/usr/lib/example-desktop/ExampleDesktop"
        );
        assert_eq!(config.target.paste_settle_ms, 200);
        assert_eq!(config.target.fallback_wm_class_instance, None);
        assert_eq!(config.target.fallback_wm_class_class, None);
        assert!(!config.target.is_fallback_enabled());
        assert_eq!(config.target.fallback_wm_class(), None);

        // Verify default semantics: mapping fields are absent when serialized
        let default_toml = toml::to_string(&config).expect("serialize default config");
        assert!(!default_toml.contains("physical_scan_code"));
        assert!(!default_toml.contains("physical_key_code"));
        assert!(!default_toml.contains("physical_device_name"));
        assert!(!default_toml.contains("physical_device_phys"));
        assert!(!default_toml.contains("fallback_wm_class_instance"));
        assert!(!default_toml.contains("fallback_wm_class_class"));

        let roundtrip_default: VoiceConfig =
            toml::from_str(&default_toml).expect("roundtrip default config");
        assert_eq!(roundtrip_default, config);

        let custom_toml = r#"
[transcription]
mode = "VERBATIM"
vocabulary = ["CustomTerm"]

[hotkey]
hold_threshold_ms = 500
physical_scan_code = 0x70046
physical_key_code = 99
physical_device_name = "SIGMACH1P USB Keyboard"
physical_device_phys = "usb-0000:00:1a.0-1.2/input0"

[target]
allowed_executable = "/usr/bin/custom-target"
paste_settle_ms = 150
fallback_wm_class_instance = "chatgpt (/opt/example/.config/Codex)"
fallback_wm_class_class = "Chatgpt"
"#;
        let parsed: VoiceConfig = toml::from_str(custom_toml).unwrap();
        assert_eq!(parsed.transcription.mode, "VERBATIM");
        assert_eq!(parsed.transcription.vocabulary, vec!["CustomTerm"]);
        assert_eq!(parsed.hotkey.hold_threshold_ms, 500);
        assert_eq!(parsed.hotkey.physical_scan_code, Some(0x70046));
        assert_eq!(parsed.hotkey.physical_key_code, Some(99));
        assert_eq!(
            parsed.hotkey.physical_device_name.as_deref(),
            Some("SIGMACH1P USB Keyboard")
        );
        assert_eq!(
            parsed.hotkey.physical_device_phys.as_deref(),
            Some("usb-0000:00:1a.0-1.2/input0")
        );
        assert!(parsed.hotkey.is_fallback_enabled());
        assert_eq!(parsed.target.allowed_executable, "/usr/bin/custom-target");
        assert_eq!(parsed.target.paste_settle_ms, 150);
        assert_eq!(
            parsed.target.fallback_wm_class_instance.as_deref(),
            Some("chatgpt (/opt/example/.config/Codex)")
        );
        assert_eq!(
            parsed.target.fallback_wm_class_class.as_deref(),
            Some("Chatgpt")
        );
        assert!(parsed.target.is_fallback_enabled());
        assert_eq!(
            parsed.target.fallback_wm_class(),
            Some(("chatgpt (/opt/example/.config/Codex)", "Chatgpt"))
        );

        let roundtrip_custom: VoiceConfig =
            toml::from_str(&toml::to_string(&parsed).unwrap()).unwrap();
        assert_eq!(roundtrip_custom, parsed);
    }
    #[test]
    fn test_target_config_fallback_semantics_and_aliases() {
        // Disabled when only instance is provided
        let toml_only_inst = r#"
[target]
fallback_wm_class_instance = "chatgpt (/opt/example/.config/Codex)"
"#;
        let cfg: VoiceConfig = toml::from_str(toml_only_inst).unwrap();
        assert!(!cfg.target.is_fallback_enabled());
        assert_eq!(cfg.target.fallback_wm_class(), None);

        // Disabled when only class is provided
        let toml_only_cls = r#"
[target]
fallback_wm_class_class = "Chatgpt"
"#;
        let cfg: VoiceConfig = toml::from_str(toml_only_cls).unwrap();
        assert!(!cfg.target.is_fallback_enabled());
        assert_eq!(cfg.target.fallback_wm_class(), None);

        // Disabled when strings are empty or whitespace
        let toml_ws = r#"
[target]
fallback_wm_class_instance = "   "
fallback_wm_class_class = "Chatgpt"
"#;
        let cfg: VoiceConfig = toml::from_str(toml_ws).unwrap();
        assert!(!cfg.target.is_fallback_enabled());
        assert_eq!(cfg.target.fallback_wm_class(), None);

        // Aliases support
        let toml_aliases = r#"
[target]
fallback_wm_instance = "chatgpt (/opt/example/.config/Codex)"
fallback_wm_class = "Chatgpt"
"#;
        let cfg: VoiceConfig = toml::from_str(toml_aliases).unwrap();
        assert!(cfg.target.is_fallback_enabled());
        assert_eq!(
            cfg.target.fallback_wm_class(),
            Some(("chatgpt (/opt/example/.config/Codex)", "Chatgpt"))
        );
    }
    #[test]
    fn test_event_norm_1_standard_scrolllock_down_up_logical_path() {
        let mut norm = DeviceEventNormalizer::standard();
        let ev_down = InputEvent::new(EventType::KEY, KEY_SCROLLLOCK, 1);
        let ev_up = InputEvent::new(EventType::KEY, KEY_SCROLLLOCK, 0);

        assert_eq!(norm.process_event(&ev_down), Some(1));
        assert_eq!(norm.process_event(&ev_up), Some(0));

        let mut sm = HotkeyStateMachine::default();
        let t0 = Instant::now();
        assert_eq!(sm.key_down(t0, false), HotkeyAction::Start);
        assert_eq!(sm.key_up(t0 + HOLD_THRESHOLD), HotkeyAction::Stop);
    }
    #[test]
    fn test_event_norm_2_configured_sigmach1p_scan_and_sysrq_down_up() {
        let rule = PhysicalFallbackRule {
            device_name: "SIGMACH1P USB Keyboard".to_string(),
            device_phys: Some("usb-0000:00:1a.0-1.2/input0".to_string()),
            scan_code: 0x70046,
            key_code: 99,
        };
        let mut norm = DeviceEventNormalizer::new(
            Some("SIGMACH1P USB Keyboard"),
            Some("usb-0000:00:1a.0-1.2/input0"),
            Some(&rule),
        );
        assert!(norm.is_fallback_device());

        let msc = InputEvent::new(EventType::MISC, MiscType::MSC_SCAN.0, 0x70046);
        let sysrq_down = InputEvent::new(EventType::KEY, 99, 1);
        assert_eq!(norm.process_event(&msc), None);
        assert!(norm.pending_scan());
        assert_eq!(norm.process_event(&sysrq_down), Some(1));
        assert!(!norm.pending_scan());

        let sysrq_up = InputEvent::new(EventType::KEY, 99, 0);
        assert_eq!(norm.process_event(&msc), None);
        assert_eq!(norm.process_event(&sysrq_up), Some(0));

        // Also test release when release does not repeat MSC_SCAN
        assert_eq!(norm.process_event(&msc), None);
        assert_eq!(norm.process_event(&sysrq_down), Some(1));
        assert_eq!(norm.process_event(&sysrq_up), Some(0));
    }
    #[test]
    fn test_event_norm_3_plain_sysrq_without_pending_scan_ignored() {
        let rule = PhysicalFallbackRule {
            device_name: "SIGMACH1P USB Keyboard".to_string(),
            device_phys: Some("usb-0000:00:1a.0-1.2/input0".to_string()),
            scan_code: 0x70046,
            key_code: 99,
        };
        let mut norm = DeviceEventNormalizer::new(
            Some("SIGMACH1P USB Keyboard"),
            Some("usb-0000:00:1a.0-1.2/input0"),
            Some(&rule),
        );
        let sysrq_down = InputEvent::new(EventType::KEY, 99, 1);
        let sysrq_up = InputEvent::new(EventType::KEY, 99, 0);

        assert_eq!(norm.process_event(&sysrq_down), None);
        assert_eq!(norm.process_event(&sysrq_up), None);
    }
    #[test]
    fn test_event_norm_4_matching_scan_sysrq_on_ydotoold_ignored() {
        let rule = PhysicalFallbackRule {
            device_name: "SIGMACH1P USB Keyboard".to_string(),
            device_phys: Some("usb-0000:00:1a.0-1.2/input0".to_string()),
            scan_code: 0x70046,
            key_code: 99,
        };
        let mut norm =
            DeviceEventNormalizer::new(Some("ydotoold virtual device"), None, Some(&rule));
        assert!(!norm.is_fallback_device());

        let msc = InputEvent::new(EventType::MISC, MiscType::MSC_SCAN.0, 0x70046);
        let sysrq_down = InputEvent::new(EventType::KEY, 99, 1);
        assert_eq!(norm.process_event(&msc), None);
        assert!(!norm.pending_scan());
        assert_eq!(norm.process_event(&sysrq_down), None);
    }
    #[test]
    fn test_event_norm_5_matching_scan_sysrq_on_other_name_or_phys_ignored() {
        let rule = PhysicalFallbackRule {
            device_name: "SIGMACH1P USB Keyboard".to_string(),
            device_phys: Some("usb-0000:00:1a.0-1.2/input0".to_string()),
            scan_code: 0x70046,
            key_code: 99,
        };
        let mut norm_wrong_name = DeviceEventNormalizer::new(
            Some("Other Keyboard"),
            Some("usb-0000:00:1a.0-1.2/input0"),
            Some(&rule),
        );
        assert!(!norm_wrong_name.is_fallback_device());
        let msc = InputEvent::new(EventType::MISC, MiscType::MSC_SCAN.0, 0x70046);
        let sysrq_down = InputEvent::new(EventType::KEY, 99, 1);
        assert_eq!(norm_wrong_name.process_event(&msc), None);
        assert_eq!(norm_wrong_name.process_event(&sysrq_down), None);

        let mut norm_wrong_phys = DeviceEventNormalizer::new(
            Some("SIGMACH1P USB Keyboard"),
            Some("usb-0000:00:1a.0-9.9/input0"),
            Some(&rule),
        );
        assert!(!norm_wrong_phys.is_fallback_device());
        assert_eq!(norm_wrong_phys.process_event(&msc), None);
        assert_eq!(norm_wrong_phys.process_event(&sysrq_down), None);
    }
    #[test]
    fn test_event_norm_6_scan_on_one_device_and_key_on_another_ignored() {
        let rule = PhysicalFallbackRule {
            device_name: "SIGMACH1P USB Keyboard".to_string(),
            device_phys: Some("usb-0000:00:1a.0-1.2/input0".to_string()),
            scan_code: 0x70046,
            key_code: 99,
        };
        let mut dev1 = DeviceEventNormalizer::new(
            Some("SIGMACH1P USB Keyboard"),
            Some("usb-0000:00:1a.0-1.2/input0"),
            Some(&rule),
        );
        let mut dev2 = DeviceEventNormalizer::new(Some("Other Keyboard"), None, Some(&rule));

        let msc = InputEvent::new(EventType::MISC, MiscType::MSC_SCAN.0, 0x70046);
        let sysrq_down = InputEvent::new(EventType::KEY, 99, 1);

        assert_eq!(dev1.process_event(&msc), None);
        assert!(dev1.pending_scan());
        assert!(!dev2.pending_scan());

        assert_eq!(dev2.process_event(&sysrq_down), None);
        assert!(dev1.pending_scan());
    }
    #[test]
    fn test_event_norm_7_scan_without_next_key_ignored() {
        let rule = PhysicalFallbackRule {
            device_name: "SIGMACH1P USB Keyboard".to_string(),
            device_phys: None,
            scan_code: 0x70046,
            key_code: 99,
        };
        let mut norm =
            DeviceEventNormalizer::new(Some("SIGMACH1P USB Keyboard"), None, Some(&rule));
        let msc = InputEvent::new(EventType::MISC, MiscType::MSC_SCAN.0, 0x70046);
        let syn = InputEvent::new(EventType::SYNCHRONIZATION, 0, 0);

        assert_eq!(norm.process_event(&msc), None);
        assert_eq!(norm.process_event(&syn), None);
        assert!(norm.pending_scan());
    }
    #[test]
    fn test_event_norm_8_scan_followed_by_unrelated_key_pending_reset() {
        let rule = PhysicalFallbackRule {
            device_name: "SIGMACH1P USB Keyboard".to_string(),
            device_phys: None,
            scan_code: 0x70046,
            key_code: 99,
        };
        let mut norm =
            DeviceEventNormalizer::new(Some("SIGMACH1P USB Keyboard"), None, Some(&rule));
        let msc = InputEvent::new(EventType::MISC, MiscType::MSC_SCAN.0, 0x70046);
        let key_a = InputEvent::new(EventType::KEY, 30, 1); // KEY_A
        let sysrq_down = InputEvent::new(EventType::KEY, 99, 1);

        assert_eq!(norm.process_event(&msc), None);
        assert!(norm.pending_scan());

        assert_eq!(norm.process_event(&key_a), None);
        assert!(!norm.pending_scan());

        assert_eq!(norm.process_event(&sysrq_down), None);
    }
    #[test]
    fn test_event_norm_9_repeat_value_2_no_extra_action() {
        let rule = PhysicalFallbackRule {
            device_name: "SIGMACH1P USB Keyboard".to_string(),
            device_phys: None,
            scan_code: 0x70046,
            key_code: 99,
        };
        let mut norm =
            DeviceEventNormalizer::new(Some("SIGMACH1P USB Keyboard"), None, Some(&rule));
        let mut sm = HotkeyStateMachine::default();
        let t0 = Instant::now();

        let msc = InputEvent::new(EventType::MISC, MiscType::MSC_SCAN.0, 0x70046);
        let sysrq_down = InputEvent::new(EventType::KEY, 99, 1);
        assert_eq!(norm.process_event(&msc), None);
        let val_down = norm.process_event(&sysrq_down).expect("must produce down");
        assert_eq!(val_down, 1);
        assert_eq!(sm.key_down(t0, false), HotkeyAction::Start);

        let sysrq_repeat = InputEvent::new(EventType::KEY, 99, 2);
        let val_repeat = norm.process_event(&sysrq_repeat);
        if let Some(val) = val_repeat {
            assert_eq!(val, 2);
            assert_eq!(
                sm.key_down(t0 + Duration::from_millis(50), true),
                HotkeyAction::Ignore
            );
        }
        assert!(sm.is_recording());
    }
    #[test]
    fn test_event_norm_10_ordinary_printscreen_sysrq_not_captured() {
        let rule = PhysicalFallbackRule {
            device_name: "SIGMACH1P USB Keyboard".to_string(),
            device_phys: Some("usb-0000:00:1a.0-1.2/input0".to_string()),
            scan_code: 0x70046,
            key_code: 99,
        };
        let mut norm = DeviceEventNormalizer::new(
            Some("SIGMACH1P USB Keyboard"),
            Some("usb-0000:00:1a.0-1.2/input0"),
            Some(&rule),
        );

        let msc_printscreen = InputEvent::new(EventType::MISC, MiscType::MSC_SCAN.0, 0x70049);
        let sysrq = InputEvent::new(EventType::KEY, 99, 1);

        assert_eq!(norm.process_event(&msc_printscreen), None);
        assert!(!norm.pending_scan());
        assert_eq!(norm.process_event(&sysrq), None);
    }
    #[test]
    fn setup_message_respects_verbatim_mode() {
        let config = GeminiLiveConfig {
            api_key: "test-key".to_owned(),
            model: "gemini-3.5-transcribe-live".to_owned(),
            vocabulary: vec!["Term".to_owned()],
            connect_timeout: CONNECT_TIMEOUT,
            finalization_timeout: FINALIZATION_TIMEOUT,
            post_activity_quiescence: POST_ACTIVITY_END_QUIESCENCE,
            mode: "VERBATIM".to_owned(),
            endpoint_url: None,
        };
        let setup = setup_message(&config);
        assert_eq!(
            setup["setup"]["inputAudioTranscription"]["mode"],
            "VERBATIM"
        );
    }
    #[test]
    fn resolve_gemini_api_key_from_env_file() {
        let temp_dir = std::env::temp_dir().join(format!("rusty_test_env_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&temp_dir);
        let env_file = temp_dir.join("test.env");

        // Missing file
        assert_eq!(resolve_gemini_api_key_from(Some(&env_file)), None);

        // Empty file
        std::fs::write(&env_file, "").unwrap();
        assert_eq!(resolve_gemini_api_key_from(Some(&env_file)), None);

        // Comments and empty lines
        std::fs::write(&env_file, "# Comment line\n\n   # Indented comment\n").unwrap();
        assert_eq!(resolve_gemini_api_key_from(Some(&env_file)), None);

        // GEMINI_API_KEY
        std::fs::write(&env_file, "# Env file\nGEMINI_API_KEY=test-api-key\n").unwrap();
        assert_eq!(
            resolve_gemini_api_key_from(Some(&env_file)),
            Some("test-api-key".to_string())
        );

        // GOOGLE_API_KEY with quotes and spaces
        std::fs::write(
            &env_file,
            "# Env file\n  GOOGLE_API_KEY = \"test-google-secret-456\"  \n",
        )
        .unwrap();
        assert_eq!(
            resolve_gemini_api_key_from(Some(&env_file)),
            Some("test-google-secret-456".to_string())
        );

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
    #[test]
    fn voice_config_load_explicit_missing_fails() {
        let missing_path = PathBuf::from("/non/existent/path/for/rusty/voice/config.toml");
        assert!(VoiceConfig::load_from_file_or_default(Some(&missing_path)).is_err());
    }
    #[test]
    fn voice_config_load_none_uses_default() {
        let config = VoiceConfig::load_from_file_or_default::<PathBuf>(None).unwrap();
        assert_eq!(config.transcription.mode, "SMART");
    }
    #[test]
    fn transcript_protocol_accepts_final_and_completion() {
        let message = json!({ "serverContent": { "inputTranscription": { "text": "готово" }, "turnComplete": true } }).to_string();
        assert_eq!(
            transcript_fields(&message),
            Some((None, Some("готово".to_owned())))
        );
        assert!(turn_complete(&message));
        assert_eq!(transcript_fields("not-json"), None);
    }

    #[test]
    fn rapid_double_tap_cycle() {
        let mut state = HotkeyStateMachine::default();
        let t0 = Instant::now();

        // 1. First short tap: down and up within 50ms -> latched
        assert_eq!(state.key_down(t0, false), HotkeyAction::Start);
        assert_eq!(
            state.key_up(t0 + Duration::from_millis(50)),
            HotkeyAction::Ignore
        );
        assert!(state.is_recording());

        // 2. Second tap: down -> stops latch immediately
        assert_eq!(
            state.key_down(t0 + Duration::from_millis(200), false),
            HotkeyAction::Stop
        );
        assert!(!state.is_recording());
        assert_eq!(
            state.key_up(t0 + Duration::from_millis(250)),
            HotkeyAction::Ignore
        );
        assert!(!state.is_recording());

        // 3. Third short tap: down and up within 50ms -> latched again
        assert_eq!(
            state.key_down(t0 + Duration::from_millis(500), false),
            HotkeyAction::Start
        );
        assert_eq!(
            state.key_up(t0 + Duration::from_millis(550)),
            HotkeyAction::Ignore
        );
        assert!(state.is_recording());

        // 4. Fourth tap: down -> stops latch
        assert_eq!(
            state.key_down(t0 + Duration::from_millis(800), false),
            HotkeyAction::Stop
        );
        assert!(!state.is_recording());
        assert_eq!(
            state.key_up(t0 + Duration::from_millis(850)),
            HotkeyAction::Ignore
        );
        assert!(!state.is_recording());
    }

    #[test]
    fn repeat_when_idle_and_holding_and_latched() {
        let mut state = HotkeyStateMachine::default();
        let t0 = Instant::now();

        // Repeats while Idle are strictly ignored
        assert_eq!(state.key_down(t0, true), HotkeyAction::Ignore);
        assert!(!state.is_recording());

        // Press down
        assert_eq!(
            state.key_down(t0 + Duration::from_millis(10), false),
            HotkeyAction::Start
        );
        assert!(state.is_recording());

        // Repeats while Holding are ignored
        assert_eq!(
            state.key_down(t0 + Duration::from_millis(50), true),
            HotkeyAction::Ignore
        );
        assert_eq!(
            state.key_down(t0 + Duration::from_millis(100), true),
            HotkeyAction::Ignore
        );
        assert!(state.is_recording());

        // Release within threshold -> Latched
        assert_eq!(
            state.key_up(t0 + Duration::from_millis(150)),
            HotkeyAction::Ignore
        );
        assert!(state.is_recording());

        // Repeats while Latched are ignored
        assert_eq!(
            state.key_down(t0 + Duration::from_millis(200), true),
            HotkeyAction::Ignore
        );
        assert!(state.is_recording());

        // Clean tap to stop
        assert_eq!(
            state.key_down(t0 + Duration::from_millis(300), false),
            HotkeyAction::Stop
        );
        assert!(!state.is_recording());
    }

    #[test]
    fn forced_stop_recovers_holding_after_lost_key_up() {
        let started = Instant::now();
        let mut state = HotkeyStateMachine::default();
        assert_eq!(state.key_down(started, false), HotkeyAction::Start);
        assert_eq!(state.force_stop(), HotkeyAction::Stop);
        assert!(!state.is_recording());
        assert_eq!(state.force_stop(), HotkeyAction::Ignore);
    }

    #[test]
    fn forced_stop_recovers_latched_attempt() {
        let started = Instant::now();
        let mut state = HotkeyStateMachine::default();
        assert_eq!(state.key_down(started, false), HotkeyAction::Start);
        assert_eq!(
            state.key_up(started + Duration::from_millis(50)),
            HotkeyAction::Ignore
        );
        assert_eq!(state.force_stop(), HotkeyAction::Stop);
        assert!(!state.is_recording());
    }

    #[test]
    fn key_reconciliation_only_recovers_observed_release_or_final_timeout() {
        assert!(should_recover_after_key_reconciliation(Some(false), false));
        assert!(!should_recover_after_key_reconciliation(Some(true), false));
        assert!(!should_recover_after_key_reconciliation(None, false));
        assert!(should_recover_after_key_reconciliation(Some(true), true));
        assert!(should_recover_after_key_reconciliation(None, true));
    }

    #[test]
    fn gemini_config_debug_redacts_api_key() {
        let secret = "test-api-key";
        let config = GeminiLiveConfig {
            api_key: secret.to_string(),
            model: "gemini-3.5-transcribe-live".to_string(),
            vocabulary: vec!["Prompt Desk".to_string()],
            connect_timeout: Duration::from_secs(5),
            finalization_timeout: Duration::from_millis(2500),
            post_activity_quiescence: Duration::from_millis(1000),
            mode: "SMART".to_string(),
            endpoint_url: None,
        };
        let debug_str = format!("{:?}", config);
        assert!(
            !debug_str.contains(secret),
            "Secret API key must not leak in Debug formatting"
        );
        assert!(debug_str.contains("<REDACTED>"));
    }

    #[tokio::test]
    async fn gemini_session_mock_protocol() {
        use tokio::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let local_addr = listener.local_addr().unwrap();

        let server_task = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();

            // 1. Expect setup message
            let msg = ws.next().await.unwrap().unwrap();
            let text = msg.to_text().unwrap();
            let val: Value = serde_json::from_str(text).unwrap();
            assert_eq!(val["setup"]["model"], "models/gemini-3.5-transcribe-live");
            assert_eq!(
                val["setup"]["realtimeInputConfig"]["automaticActivityDetection"]["disabled"],
                true
            );

            // Transport ping/pong around setup
            ws.send(Message::Ping(vec![1, 2, 3].into())).await.unwrap();
            let pong_reply = ws.next().await.unwrap().unwrap();
            assert!(matches!(pong_reply, Message::Pong(p) if p == vec![1, 2, 3]));

            ws.send(Message::Pong(vec![4, 5, 6].into())).await.unwrap();

            // Respond setupComplete via Binary frame
            let setup_bytes = json!({ "setupComplete": {} }).to_string().into_bytes();
            ws.send(Message::Binary(setup_bytes.into())).await.unwrap();

            // 2. Expect activityStart
            let msg = ws.next().await.unwrap().unwrap();
            let text = msg.to_text().unwrap();
            let val: Value = serde_json::from_str(text).unwrap();
            assert!(val["realtimeInput"]["activityStart"].is_object());

            // 3. Expect audio chunk
            let msg = ws.next().await.unwrap().unwrap();
            let text = msg.to_text().unwrap();
            let val: Value = serde_json::from_str(text).unwrap();
            assert_eq!(
                val["realtimeInput"]["audio"]["mimeType"],
                "audio/pcm;rate=16000"
            );

            // 4. Expect activityEnd
            let msg = ws.next().await.unwrap().unwrap();
            let text = msg.to_text().unwrap();
            let val: Value = serde_json::from_str(text).unwrap();
            assert!(val["realtimeInput"]["activityEnd"].is_object());

            // 5. Send interim transcription via Binary frame
            let interim_bytes = json!({
                "serverContent": {
                    "interimInputTranscription": { "text": "Транскрипция" }
                }
            })
            .to_string()
            .into_bytes();
            ws.send(Message::Binary(interim_bytes.into()))
                .await
                .unwrap();

            // 6. Send final transcription and turn complete via Binary frame
            let final_bytes = json!({
                "serverContent": {
                    "inputTranscription": { "text": "Транскрипция синтетического аудио" },
                    "turnComplete": true
                }
            })
            .to_string()
            .into_bytes();
            ws.send(Message::Binary(final_bytes.into())).await.unwrap();
        });

        let config = GeminiLiveConfig {
            api_key: "mock-test-key".to_string(),
            model: "gemini-3.5-transcribe-live".to_string(),
            vocabulary: vec!["Prompt Desk".to_string()],
            connect_timeout: Duration::from_secs(2),
            finalization_timeout: Duration::from_secs(2),
            post_activity_quiescence: Duration::from_millis(100),
            mode: "SMART".to_string(),
            endpoint_url: Some(format!("ws://{}", local_addr)),
        };

        let client = GeminiLiveClient::new(config);
        let sample_audio = vec![0_u8; 3200];
        let result = client
            .transcribe_bytes(sample_audio)
            .await
            .expect("transcribe should succeed");

        assert_eq!(result.text, "Транскрипция синтетического аудио");
        assert_eq!(result.audio_bytes, 3200);

        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn gemini_session_mock_protocol_text_frames() {
        use tokio::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let local_addr = listener.local_addr().unwrap();

        let server_task = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();

            // 1. Expect setup message
            let msg = ws.next().await.unwrap().unwrap();
            let text = msg.to_text().unwrap();
            let val: Value = serde_json::from_str(text).unwrap();
            assert_eq!(val["setup"]["model"], "models/gemini-3.5-transcribe-live");

            // Respond setupComplete via Text frame
            ws.send(Message::Text(
                json!({ "setupComplete": {} }).to_string().into(),
            ))
            .await
            .unwrap();

            // 2. Expect activityStart
            let _ = ws.next().await.unwrap().unwrap();

            // 3. Expect audio chunk
            let _ = ws.next().await.unwrap().unwrap();

            // 4. Expect activityEnd
            let _ = ws.next().await.unwrap().unwrap();

            // 5. Send transcription and turn complete via Text frame
            ws.send(Message::Text(
                json!({
                    "serverContent": {
                        "inputTranscription": { "text": "Текст в текстовом фрейме" },
                        "turnComplete": true
                    }
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();
        });

        let config = GeminiLiveConfig {
            api_key: "mock-test-key".to_string(),
            model: "gemini-3.5-transcribe-live".to_string(),
            vocabulary: vec!["Prompt Desk".to_string()],
            connect_timeout: Duration::from_secs(2),
            finalization_timeout: Duration::from_secs(2),
            post_activity_quiescence: Duration::from_millis(100),
            mode: "SMART".to_string(),
            endpoint_url: Some(format!("ws://{}", local_addr)),
        };

        let client = GeminiLiveClient::new(config);
        let sample_audio = vec![0_u8; 3200];
        let result = client
            .transcribe_bytes(sample_audio)
            .await
            .expect("transcribe should succeed");

        assert_eq!(result.text, "Текст в текстовом фрейме");
        assert_eq!(result.audio_bytes, 3200);

        server_task.await.unwrap();
    }

    // --- safety_contract Automated Coverage Suite ---

    #[test]
    fn safe_inserter_multi_mime_html_and_plain_restore() {
        let original =
            clipboard_fixtures::html_with_plain_fallback("<b>Привет</b> мир!", "Привет мир!");
        let clip_mock = MockClipboardBackend::new(original.clone());
        let focus_mock = MockFocusProvider::single("wm_class=editor pid=100 id=1");
        let inject_mock = MockPasteInjector::default();

        let inserter = SafeInserter::with_settle(
            focus_mock,
            inject_mock.clone(),
            clip_mock.clone(),
            Duration::ZERO,
        );

        let outcome = inserter
            .insert(
                "wm_class=editor pid=100 id=1",
                "Распознанный текст",
                "action-test-1",
            )
            .expect("вставка должна завершиться успешно");

        assert_eq!(
            outcome,
            InsertionOutcome::Success {
                action_id: "action-test-1".into(),
                restored_mimes: 2,
            }
        );

        assert_eq!(inject_mock.calls(), vec!["action-test-1"]);
        assert_eq!(clip_mock.snapshot_calls(), 1);
        assert_eq!(clip_mock.offer_calls(), 1);
        assert_eq!(clip_mock.restore_calls(), 1);
        assert_eq!(clip_mock.current_snapshot(), original);
    }

    #[test]
    fn safe_inserter_preserves_exact_png_bytes_and_uri_list() {
        let png_bytes = clipboard_fixtures::sample_png_bytes();
        let uris = ["file:///home/user/doc.txt", "file:///home/user/img.png"];
        let original = ClipboardSnapshot::Offers(vec![
            MimeEntry {
                mime_type: "image/png".into(),
                bytes: png_bytes.to_vec(),
            },
            MimeEntry {
                mime_type: "text/uri-list".into(),
                bytes: uris
                    .iter()
                    .map(|u| format!("{u}\r\n"))
                    .collect::<String>()
                    .into_bytes(),
            },
        ]);

        let clip_mock = MockClipboardBackend::new(original.clone());
        let focus_mock = MockFocusProvider::single("wm_class=gimp pid=200 id=2");
        let inject_mock = MockPasteInjector::default();

        let inserter =
            SafeInserter::with_settle(focus_mock, inject_mock, clip_mock.clone(), Duration::ZERO);

        let outcome = inserter
            .insert(
                "wm_class=gimp pid=200 id=2",
                "Текст для вставки",
                "act-png-1",
            )
            .expect("успех вставки");

        assert!(matches!(outcome, InsertionOutcome::Success { .. }));
        let restored = clip_mock.current_snapshot();
        assert_eq!(restored.get_bytes("image/png"), Some(png_bytes));
        let restored_uris =
            String::from_utf8(restored.get_bytes("text/uri-list").unwrap().to_vec()).unwrap();
        assert!(restored_uris.contains("file:///home/user/doc.txt"));
        assert!(restored_uris.contains("file:///home/user/img.png"));
    }

    #[test]
    fn safe_inserter_handles_empty_clipboard() {
        let clip_mock = MockClipboardBackend::new(ClipboardSnapshot::Empty);
        let focus_mock = MockFocusProvider::single("wm_class=terminal pid=300 id=3");
        let inject_mock = MockPasteInjector::default();

        let inserter = SafeInserter::with_settle(
            focus_mock,
            inject_mock.clone(),
            clip_mock.clone(),
            Duration::ZERO,
        );

        let outcome = inserter
            .insert(
                "wm_class=terminal pid=300 id=3",
                "Команда в терминал",
                "act-empty-1",
            )
            .expect("успех");

        assert_eq!(
            outcome,
            InsertionOutcome::Success {
                action_id: "act-empty-1".into(),
                restored_mimes: 0,
            }
        );
        assert_eq!(clip_mock.current_snapshot(), ClipboardSnapshot::Empty);
        assert_eq!(inject_mock.calls(), vec!["act-empty-1"]);
    }

    #[test]
    fn safe_inserter_skips_empty_and_whitespace_transcript() {
        let original = clipboard_fixtures::plain_text_snapshot("не трогать");
        let clip_mock = MockClipboardBackend::new(original.clone());
        let focus_mock = MockFocusProvider::single("wm_class=editor pid=1 id=1");
        let inject_mock = MockPasteInjector::default();

        let inserter = SafeInserter::with_settle(
            focus_mock,
            inject_mock.clone(),
            clip_mock.clone(),
            Duration::ZERO,
        );

        let outcome1 = inserter
            .insert("wm_class=editor pid=1 id=1", "", "act-empty")
            .expect("успех");
        assert_eq!(outcome1, InsertionOutcome::SkippedEmptyTranscript);

        let outcome2 = inserter
            .insert("wm_class=editor pid=1 id=1", "   \t\n  ", "act-ws")
            .expect("успех");
        assert_eq!(outcome2, InsertionOutcome::SkippedEmptyTranscript);

        // Инвариант: ни один вызов к clipboard или injector не должен быть сделан!
        assert_eq!(clip_mock.snapshot_calls(), 0);
        assert_eq!(clip_mock.offer_calls(), 0);
        assert_eq!(clip_mock.restore_calls(), 0);
        assert_eq!(inject_mock.calls().len(), 0);
        assert_eq!(clip_mock.current_snapshot(), original);
    }

    #[test]
    fn safe_inserter_focus_mismatch_prevents_all_mutations() {
        let original = clipboard_fixtures::plain_text_snapshot("драгоценный буфер");
        let clip_mock = MockClipboardBackend::new(original.clone());
        // Первоначальный фокус - terminal, а при повторном запросе - browser (пользователь переключился)
        let focus_mock = MockFocusProvider::single("wm_class=firefox pid=999 id=99");
        let inject_mock = MockPasteInjector::default();

        let inserter = SafeInserter::with_settle(
            focus_mock,
            inject_mock.clone(),
            clip_mock.clone(),
            Duration::ZERO,
        );

        let outcome = inserter
            .insert(
                "wm_class=alacritty pid=111 id=11",
                "Секретный диктуемый текст",
                "act-mismatch",
            )
            .expect("завершено штатно без паники");

        assert_eq!(
            outcome,
            InsertionOutcome::FocusMismatch {
                expected: "wm_class=alacritty pid=111 id=11".into(),
                actual: "wm_class=firefox pid=999 id=99".into(),
            }
        );

        // Инвариант: mismatch означает no paste и no clipboard mutation
        assert_eq!(clip_mock.snapshot_calls(), 0);
        assert_eq!(clip_mock.offer_calls(), 0);
        assert_eq!(clip_mock.restore_calls(), 0);
        assert_eq!(inject_mock.calls().len(), 0);
        assert_eq!(clip_mock.current_snapshot(), original);
    }

    #[test]
    fn safe_inserter_inject_paste_failure_restores_clipboard() {
        let original = clipboard_fixtures::html_with_plain_fallback("<b>важно</b>", "важно");
        let clip_mock = MockClipboardBackend::new(original.clone());
        let focus_mock = MockFocusProvider::single("wm_class=calc pid=1 id=1");
        let inject_mock =
            MockPasteInjector::new(MockInjectorBehavior::Failure("uinput device error".into()));

        let inserter =
            SafeInserter::with_settle(focus_mock, inject_mock, clip_mock.clone(), Duration::ZERO);

        let err = inserter
            .insert("wm_class=calc pid=1 id=1", "текст", "act-fail")
            .unwrap_err();

        match err {
            InsertionError::InjectionFailed {
                error,
                restoration_error,
            } => {
                assert_eq!(error, InjectionError::Failed("uinput device error".into()));
                assert!(restoration_error.is_none());
            }
            other => panic!("неожиданная ошибка: {other:?}"),
        }

        // Инвариант: при любой ошибке после snapshot исходный clipboard должен быть восстановлен!
        assert_eq!(clip_mock.restore_calls(), 1);
        assert_eq!(clip_mock.current_snapshot(), original);
    }

    #[test]
    fn safe_inserter_inject_paste_timeout_restores_clipboard() {
        let original = clipboard_fixtures::plain_text_snapshot("текст до таймаута");
        let clip_mock = MockClipboardBackend::new(original.clone());
        let focus_mock = MockFocusProvider::single("wm_class=app pid=2 id=2");
        let inject_mock = MockPasteInjector::new(MockInjectorBehavior::Timeout);

        let inserter =
            SafeInserter::with_settle(focus_mock, inject_mock, clip_mock.clone(), Duration::ZERO);

        let err = inserter
            .insert("wm_class=app pid=2 id=2", "текст", "act-timeout")
            .unwrap_err();

        assert!(matches!(
            err,
            InsertionError::InjectionFailed {
                error: InjectionError::Timeout(_),
                restoration_error: None,
            }
        ));

        assert_eq!(clip_mock.restore_calls(), 1);
        assert_eq!(clip_mock.current_snapshot(), original);
    }

    #[test]
    fn safe_inserter_inject_paste_unavailable_restores_clipboard() {
        let original = clipboard_fixtures::plain_text_snapshot("до сервера");
        let clip_mock = MockClipboardBackend::new(original.clone());
        let focus_mock = MockFocusProvider::single("wm_class=app pid=3 id=3");
        let inject_mock = MockPasteInjector::new(MockInjectorBehavior::Unavailable);

        let inserter =
            SafeInserter::with_settle(focus_mock, inject_mock, clip_mock.clone(), Duration::ZERO);

        let err = inserter
            .insert("wm_class=app pid=3 id=3", "текст", "act-unavail")
            .unwrap_err();

        assert!(matches!(
            err,
            InsertionError::InjectionFailed {
                error: InjectionError::Unavailable(_),
                restoration_error: None,
            }
        ));

        assert_eq!(clip_mock.restore_calls(), 1);
        assert_eq!(clip_mock.current_snapshot(), original);
    }

    #[test]
    fn safe_inserter_snapshot_fail_closed_prevents_offer_and_paste() {
        let original = clipboard_fixtures::html_with_plain_fallback("<b>a</b>", "a");
        let clip_mock = MockClipboardBackend::new(original.clone());
        clip_mock.set_fail_mime_read("text/html");
        let focus_mock = MockFocusProvider::single("wm_class=app pid=4 id=4");
        let inject_mock = MockPasteInjector::default();

        let inserter = SafeInserter::with_settle(
            focus_mock,
            inject_mock.clone(),
            clip_mock.clone(),
            Duration::ZERO,
        );

        let err = inserter
            .insert("wm_class=app pid=4 id=4", "текст", "act-fail-snap")
            .unwrap_err();

        assert!(matches!(err, InsertionError::SnapshotFailed(_)));
        assert_eq!(clip_mock.offer_calls(), 0);
        assert_eq!(inject_mock.calls().len(), 0);
        assert_eq!(clip_mock.current_snapshot(), original);
    }

    #[test]
    fn safe_inserter_classifies_restoration_error() {
        let original = clipboard_fixtures::plain_text_snapshot("текст");
        let clip_mock = MockClipboardBackend::new(original);
        clip_mock.set_fail_restore(true);
        let focus_mock = MockFocusProvider::single("wm_class=app pid=5 id=5");
        let inject_mock = MockPasteInjector::default();

        let inserter =
            SafeInserter::with_settle(focus_mock, inject_mock, clip_mock, Duration::ZERO);

        let err = inserter
            .insert("wm_class=app pid=5 id=5", "текст", "act-fail-res")
            .unwrap_err();

        assert!(matches!(err, InsertionError::RestorationFailed(_)));
    }

    #[test]
    fn privacy_contract_transcript_and_clipboard_payloads_never_in_logs() {
        let secret_transcript = "test-transcript";
        let secret_clipboard = "test-clipboard-payload";

        let original = clipboard_fixtures::plain_text_snapshot(secret_clipboard);
        let clip_mock = MockClipboardBackend::new(original);
        let focus_mock = MockFocusProvider::single("wm_class=secret pid=77 id=7");
        let inject_mock = MockPasteInjector::default();

        let inserter =
            SafeInserter::with_settle(focus_mock, inject_mock, clip_mock, Duration::ZERO);

        let outcome = inserter
            .insert(
                "wm_class=secret pid=77 id=7",
                secret_transcript,
                "action-privacy-check",
            )
            .unwrap();

        // Проверяем форматирование структуры результата
        let outcome_debug = format!("{outcome:?}");
        assert!(!outcome_debug.contains(secret_transcript));
        assert!(!outcome_debug.contains(secret_clipboard));

        // Проверяем форматирование структуры ошибки при сбое
        let err = InsertionError::InjectionFailed {
            error: InjectionError::Failed("test error".into()),
            restoration_error: None,
        };
        let err_display = format!("{err}");
        let err_debug = format!("{err:?}");
        assert!(!err_display.contains(secret_transcript));
        assert!(!err_display.contains(secret_clipboard));
        assert!(!err_debug.contains(secret_transcript));
        assert!(!err_debug.contains(secret_clipboard));
    }

    #[test]
    fn crypto_provider_initialization_is_idempotent() {
        ensure_crypto_provider();
        assert!(is_crypto_provider_installed());
        // Повторный вызов безопасен, идемпотентен и сохраняет состояние
        ensure_crypto_provider();
        assert!(is_crypto_provider_installed());
    }

    #[test]
    fn crypto_provider_concurrent_initialization_is_safe() {
        let threads: Vec<_> = (0..8)
            .map(|_| {
                std::thread::spawn(|| {
                    ensure_crypto_provider();
                    assert!(is_crypto_provider_installed());
                })
            })
            .collect();
        for t in threads {
            t.join().expect("thread join failed");
        }
        assert!(is_crypto_provider_installed());
    }

    #[tokio::test]
    async fn tls_connection_to_unreachable_endpoint_fails_gracefully_without_panic() {
        ensure_crypto_provider();
        assert!(is_crypto_provider_installed());
        // Попытка TLS handshake на заведомо недоступный порт должна завершиться штатной
        // сетевой ошибкой (I/O error), а не panic из-за отсутствия CryptoProvider.
        let result = tokio_tungstenite::connect_async("wss://127.0.0.1:1/nonexistent").await;
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(
            matches!(err, tokio_tungstenite::tungstenite::Error::Io(_)),
            "Expected Io error, got: {err:?}"
        );
    }

    // --- frame_decoder WebSocket Frame Decoder & Setup Suite ---

    #[test]
    fn decode_live_frame_text_and_binary_json() {
        // 1. Text frame with setupComplete
        let text_setup = Message::Text(json!({ "setupComplete": {} }).to_string().into());
        let decoded = decode_live_frame(text_setup).unwrap();
        assert_eq!(decoded, DecodedFrame::Json(json!({ "setupComplete": {} })));

        // 2. Binary frame with setupComplete (strict UTF-8)
        let binary_setup = Message::Binary(
            json!({ "setupComplete": {} })
                .to_string()
                .into_bytes()
                .into(),
        );
        let decoded = decode_live_frame(binary_setup).unwrap();
        assert_eq!(decoded, DecodedFrame::Json(json!({ "setupComplete": {} })));

        // 3. Text frame with serverContent
        let text_content = Message::Text(
            json!({
                "serverContent": {
                    "inputTranscription": { "text": "тестовый транскрипт" },
                    "turnComplete": true
                }
            })
            .to_string()
            .into(),
        );
        let decoded = decode_live_frame(text_content).unwrap();
        match decoded {
            DecodedFrame::Json(val) => {
                let (interim, final_text) = extract_transcript_fields(&val).unwrap();
                assert_eq!(interim, None);
                assert_eq!(final_text, Some("тестовый транскрипт".to_string()));
                assert!(is_turn_complete(&val));
            }
            _ => panic!("Expected DecodedFrame::Json"),
        }

        // 4. Binary frame with serverContent
        let binary_content = Message::Binary(
            json!({
                "serverContent": {
                    "interimInputTranscription": { "text": "промежуточный" },
                    "turnComplete": false
                }
            })
            .to_string()
            .into_bytes()
            .into(),
        );
        let decoded = decode_live_frame(binary_content).unwrap();
        match decoded {
            DecodedFrame::Json(val) => {
                let (interim, final_text) = extract_transcript_fields(&val).unwrap();
                assert_eq!(interim, Some("промежуточный".to_string()));
                assert_eq!(final_text, None);
                assert!(!is_turn_complete(&val));
            }
            _ => panic!("Expected DecodedFrame::Json"),
        }
    }

    #[test]
    fn decode_live_frame_negative_invalid_utf8_binary() {
        // Invalid UTF-8 bytes in binary frame (e.g. 0xFF 0xFE)
        let invalid_utf8_msg = Message::Binary(vec![0xFF, 0xFE, 0xFD].into());
        let err = decode_live_frame(invalid_utf8_msg).unwrap_err();
        let err_msg = format!("{err:#}");
        assert!(
            err_msg.contains("invalid UTF-8 in binary frame"),
            "Error must specify invalid UTF-8: {err_msg}"
        );
        // Privacy invariant: raw payload bytes must not be formatted into error
        assert!(
            !err_msg.contains("255") && !err_msg.contains("254"),
            "Error must not leak raw bytes"
        );
    }

    #[test]
    fn decode_live_frame_negative_invalid_json_text_and_binary() {
        // Invalid JSON in Text frame
        let invalid_text = Message::Text("{not valid json".into());
        let err = decode_live_frame(invalid_text).unwrap_err();
        let err_msg = format!("{err:#}");
        assert!(
            err_msg.contains("invalid JSON"),
            "Error must specify invalid JSON: {err_msg}"
        );
        assert!(
            !err_msg.contains("{not valid json"),
            "Error must not leak raw payload: {err_msg}"
        );

        // Invalid JSON in Binary frame
        let invalid_binary = Message::Binary(b"{not valid json in binary".to_vec().into());
        let err = decode_live_frame(invalid_binary).unwrap_err();
        let err_msg = format!("{err:#}");
        assert!(
            err_msg.contains("invalid JSON in binary frame"),
            "Error must specify invalid JSON in binary frame: {err_msg}"
        );
        assert!(
            !err_msg.contains("{not valid json in binary"),
            "Error must not leak raw payload: {err_msg}"
        );
    }

    #[test]
    fn decode_live_frame_close_diagnostics() {
        use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
        use tokio_tungstenite::tungstenite::protocol::CloseFrame;

        // Close with code and reason
        let close_with_reason = Message::Close(Some(CloseFrame {
            code: CloseCode::Normal,
            reason: "normal closure".into(),
        }));
        let err = decode_live_frame(close_with_reason).unwrap_err();
        let err_msg = format!("{err:#}");
        assert!(err_msg.contains("code=1000"));
        assert!(err_msg.contains("normal closure"));

        // Close with code and empty reason
        let close_empty_reason = Message::Close(Some(CloseFrame {
            code: CloseCode::Away,
            reason: "".into(),
        }));
        let err = decode_live_frame(close_empty_reason).unwrap_err();
        let err_msg = format!("{err:#}");
        assert!(err_msg.contains("code=1001"));

        // Close without frame
        let close_none = Message::Close(None);
        let err = decode_live_frame(close_none).unwrap_err();
        assert!(format!("{err:#}").contains("closed by peer"));
    }

    #[test]
    fn decode_live_frame_ping_pong_other() {
        let ping = Message::Ping(vec![42, 43].into());
        assert_eq!(
            decode_live_frame(ping).unwrap(),
            DecodedFrame::Ping(vec![42, 43].into())
        );

        let pong = Message::Pong(vec![42, 43].into());
        assert_eq!(decode_live_frame(pong).unwrap(), DecodedFrame::Pong);
    }

    async fn run_mock_setup_test<F, Fut>(server_action: F) -> Result<()>
    where
        F: FnOnce(tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>) -> Fut
            + Send
            + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        use tokio::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let local_addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            server_action(ws).await;
        });

        let (mut client_ws, _) = tokio_tungstenite::connect_async(format!("ws://{}", local_addr))
            .await
            .unwrap();

        let res = wait_for_setup(&mut client_ws, Duration::from_secs(2)).await;
        let _ = server.await;
        res
    }

    #[tokio::test]
    async fn wait_for_setup_accepts_text_setup_complete() {
        let res = run_mock_setup_test(|mut ws| async move {
            ws.send(Message::Text(
                json!({ "setupComplete": {} }).to_string().into(),
            ))
            .await
            .unwrap();
        })
        .await;
        assert!(
            res.is_ok(),
            "Expected setup to succeed for Text setupComplete: {res:?}"
        );
    }

    #[tokio::test]
    async fn wait_for_setup_accepts_binary_setup_complete() {
        let res = run_mock_setup_test(|mut ws| async move {
            let bytes = json!({ "setupComplete": {} }).to_string().into_bytes();
            ws.send(Message::Binary(bytes.into())).await.unwrap();
        })
        .await;
        assert!(
            res.is_ok(),
            "Expected setup to succeed for Binary setupComplete: {res:?}"
        );
    }

    #[tokio::test]
    async fn wait_for_setup_handles_ping_and_pong_before_setup() {
        let res = run_mock_setup_test(|mut ws| async move {
            // Send transport Ping
            ws.send(Message::Ping(vec![10, 20].into())).await.unwrap();
            // Client must reply with Pong as standard transport behavior
            let pong_reply = ws.next().await.unwrap().unwrap();
            assert!(matches!(pong_reply, Message::Pong(p) if p == vec![10, 20]));

            // Send transport Pong (client ignores it)
            ws.send(Message::Pong(vec![30, 40].into())).await.unwrap();

            // Finally send Binary setupComplete
            let bytes = json!({ "setupComplete": {} }).to_string().into_bytes();
            ws.send(Message::Binary(bytes.into())).await.unwrap();
        })
        .await;
        assert!(
            res.is_ok(),
            "Setup must succeed when preceded by Ping and Pong: {res:?}"
        );
    }

    #[tokio::test]
    async fn wait_for_setup_negative_close_before_setup() {
        let res = run_mock_setup_test(|mut ws| async move {
            let _ = ws.close(None).await;
        })
        .await;
        assert!(res.is_err());
        let err_msg = format!("{:#}", res.unwrap_err());
        assert!(
            err_msg.contains("closed"),
            "Error must indicate connection closure: {err_msg}"
        );
    }

    #[tokio::test]
    async fn wait_for_setup_negative_invalid_utf8_binary_fails_fast() {
        let res = run_mock_setup_test(|mut ws| async move {
            ws.send(Message::Binary(vec![0xFF, 0xFE].into()))
                .await
                .unwrap();
        })
        .await;
        assert!(res.is_err());
        let err_msg = format!("{:#}", res.unwrap_err());
        assert!(
            err_msg.contains("invalid UTF-8 in binary frame"),
            "Error must indicate invalid UTF-8: {err_msg}"
        );
    }

    #[tokio::test]
    async fn wait_for_setup_negative_invalid_json_text_fails_fast() {
        let res = run_mock_setup_test(|mut ws| async move {
            ws.send(Message::Text("{invalid_json_here".into()))
                .await
                .unwrap();
        })
        .await;
        assert!(res.is_err());
        let err_msg = format!("{:#}", res.unwrap_err());
        assert!(
            err_msg.contains("invalid JSON"),
            "Error must indicate invalid JSON: {err_msg}"
        );
    }

    #[tokio::test]
    async fn wait_for_setup_negative_invalid_json_binary_fails_fast() {
        let res = run_mock_setup_test(|mut ws| async move {
            ws.send(Message::Binary(b"{invalid_binary_json".to_vec().into()))
                .await
                .unwrap();
        })
        .await;
        assert!(res.is_err());
        let err_msg = format!("{:#}", res.unwrap_err());
        assert!(
            err_msg.contains("invalid JSON in binary frame"),
            "Error must indicate invalid JSON in binary frame: {err_msg}"
        );
    }

    #[tokio::test]
    async fn wait_for_setup_negative_unexpected_json_fails_fast() {
        let res = run_mock_setup_test(|mut ws| async move {
            // Malformed/unexpected application message before setupComplete: must fail boundedly, NOT timeout
            ws.send(Message::Text(
                json!({ "unexpectedPayload": "not setupComplete" })
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        })
        .await;
        assert!(res.is_err());
        let err_msg = format!("{:#}", res.unwrap_err());
        assert!(
            err_msg.contains("unexpected message received before setupComplete"),
            "Error must report unexpected message: {err_msg}"
        );
    }

    #[tokio::test]
    async fn wait_for_setup_negative_non_object_json_fails_fast() {
        let res = run_mock_setup_test(|mut ws| async move {
            // JSON array instead of object
            let bytes = json!([1, 2, 3]).to_string().into_bytes();
            ws.send(Message::Binary(bytes.into())).await.unwrap();
        })
        .await;
        assert!(res.is_err());
        let err_msg = format!("{:#}", res.unwrap_err());
        assert!(
            err_msg.contains("expected JSON object with setupComplete"),
            "Error must report expected JSON object: {err_msg}"
        );
    }

    #[tokio::test]
    async fn wait_for_setup_negative_setup_rejected_error() {
        let res = run_mock_setup_test(|mut ws| async move {
            let bytes = json!({
                "error": {
                    "code": 403,
                    "message": "API key expired or invalid"
                }
            })
            .to_string()
            .into_bytes();
            ws.send(Message::Binary(bytes.into())).await.unwrap();
        })
        .await;
        assert!(res.is_err());
        let err_msg = format!("{:#}", res.unwrap_err());
        assert!(
            err_msg.contains("Gemini Live setup rejected"),
            "Error must indicate setup rejection: {err_msg}"
        );
    }

    #[test]
    fn transcription_server_content_in_text_and_binary() {
        let text_json = json!({
            "serverContent": {
                "inputTranscription": { "text": "финальный текст" },
                "interimInputTranscription": { "text": "промежуточный текст" },
                "turnComplete": true,
                "generationComplete": true
            }
        });

        // From Value directly
        let (interim, final_text) = extract_transcript_fields(&text_json).unwrap();
        assert_eq!(interim, Some("промежуточный текст".to_string()));
        assert_eq!(final_text, Some("финальный текст".to_string()));
        assert!(is_turn_complete(&text_json));

        // From Text frame decoding
        let text_frame = Message::Text(text_json.to_string().into());
        let decoded = decode_live_frame(text_frame).unwrap();
        if let DecodedFrame::Json(val) = decoded {
            assert_eq!(
                extract_transcript_fields(&val),
                Some((interim.clone(), final_text.clone()))
            );
            assert!(is_turn_complete(&val));
        } else {
            panic!("Expected DecodedFrame::Json");
        }

        // From Binary frame decoding
        let binary_frame = Message::Binary(text_json.to_string().into_bytes().into());
        let decoded = decode_live_frame(binary_frame).unwrap();
        if let DecodedFrame::Json(val) = decoded {
            assert_eq!(extract_transcript_fields(&val), Some((interim, final_text)));
            assert!(is_turn_complete(&val));
        } else {
            panic!("Expected DecodedFrame::Json");
        }
    }

    #[test]
    fn privacy_contract_gemini_decoder_never_leaks_secrets_or_payloads() {
        let fake_secret_api_key = "test-api-key";
        let fake_user_transcript = "test-user-transcript";
        let fake_raw_audio_base64 = "UklGRi4AAABXQVZFZm10IBAAAAABAAEAQB8AAEAfAAABAAgAZGF0YQAAAAA=";

        // 1. Invalid JSON containing sensitive strings
        let bad_json_text = format!(
            "{{ apiKey: \"{}\", transcript: \"{}\", not_valid_json",
            fake_secret_api_key, fake_user_transcript
        );
        let err = decode_live_frame(Message::Text(bad_json_text.into())).unwrap_err();
        let err_str = format!("{err:#}");
        assert!(!err_str.contains(fake_secret_api_key));
        assert!(!err_str.contains(fake_user_transcript));

        // 2. Binary invalid JSON containing sensitive audio base64
        let bad_binary = format!(
            "{{ audio: \"{}\", malformed_json_without_closing",
            fake_raw_audio_base64
        )
        .into_bytes();
        let err = decode_live_frame(Message::Binary(bad_binary.into())).unwrap_err();
        let err_str = format!("{err:#}");
        assert!(!err_str.contains(fake_raw_audio_base64));

        // 3. Binary invalid UTF-8 with secret substring before invalid bytes
        let mut raw_bytes = fake_secret_api_key.as_bytes().to_vec();
        raw_bytes.extend_from_slice(&[0xFF, 0xFE]);
        let err = decode_live_frame(Message::Binary(raw_bytes.into())).unwrap_err();
        let err_str = format!("{err:#}");
        assert!(!err_str.contains(fake_secret_api_key));
    }

    // --- finalization Gemini Transcribe Live Finalization Semantics Tests ---

    #[test]
    fn voice_activity_end_structural_detection() {
        // CamelCase object with voiceActivityType
        let msg1 = json!({
            "voiceActivity": {
                "voiceActivityType": "ACTIVITY_END"
            }
        });
        assert!(is_voice_activity_end(&msg1).unwrap());

        // ACTIVITY_START is NOT activity end
        let msg_start = json!({
            "voiceActivity": {
                "voiceActivityType": "ACTIVITY_START"
            }
        });
        assert!(!is_voice_activity_end(&msg_start).unwrap());

        // Full proto enum name
        let msg2 = json!({
            "voiceActivity": {
                "voiceActivityType": "VOICE_ACTIVITY_TYPE_ACTIVITY_END"
            }
        });
        assert!(is_voice_activity_end(&msg2).unwrap());

        // Snake_case
        let msg3 = json!({
            "voice_activity": {
                "voice_activity_type": "ACTIVITY_END"
            }
        });
        assert!(is_voice_activity_end(&msg3).unwrap());

        // activityEnd object key
        let msg4 = json!({
            "voiceActivity": {
                "activityEnd": {}
            }
        });
        assert!(is_voice_activity_end(&msg4).unwrap());

        // Inside serverContent
        let msg5 = json!({
            "serverContent": {
                "voiceActivity": {
                    "voiceActivityType": "ACTIVITY_END"
                }
            }
        });
        assert!(is_voice_activity_end(&msg5).unwrap());

        // voiceActivityDetectionSignal
        let msg6 = json!({
            "voiceActivityDetectionSignal": {
                "vadSignalType": "ACTIVITY_END"
            }
        });
        assert!(is_voice_activity_end(&msg6).unwrap());

        // String value
        let msg7 = json!({
            "voiceActivity": "ACTIVITY_END"
        });
        assert!(is_voice_activity_end(&msg7).unwrap());

        // Helper string parser
        assert!(voice_activity_end(&msg1.to_string()));
        assert!(!voice_activity_end(&msg_start.to_string()));
        assert!(!voice_activity_end("invalid-json"));
        assert!(!voice_activity_end("{}"));
    }

    // --- voice_activity Voice Activity Type & Alias Regression Suite ---

    #[test]
    fn voice_activity_type_end_and_start() {
        // 1. voiceActivity: {"type":"ACTIVITY_END"} -> END
        let msg_end = json!({
            "voiceActivity": {
                "type": "ACTIVITY_END"
            }
        });
        assert_eq!(
            detect_voice_activity(&msg_end).unwrap(),
            Some(VoiceActivitySignal::End)
        );
        assert!(is_voice_activity_end(&msg_end).unwrap());
        assert!(voice_activity_end(&msg_end.to_string()));

        // 2. voiceActivity: {"type":"ACTIVITY_START"} -> START
        let msg_start = json!({
            "voiceActivity": {
                "type": "ACTIVITY_START"
            }
        });
        assert_eq!(
            detect_voice_activity(&msg_start).unwrap(),
            Some(VoiceActivitySignal::Start)
        );
        assert!(!is_voice_activity_end(&msg_start).unwrap());
        assert!(!voice_activity_end(&msg_start.to_string()));
    }

    #[test]
    fn voice_activity_legacy_aliases_preservation() {
        // 3. Each old alias preserved
        // 3a. voiceActivityType
        let msg_vat_end = json!({ "voiceActivity": { "voiceActivityType": "ACTIVITY_END" } });
        let msg_vat_start = json!({ "voiceActivity": { "voiceActivityType": "ACTIVITY_START" } });
        assert_eq!(
            detect_voice_activity(&msg_vat_end).unwrap(),
            Some(VoiceActivitySignal::End)
        );
        assert_eq!(
            detect_voice_activity(&msg_vat_start).unwrap(),
            Some(VoiceActivitySignal::Start)
        );
        assert!(is_voice_activity_end(&msg_vat_end).unwrap());
        assert!(!is_voice_activity_end(&msg_vat_start).unwrap());

        // 3b. voice_activity_type
        let msg_vat_snake_end =
            json!({ "voice_activity": { "voice_activity_type": "ACTIVITY_END" } });
        let msg_vat_snake_start =
            json!({ "voice_activity": { "voice_activity_type": "ACTIVITY_START" } });
        assert_eq!(
            detect_voice_activity(&msg_vat_snake_end).unwrap(),
            Some(VoiceActivitySignal::End)
        );
        assert_eq!(
            detect_voice_activity(&msg_vat_snake_start).unwrap(),
            Some(VoiceActivitySignal::Start)
        );

        // 3c. activityType
        let msg_at_end = json!({ "voiceActivity": { "activityType": "ACTIVITY_END" } });
        let msg_at_start = json!({ "voiceActivity": { "activityType": "ACTIVITY_START" } });
        assert_eq!(
            detect_voice_activity(&msg_at_end).unwrap(),
            Some(VoiceActivitySignal::End)
        );
        assert_eq!(
            detect_voice_activity(&msg_at_start).unwrap(),
            Some(VoiceActivitySignal::Start)
        );

        // 3d. activity_type
        let msg_at_snake_end = json!({ "voice_activity": { "activity_type": "ACTIVITY_END" } });
        let msg_at_snake_start = json!({ "voice_activity": { "activity_type": "ACTIVITY_START" } });
        assert_eq!(
            detect_voice_activity(&msg_at_snake_end).unwrap(),
            Some(VoiceActivitySignal::End)
        );
        assert_eq!(
            detect_voice_activity(&msg_at_snake_start).unwrap(),
            Some(VoiceActivitySignal::Start)
        );

        // 3e. activityEnd / activity_end
        let msg_ae = json!({ "voiceActivity": { "activityEnd": {} } });
        let msg_ae_snake = json!({ "voice_activity": { "activity_end": {} } });
        assert_eq!(
            detect_voice_activity(&msg_ae).unwrap(),
            Some(VoiceActivitySignal::End)
        );
        assert_eq!(
            detect_voice_activity(&msg_ae_snake).unwrap(),
            Some(VoiceActivitySignal::End)
        );

        // 3f. activityStart / activity_start
        let msg_as = json!({ "voiceActivity": { "activityStart": {} } });
        let msg_as_snake = json!({ "voice_activity": { "activity_start": {} } });
        assert_eq!(
            detect_voice_activity(&msg_as).unwrap(),
            Some(VoiceActivitySignal::Start)
        );
        assert_eq!(
            detect_voice_activity(&msg_as_snake).unwrap(),
            Some(VoiceActivitySignal::Start)
        );

        // 3g. Agreeing aliases: multiple aliases present without conflict
        let msg_agree1 = json!({
            "voiceActivity": {
                "type": "ACTIVITY_END",
                "voiceActivityType": "ACTIVITY_END"
            }
        });
        assert_eq!(
            detect_voice_activity(&msg_agree1).unwrap(),
            Some(VoiceActivitySignal::End)
        );
        assert!(is_voice_activity_end(&msg_agree1).unwrap());

        let msg_agree2 = json!({
            "voiceActivity": {
                "type": "ACTIVITY_END",
                "activityEnd": {}
            }
        });
        assert_eq!(
            detect_voice_activity(&msg_agree2).unwrap(),
            Some(VoiceActivitySignal::End)
        );
        assert!(is_voice_activity_end(&msg_agree2).unwrap());
    }

    #[test]
    fn voice_activity_conflicting_aliases_fail_closed() {
        // 4. conflicting aliases -> diagnostic/failure
        let msg_conflict1 = json!({
            "voiceActivity": {
                "type": "ACTIVITY_END",
                "voiceActivityType": "ACTIVITY_START"
            }
        });
        let err1 = detect_voice_activity(&msg_conflict1)
            .unwrap_err()
            .to_string();
        assert!(err1.contains("conflicting voiceActivity aliases"));
        assert!(is_voice_activity_end(&msg_conflict1).is_err());
        assert!(!voice_activity_end(&msg_conflict1.to_string()));

        let msg_conflict2 = json!({
            "voiceActivity": {
                "type": "ACTIVITY_START",
                "activityEnd": {}
            }
        });
        let err2 = detect_voice_activity(&msg_conflict2)
            .unwrap_err()
            .to_string();
        assert!(err2.contains("conflicting voiceActivity aliases"));
        assert!(is_voice_activity_end(&msg_conflict2).is_err());

        let msg_conflict3 = json!({
            "voiceActivity": {
                "type": "ACTIVITY_END",
                "voiceActivityType": "UNKNOWN_CUSTOM"
            }
        });
        let err3 = detect_voice_activity(&msg_conflict3)
            .unwrap_err()
            .to_string();
        assert!(err3.contains("conflicting voiceActivity aliases"));
        assert!(is_voice_activity_end(&msg_conflict3).is_err());

        let msg_conflict4 = json!({
            "voiceActivity": {
                "activityStart": {},
                "activityEnd": {}
            }
        });
        let err4 = detect_voice_activity(&msg_conflict4)
            .unwrap_err()
            .to_string();
        assert!(err4.contains("conflicting voiceActivity aliases"));
        assert!(is_voice_activity_end(&msg_conflict4).is_err());

        let msg_conflict5 = json!({
            "voiceActivity": {
                "type": "ACTIVITY_END"
            },
            "serverContent": {
                "voiceActivity": {
                    "type": "ACTIVITY_START"
                }
            }
        });
        let err5 = detect_voice_activity(&msg_conflict5)
            .unwrap_err()
            .to_string();
        assert!(err5.contains("conflicting voiceActivity signals"));
        assert!(is_voice_activity_end(&msg_conflict5).is_err());

        // Privacy boundary check on error diagnostics
        assert!(!err1.contains("AIzaSy"));
        assert!(!err2.contains("AIzaSy"));
    }

    #[test]
    fn voice_activity_unknown_type_not_end() {
        // 5. unknown type -> not END, no panic
        let msg_unknown1 = json!({
            "voiceActivity": {
                "type": "FUTURE_UNKNOWN_TYPE"
            }
        });
        assert_eq!(detect_voice_activity(&msg_unknown1).unwrap(), None);
        assert!(!is_voice_activity_end(&msg_unknown1).unwrap());
        assert!(!voice_activity_end(&msg_unknown1.to_string()));

        let msg_unknown2 = json!({
            "voiceActivity": {
                "voiceActivityType": "RANDOM_EVENT"
            }
        });
        assert_eq!(detect_voice_activity(&msg_unknown2).unwrap(), None);
        assert!(!is_voice_activity_end(&msg_unknown2).unwrap());

        let msg_unknown3 = json!({
            "voiceActivity": "UNKNOWN_STRING_SIGNAL"
        });
        assert_eq!(detect_voice_activity(&msg_unknown3).unwrap(), None);
        assert!(!is_voice_activity_end(&msg_unknown3).unwrap());

        let msg_empty = json!({});
        assert_eq!(detect_voice_activity(&msg_empty).unwrap(), None);
        assert!(!is_voice_activity_end(&msg_empty).unwrap());
    }

    #[test]
    fn voice_activity_binary_live_shape_fixture() {
        // 6. Binary live-shape fixture with audioOffset and type
        let raw_live_json = json!({
            "serverContent": {},
            "voiceActivity": {
                "audioOffset": "0.100s",
                "type": "ACTIVITY_END"
            }
        });
        let binary_bytes = raw_live_json.to_string().into_bytes();
        let frame = decode_live_frame(Message::Binary(binary_bytes.into())).unwrap();
        let DecodedFrame::Json(value) = frame else {
            panic!("expected DecodedFrame::Json");
        };

        assert_eq!(
            detect_voice_activity(&value).unwrap(),
            Some(VoiceActivitySignal::End)
        );
        assert!(is_voice_activity_end(&value).unwrap());
        assert!(voice_activity_end(&value.to_string()));

        // Also verify live START fixture
        let raw_live_start = json!({
            "serverContent": {},
            "voiceActivity": {
                "audioOffset": "0.005s",
                "type": "ACTIVITY_START"
            }
        });
        let start_bytes = raw_live_start.to_string().into_bytes();
        let start_frame = decode_live_frame(Message::Binary(start_bytes.into())).unwrap();
        let DecodedFrame::Json(start_val) = start_frame else {
            panic!("expected DecodedFrame::Json");
        };
        assert_eq!(
            detect_voice_activity(&start_val).unwrap(),
            Some(VoiceActivitySignal::Start)
        );
        assert!(!is_voice_activity_end(&start_val).unwrap());
    }

    #[tokio::test]
    async fn gemini_session_live_shape_binary_audio_offset_and_type_finalization() {
        use tokio::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let local_addr = listener.local_addr().unwrap();

        let server_task = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();

            // Setup
            let _ = ws.next().await.unwrap().unwrap();
            ws.send(Message::Binary(
                json!({ "setupComplete": {} })
                    .to_string()
                    .into_bytes()
                    .into(),
            ))
            .await
            .unwrap();

            // Activity start & audio & activity end from client
            let _ = ws.next().await.unwrap().unwrap();
            let _ = ws.next().await.unwrap().unwrap();
            let _ = ws.next().await.unwrap().unwrap();

            // Server sends live binary shape with audioOffset and type = ACTIVITY_END
            ws.send(Message::Binary(
                json!({
                    "serverContent": {},
                    "voiceActivity": {
                        "audioOffset": "0.100s",
                        "type": "ACTIVITY_END"
                    }
                })
                .to_string()
                .into_bytes()
                .into(),
            ))
            .await
            .unwrap();

            tokio::time::sleep(Duration::from_millis(300)).await;
        });

        let config = GeminiLiveConfig {
            api_key: "mock-test-key".to_string(),
            model: "gemini-3.5-transcribe-live".to_string(),
            vocabulary: vec![],
            connect_timeout: Duration::from_secs(2),
            finalization_timeout: Duration::from_secs(2),
            post_activity_quiescence: Duration::from_millis(60),
            mode: "SMART".to_string(),
            endpoint_url: Some(format!("ws://{}", local_addr)),
        };

        let client = GeminiLiveClient::new(config);
        let result = client
            .transcribe_bytes(vec![0_u8; 3200])
            .await
            .expect("live binary shape should finalize cleanly");
        assert_eq!(result.text, "");
        assert_eq!(result.audio_bytes, 3200);
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn gemini_session_conflicting_aliases_fails_closed_with_protocol_diagnostic() {
        use tokio::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let local_addr = listener.local_addr().unwrap();

        let server_task = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();

            let _ = ws.next().await.unwrap().unwrap();
            ws.send(Message::Text(
                json!({ "setupComplete": {} }).to_string().into(),
            ))
            .await
            .unwrap();

            let _ = ws.next().await.unwrap().unwrap();
            let _ = ws.next().await.unwrap().unwrap();
            let _ = ws.next().await.unwrap().unwrap();

            // Send conflicting aliases
            ws.send(Message::Text(
                json!({
                    "voiceActivity": {
                        "type": "ACTIVITY_END",
                        "voiceActivityType": "ACTIVITY_START"
                    }
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();

            tokio::time::sleep(Duration::from_millis(100)).await;
        });

        let config = GeminiLiveConfig {
            api_key: "mock-test-key".to_string(),
            model: "gemini-3.5-transcribe-live".to_string(),
            vocabulary: vec![],
            connect_timeout: Duration::from_secs(2),
            finalization_timeout: Duration::from_secs(2),
            post_activity_quiescence: Duration::from_millis(60),
            mode: "SMART".to_string(),
            endpoint_url: Some(format!("ws://{}", local_addr)),
        };

        let client = GeminiLiveClient::new(config);
        let err = client
            .transcribe_bytes(vec![0_u8; 3200])
            .await
            .expect_err("conflicting aliases must fail closed");
        let err_msg = format!("{err:#}");
        assert!(err_msg.contains("conflicting voiceActivity aliases"));
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn gemini_session_transcription_before_activity_end() {
        use tokio::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let local_addr = listener.local_addr().unwrap();

        let server_task = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();

            // Setup
            let _ = ws.next().await.unwrap().unwrap();
            ws.send(Message::Text(
                json!({ "setupComplete": {} }).to_string().into(),
            ))
            .await
            .unwrap();

            // Activity start
            let _ = ws.next().await.unwrap().unwrap();

            // Audio chunk
            let _ = ws.next().await.unwrap().unwrap();

            // Activity end
            let _ = ws.next().await.unwrap().unwrap();

            // 1. Send transcription before ACTIVITY_END
            ws.send(Message::Text(
                json!({
                    "serverContent": {
                        "inputTranscription": { "text": "Текст до окончания активности" }
                    }
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();

            // 2. Send ACTIVITY_END
            ws.send(Message::Text(
                json!({
                    "voiceActivity": {
                        "voiceActivityType": "ACTIVITY_END"
                    }
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();

            tokio::time::sleep(Duration::from_millis(300)).await;
        });

        let config = GeminiLiveConfig {
            api_key: "mock-test-key".to_string(),
            model: "gemini-3.5-transcribe-live".to_string(),
            vocabulary: vec![],
            connect_timeout: Duration::from_secs(2),
            finalization_timeout: Duration::from_secs(2),
            post_activity_quiescence: Duration::from_millis(80),
            mode: "SMART".to_string(),
            endpoint_url: Some(format!("ws://{}", local_addr)),
        };

        let client = GeminiLiveClient::new(config);
        let result = client
            .transcribe_bytes(vec![0_u8; 3200])
            .await
            .expect("transcription should succeed");
        assert_eq!(result.text, "Текст до окончания активности");
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn gemini_session_transcription_after_activity_end() {
        use tokio::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let local_addr = listener.local_addr().unwrap();

        let server_task = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();

            let _ = ws.next().await.unwrap().unwrap();
            ws.send(Message::Binary(
                json!({ "setupComplete": {} })
                    .to_string()
                    .into_bytes()
                    .into(),
            ))
            .await
            .unwrap();
            let _ = ws.next().await.unwrap().unwrap();
            let _ = ws.next().await.unwrap().unwrap();
            let _ = ws.next().await.unwrap().unwrap();

            // 1. Send ACTIVITY_END first
            ws.send(Message::Binary(
                json!({
                    "voiceActivity": {
                        "voiceActivityType": "ACTIVITY_END"
                    }
                })
                .to_string()
                .into_bytes()
                .into(),
            ))
            .await
            .unwrap();

            // Small delay within quiescence window (150ms quiescence)
            tokio::time::sleep(Duration::from_millis(30)).await;

            // 2. Late transcription after ACTIVITY_END
            ws.send(Message::Binary(
                json!({
                    "serverContent": {
                        "inputTranscription": { "text": "Поздняя транскрипция после активности" }
                    }
                })
                .to_string()
                .into_bytes()
                .into(),
            ))
            .await
            .unwrap();

            tokio::time::sleep(Duration::from_millis(300)).await;
        });

        let config = GeminiLiveConfig {
            api_key: "mock-test-key".to_string(),
            model: "gemini-3.5-transcribe-live".to_string(),
            vocabulary: vec![],
            connect_timeout: Duration::from_secs(2),
            finalization_timeout: Duration::from_secs(2),
            post_activity_quiescence: Duration::from_millis(150),
            mode: "SMART".to_string(),
            endpoint_url: Some(format!("ws://{}", local_addr)),
        };

        let client = GeminiLiveClient::new(config);
        let result = client
            .transcribe_bytes(vec![0_u8; 3200])
            .await
            .expect("transcription should succeed");
        assert_eq!(result.text, "Поздняя транскрипция после активности");
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn gemini_session_multiple_post_end_updates_reset_quiescence() {
        use tokio::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let local_addr = listener.local_addr().unwrap();

        let server_task = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();

            let _ = ws.next().await.unwrap().unwrap();
            ws.send(Message::Text(
                json!({ "setupComplete": {} }).to_string().into(),
            ))
            .await
            .unwrap();
            let _ = ws.next().await.unwrap().unwrap();
            let _ = ws.next().await.unwrap().unwrap();
            let _ = ws.next().await.unwrap().unwrap();

            // 1. Send ACTIVITY_END
            ws.send(Message::Text(
                json!({
                    "voiceActivity": {
                        "voiceActivityType": "ACTIVITY_END"
                    }
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();

            // Quiescence is 150ms.
            // Send interim update at +30ms (< 150ms). Resets timer.
            tokio::time::sleep(Duration::from_millis(30)).await;
            ws.send(Message::Text(
                json!({
                    "serverContent": {
                        "interimInputTranscription": { "text": "промежуточная гипотеза" }
                    }
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();

            // Send first final update at +30ms. Resets timer.
            tokio::time::sleep(Duration::from_millis(30)).await;
            ws.send(Message::Text(
                json!({
                    "serverContent": {
                        "inputTranscription": { "text": "Первый сегмент" }
                    }
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();

            // Send second final update at +30ms. Resets timer.
            tokio::time::sleep(Duration::from_millis(30)).await;
            ws.send(Message::Text(
                json!({
                    "serverContent": {
                        "inputTranscription": { "text": "Второй сегмент" }
                    }
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();

            tokio::time::sleep(Duration::from_millis(300)).await;
        });

        let config = GeminiLiveConfig {
            api_key: "mock-test-key".to_string(),
            model: "gemini-3.5-transcribe-live".to_string(),
            vocabulary: vec![],
            connect_timeout: Duration::from_secs(2),
            finalization_timeout: Duration::from_secs(2),
            post_activity_quiescence: Duration::from_millis(150),
            mode: "SMART".to_string(),
            endpoint_url: Some(format!("ws://{}", local_addr)),
        };

        let client = GeminiLiveClient::new(config);
        let result = client
            .transcribe_bytes(vec![0_u8; 3200])
            .await
            .expect("transcription should succeed");
        // All final segments accumulated, interim was NOT inserted into final segments
        assert_eq!(result.text, "Первый сегмент Второй сегмент");
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn gemini_session_activity_end_without_transcript_clean_empty() {
        use tokio::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let local_addr = listener.local_addr().unwrap();

        let server_task = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();

            let _ = ws.next().await.unwrap().unwrap();
            ws.send(Message::Binary(
                json!({ "setupComplete": {} })
                    .to_string()
                    .into_bytes()
                    .into(),
            ))
            .await
            .unwrap();
            let _ = ws.next().await.unwrap().unwrap();
            let _ = ws.next().await.unwrap().unwrap();
            let _ = ws.next().await.unwrap().unwrap();

            // Valid manual activity with no transcript
            ws.send(Message::Binary(
                json!({
                    "voiceActivity": {
                        "voiceActivityType": "ACTIVITY_END"
                    },
                    "serverContent": {}
                })
                .to_string()
                .into_bytes()
                .into(),
            ))
            .await
            .unwrap();

            tokio::time::sleep(Duration::from_millis(300)).await;
        });

        let config = GeminiLiveConfig {
            api_key: "mock-test-key".to_string(),
            model: "gemini-3.5-transcribe-live".to_string(),
            vocabulary: vec![],
            connect_timeout: Duration::from_secs(2),
            finalization_timeout: Duration::from_secs(2),
            post_activity_quiescence: Duration::from_millis(60),
            mode: "SMART".to_string(),
            endpoint_url: Some(format!("ws://{}", local_addr)),
        };

        let client = GeminiLiveClient::new(config);
        let result = client
            .transcribe_bytes(vec![0_u8; 3200])
            .await
            .expect("silent session should return Ok empty");
        assert_eq!(result.text, "");
        assert_eq!(result.audio_bytes, 3200);
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn gemini_session_timeout_without_activity_end_bounded_failure() {
        use tokio::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let local_addr = listener.local_addr().unwrap();

        let server_task = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();

            let _ = ws.next().await.unwrap().unwrap();
            ws.send(Message::Text(
                json!({ "setupComplete": {} }).to_string().into(),
            ))
            .await
            .unwrap();
            let _ = ws.next().await.unwrap().unwrap();
            let _ = ws.next().await.unwrap().unwrap();
            let _ = ws.next().await.unwrap().unwrap();

            // Keep connection open without sending ACTIVITY_END or turnComplete
            tokio::time::sleep(Duration::from_millis(300)).await;
        });

        let config = GeminiLiveConfig {
            api_key: "mock-test-key".to_string(),
            model: "gemini-3.5-transcribe-live".to_string(),
            vocabulary: vec![],
            connect_timeout: Duration::from_secs(2),
            finalization_timeout: Duration::from_millis(80),
            post_activity_quiescence: Duration::from_millis(50),
            mode: "SMART".to_string(),
            endpoint_url: Some(format!("ws://{}", local_addr)),
        };

        let client = GeminiLiveClient::new(config);
        let err = client
            .transcribe_bytes(vec![0_u8; 3200])
            .await
            .expect_err("should time out without activity_end or turnComplete");
        assert!(err
            .to_string()
            .contains("Gemini Live finalization timed out"));
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn gemini_session_late_update_after_finalized_cannot_cause_second_result() {
        use tokio::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let local_addr = listener.local_addr().unwrap();

        let (late_tx, mut late_rx) = tokio::sync::mpsc::channel::<()>(1);

        let server_task = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();

            let _ = ws.next().await.unwrap().unwrap();
            ws.send(Message::Text(
                json!({ "setupComplete": {} }).to_string().into(),
            ))
            .await
            .unwrap();
            let _ = ws.next().await.unwrap().unwrap();
            let _ = ws.next().await.unwrap().unwrap();
            let _ = ws.next().await.unwrap().unwrap();

            ws.send(Message::Text(
                json!({
                    "serverContent": {
                        "inputTranscription": { "text": "Финальный результат" }
                    }
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();

            ws.send(Message::Text(
                json!({
                    "voiceActivity": {
                        "voiceActivityType": "ACTIVITY_END"
                    }
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();

            // Wait until client has completed its transcription
            let _ = late_rx.recv().await;

            // Late update attempted after finalization has already completed
            let _ = ws
                .send(Message::Text(
                    json!({
                        "serverContent": {
                            "inputTranscription": { "text": "Опоздавшее сообщение после финализации" }
                        }
                    })
                    .to_string()
                    .into(),
                ))
                .await;
        });

        let config = GeminiLiveConfig {
            api_key: "mock-test-key".to_string(),
            model: "gemini-3.5-transcribe-live".to_string(),
            vocabulary: vec![],
            connect_timeout: Duration::from_secs(2),
            finalization_timeout: Duration::from_secs(2),
            post_activity_quiescence: Duration::from_millis(50),
            mode: "SMART".to_string(),
            endpoint_url: Some(format!("ws://{}", local_addr)),
        };

        let client = GeminiLiveClient::new(config);
        let result = client
            .transcribe_bytes(vec![0_u8; 3200])
            .await
            .expect("should succeed");
        assert_eq!(result.text, "Финальный результат");

        // Signal server that client completed
        let _ = late_tx.send(()).await;

        // Verify that only one insertion occurs in SafeInserter
        let clip_mock = MockClipboardBackend::new(ClipboardSnapshot::Empty);
        let focus_mock = MockFocusProvider::single("wm_class=editor pid=100 id=1");
        let inject_mock = MockPasteInjector::default();
        let inserter =
            SafeInserter::with_settle(focus_mock, inject_mock.clone(), clip_mock, Duration::ZERO);

        let outcome = inserter
            .insert("wm_class=editor pid=100 id=1", &result.text, "act-1")
            .unwrap();
        assert!(matches!(outcome, InsertionOutcome::Success { .. }));
        assert_eq!(inject_mock.calls().len(), 1);

        server_task.await.unwrap();
    }

    #[test]
    fn privacy_no_raw_transcript_audio_or_key_in_diagnostics() {
        let secret_key = "test-api-key";
        let sensitive_transcript = "совершенно секретный текст диктовки";
        let raw_audio = vec![0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC, 0xDE, 0xF0];

        // 1. Config debug formatting redacts api_key
        let config = GeminiLiveConfig {
            api_key: secret_key.to_string(),
            model: "gemini-3.5-transcribe-live".to_string(),
            vocabulary: vec!["Term".to_string()],
            connect_timeout: Duration::from_secs(5),
            finalization_timeout: Duration::from_millis(2500),
            post_activity_quiescence: Duration::from_millis(1000),
            mode: "SMART".to_string(),
            endpoint_url: None,
        };
        let debug_repr = format!("{:?}", config);
        assert!(!debug_repr.contains(secret_key));
        assert!(debug_repr.contains("<REDACTED>"));

        // 2. Decoder error on invalid binary frame containing audio/raw bytes doesn't leak raw byte values
        let bad_binary_msg = Message::Binary(raw_audio.into());
        let err = decode_live_frame(bad_binary_msg).unwrap_err().to_string();
        assert!(!err.contains("0x12"));
        assert!(!err.contains("0x34"));

        // 3. Close frame diagnostics contain only codes/reasons, no sensitive payload
        let close_msg =
            Message::Close(Some(tokio_tungstenite::tungstenite::protocol::CloseFrame {
                code: 1000.into(),
                reason: "normal closure".into(),
            }));
        let err = decode_live_frame(close_msg).unwrap_err().to_string();
        assert!(!err.contains(secret_key));
        assert!(!err.contains(sensitive_transcript));
        assert!(err.contains("1000"));
        assert!(err.contains("normal closure"));
    }

    #[test]
    fn test_gemini_vocabulary_runtime_equals_config_vocabulary_exactly() {
        let toml_content = r#"
[transcription]
mode = "SMART"
vocabulary = [
    "Визор",
    "project-marker"
]
"#;
        let config: VoiceConfig = toml::from_str(toml_content).unwrap();
        assert_eq!(
            config.transcription.vocabulary,
            vec!["Визор", "project-marker"]
        );
        assert_eq!(
            config.effective_vocabulary(),
            vec!["Визор", "project-marker"]
        );

        let gemini_cfg = GeminiLiveConfig::from_config_with_api_key(&config, "mock-api-key");
        assert_eq!(gemini_cfg.vocabulary, vec!["Визор", "project-marker"]);
    }

    #[test]
    fn test_gemini_vocabulary_hidden_builtins_not_added() {
        let toml_content = r#"
[transcription]
mode = "VERBATIM"
vocabulary = [
    "SingleIsolatedTerm"
]
"#;
        let config: VoiceConfig = toml::from_str(toml_content).unwrap();
        assert_eq!(config.transcription.vocabulary, vec!["SingleIsolatedTerm"]);
        let gemini_cfg = GeminiLiveConfig::from_config_with_api_key(&config, "mock-api-key");
        assert_eq!(gemini_cfg.vocabulary, vec!["SingleIsolatedTerm"]);
        // Ни один из бывших built-in не должен присутствовать
        for builtin in STARTER_VOCABULARY {
            assert!(!gemini_cfg.vocabulary.iter().any(|v| v == builtin));
        }

        let absent_config: VoiceConfig =
            toml::from_str("[transcription]\nmode = \"SMART\"\n").unwrap();
        assert!(absent_config.effective_vocabulary().is_empty());
        let absent_gemini_cfg =
            GeminiLiveConfig::from_config_with_api_key(&absent_config, "mock-api-key");
        assert!(absent_gemini_cfg.vocabulary.is_empty());
    }

    #[test]
    fn test_gemini_vocabulary_removed_config_term_does_not_return() {
        // Пользователь удалил "Визор" и "project-marker" из starter vocabulary
        let user_vocab: Vec<String> = starter_vocabulary()
            .into_iter()
            .filter(|term| term != "Визор" && term != "project-marker")
            .collect();
        assert_eq!(user_vocab.len(), 10);

        let config_toml = format!(
            "[transcription]\nmode = \"SMART\"\nvocabulary = {:?}\n",
            user_vocab
        );
        let parsed: VoiceConfig = toml::from_str(&config_toml).unwrap();
        assert_eq!(parsed.transcription.vocabulary.len(), 10);
        assert!(!parsed
            .transcription
            .vocabulary
            .contains(&"Визор".to_string()));
        assert!(!parsed
            .transcription
            .vocabulary
            .contains(&"project-marker".to_string()));

        let gemini_cfg = GeminiLiveConfig::from_config_with_api_key(&parsed, "mock-api-key");
        assert_eq!(gemini_cfg.vocabulary.len(), 10);
        assert!(!gemini_cfg.vocabulary.contains(&"Визор".to_string()));
        assert!(!gemini_cfg
            .vocabulary
            .contains(&"project-marker".to_string()));

        // Повторная миграция не должна возвращать удалённые термины
        let migration_res = migrate_legacy_config_str(&config_toml).unwrap();
        assert_eq!(migration_res, None); // no modification, idempotent
    }

    #[test]
    fn test_gemini_vocabulary_empty_canonical_vocabulary_remains_empty_effective() {
        let empty_toml = r#"
[transcription]
mode = "SMART"
vocabulary = []
"#;
        let parsed: VoiceConfig = toml::from_str(empty_toml).unwrap();
        assert!(parsed.transcription.vocabulary.is_empty());
        assert!(parsed.effective_vocabulary().is_empty());

        let gemini_cfg = GeminiLiveConfig::from_config_with_api_key(&parsed, "mock-api-key");
        assert!(gemini_cfg.vocabulary.is_empty());

        // Миграция пустой список vocabulary не перезаписывает
        let migration_res = migrate_legacy_config_str(empty_toml).unwrap();
        assert_eq!(migration_res, None);
    }

    #[test]
    fn test_gemini_vocabulary_legacy_custom_vocabulary_migration_preserves_effective_set_and_order()
    {
        let legacy_toml = r#"
# Пользовательские добавления к словарю (custom additions).
# Статические defaults проекта (Визор, Мастер, Разраб, Prompt Desk, Codex, Agy, Rusty, Cargo, systemd, Wayland, GNOME, project-marker) сохраняются автоматически.
[transcription]
mode = "SMART"
custom_vocabulary = [
    "  CustomTerm  ",
    "",
    "   ",
    "\t\n",
    "Визор",       # дубликат статического default
    "  project-marker  ", # дубликат статического default с пробелами
    "CustomTerm",  # дубликат пользовательского addition
    "  AnotherTerm  ",
    "AnotherTerm", # повтор
]
"#;
        let migrated_opt = migrate_legacy_config_str(legacy_toml).unwrap();
        assert!(migrated_opt.is_some());
        let migrated = migrated_opt.unwrap();

        // Должен содержать каноническое поле vocabulary и не содержать custom_vocabulary
        assert!(migrated.contains("vocabulary = ["));
        assert!(!migrated.contains("custom_vocabulary"));

        let parsed: VoiceConfig = toml::from_str(&migrated).unwrap();
        let vocab = parsed.transcription.vocabulary;

        // Первые 12 элементов — starter defaults в точном порядке
        for (idx, &expected) in STARTER_VOCABULARY.iter().enumerate() {
            assert_eq!(vocab[idx], expected);
        }

        // Далее идут дедуплицированные и оттриммированные пользовательские дополнения
        assert_eq!(vocab[STARTER_VOCABULARY.len()], "CustomTerm");
        assert_eq!(vocab[STARTER_VOCABULARY.len() + 1], "AnotherTerm");
        assert_eq!(vocab.len(), STARTER_VOCABULARY.len() + 2);
    }

    #[test]
    fn test_gemini_vocabulary_legacy_config_migration_adds_project_marker() {
        // Конфигурация до legacy_config с 11 терминами в custom_vocabulary
        let legacy_pre_migration = r#"
[transcription]
mode = "SMART"
custom_vocabulary = [
    "Визор",
    "Мастер",
    "Разраб",
    "Prompt Desk",
    "Codex",
    "Agy",
    "Rusty",
    "Cargo",
    "systemd",
    "Wayland",
    "GNOME"
]
"#;
        let migrated = migrate_legacy_config_str(legacy_pre_migration)
            .unwrap()
            .unwrap();
        let parsed: VoiceConfig = toml::from_str(&migrated).unwrap();
        assert_eq!(parsed.transcription.vocabulary.len(), 12);
        assert_eq!(parsed.transcription.vocabulary, default_vocabulary());
        assert!(parsed
            .transcription
            .vocabulary
            .contains(&"project-marker".to_string()));
        assert_eq!(parsed.transcription.vocabulary[11], "project-marker");
    }

    #[test]
    fn test_gemini_vocabulary_migration_is_idempotent() {
        let legacy_toml = r#"
[transcription]
mode = "SMART"
custom_vocabulary = ["CustomTerm"]
"#;
        let step1 = migrate_legacy_config_str(legacy_toml)
            .unwrap()
            .expect("first migration");
        let step2 = migrate_legacy_config_str(&step1).unwrap();
        assert_eq!(step2, None, "second migration must be no-op");
        let step3 = migrate_legacy_config_str(&step1).unwrap();
        assert_eq!(step3, None, "third migration must be no-op");
    }

    #[test]
    fn test_gemini_vocabulary_subsequent_installer_run_does_not_modify_user_owned_vocabulary() {
        use std::io::Write as _;
        use tempfile::NamedTempFile;

        let mut file = NamedTempFile::new().unwrap();
        let legacy_toml = r#"
[transcription]
mode = "SMART"
custom_vocabulary = ["UserTerm1"]
"#;
        file.write_all(legacy_toml.as_bytes()).unwrap();
        file.flush().unwrap();
        let path = file.path().to_path_buf();

        // 1-й запуск инсталлера: выполняет миграцию
        assert!(migrate_config_file(&path).unwrap());

        // Пользователь редактирует vocabulary: удаляет "Визор" и добавляет "NewUserTerm"
        let content = std::fs::read_to_string(&path).unwrap();
        let mut config: VoiceConfig = toml::from_str(&content).unwrap();
        config.transcription.vocabulary.retain(|t| t != "Визор");
        config
            .transcription
            .vocabulary
            .push("NewUserTerm".to_string());
        let user_edited = toml::to_string_pretty(&config).unwrap();
        std::fs::write(&path, user_edited.as_bytes()).unwrap();

        // 2-й запуск инсталлера: не изменяет user-owned vocabulary
        assert!(!migrate_config_file(&path).unwrap());
        let content_after_run2 = std::fs::read_to_string(&path).unwrap();
        let parsed_run2: VoiceConfig = toml::from_str(&content_after_run2).unwrap();
        assert!(!parsed_run2
            .transcription
            .vocabulary
            .contains(&"Визор".to_string()));
        assert!(parsed_run2
            .transcription
            .vocabulary
            .contains(&"NewUserTerm".to_string()));

        // 3-й запуск инсталлера: по-прежнему не изменяет
        assert!(!migrate_config_file(&path).unwrap());
        let content_after_run3 = std::fs::read_to_string(&path).unwrap();
        assert_eq!(content_after_run2, content_after_run3);
    }

    #[test]
    fn test_gemini_vocabulary_fresh_config_contains_full_starter_vocabulary_and_pd_cell() {
        // 1. Runtime default remains empty: no hidden built-ins are injected.
        let default_config = VoiceConfig::default();
        assert!(default_config.transcription.vocabulary.is_empty());
        assert!(default_config.effective_vocabulary().is_empty());

        // 2. config/rusty-voice-input.example.toml is the fresh-install starter.
        let example_path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../config/rusty-voice-input.example.toml"
        );
        let example_content = std::fs::read_to_string(example_path).expect("read example config");
        let example_config: VoiceConfig =
            toml::from_str(&example_content).expect("parse example config");
        assert_eq!(example_config.transcription.vocabulary.len(), 4);
        assert_eq!(
            example_config.transcription.vocabulary,
            vec!["Rusty", "Cargo", "Wayland", "GNOME"]
        );
    }

    #[test]
    fn test_gemini_vocabulary_header_contains_exact_restart_command() {
        let expected_cmd = "systemctl --user restart rusty-voice-input.service";
        assert_eq!(RESTART_SERVICE_CMD, expected_cmd);

        // В example config
        let example_path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../config/rusty-voice-input.example.toml"
        );
        let example_content = std::fs::read_to_string(example_path).expect("read example config");
        assert!(example_content.contains(expected_cmd));
        assert!(example_content.contains("Apply changes with"));

        // В результате миграции
        let legacy = "[transcription]\nmode = \"SMART\"\ncustom_vocabulary = []\n";
        let migrated = migrate_legacy_config_str(legacy).unwrap().unwrap();
        assert!(migrated.contains(expected_cmd));
        assert!(migrated.contains("читается при старте daemon"));
    }

    #[test]
    fn test_gemini_vocabulary_merge_order_dedup_and_whitespace_trimming() {
        let user_additions = vec![
            "  CustomTerm  ".to_string(),
            "".to_string(),
            "   ".to_string(),
            "\t\n".to_string(),
            "Визор".to_string(),              // дубликат статического default
            "  project-marker  ".to_string(), // дубликат статического default с пробелами
            "CustomTerm".to_string(),         // дубликат пользовательского addition
            "  AnotherTerm  ".to_string(),
            "AnotherTerm".to_string(), // повтор
        ];

        let merged = merge_custom_vocabulary(&user_additions);

        // Все статические defaults должны быть первыми в неизменном порядке
        for (idx, &expected_default) in STARTER_VOCABULARY.iter().enumerate() {
            assert_eq!(merged[idx], expected_default);
        }

        // Пользовательские additions должны идти следом без дубликатов и без пробелов
        assert_eq!(merged[STARTER_VOCABULARY.len()], "CustomTerm");
        assert_eq!(merged[STARTER_VOCABULARY.len() + 1], "AnotherTerm");
        assert_eq!(merged.len(), STARTER_VOCABULARY.len() + 2);
    }
}
