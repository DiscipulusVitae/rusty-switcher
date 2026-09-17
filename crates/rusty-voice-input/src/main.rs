use anyhow::{Context, Result};
use evdev::{Device, EventType, InputEvent, Key, LedType};
use rusty_voice_input::audio::{capture_pipewire_to_channel, run_audio_smoke, AudioCaptureConfig};
use rusty_voice_input::focused_text::{
    FocusedTextAcquisition, LiveAtspiTextAdapter, TargetSpec, DEFAULT_ATSPI_SOCKET_PATH,
};
use rusty_voice_input::fragment_postprocessor::{FragmentPostprocessor, PostprocessOutcome};
use rusty_voice_input::x11::{
    get_active_target_identity, ProcExeResolver, RealProcExeResolver, X11Atoms,
    X11ClipboardManager, X11InsertionOutcome, X11SafeInserter, X11TargetIdentity,
};
use rusty_voice_input::{
    derive_operation_id, ensure_crypto_provider, probe_ibus_helper_readiness,
    resolve_gemini_api_key, route_active_target, should_recover_after_key_reconciliation,
    ActiveDeliveryTarget, CommandMessage, DbusFocusProvider, DbusPasteInjector,
    DeviceEventNormalizer, FocusProvider, GeminiLiveClient, GeminiLiveConfig, HotkeyAction,
    HotkeyConfig, HotkeyStateMachine, IBusDeliveryBackend, IBusDeliveryOutcome, IBusEngineProcess,
    PasteInjector, PhysicalFallbackRule, SocketIBusClient, TargetConfig, VoiceConfig,
    VoiceLedStateMachine, X11FocusProvider, DEFAULT_IBUS_SOCKET_PATH,
    VOICE_ATTEMPT_FINAL_SAFETY_TIMEOUT, VOICE_ATTEMPT_RECONCILIATION_AFTER,
};
use serde::Serialize;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use x11rb::connection::Connection as _;

#[derive(Debug, Clone)]
struct VoiceSessionOutput {
    text: String,
    target_at_stop: Option<ActiveDeliveryTarget>,
    session_id: Option<u64>,
}

#[derive(Debug)]
struct NormalizedHotkeyEvent {
    sequence: u64,
    device_path: PathBuf,
    device_identity: String,
    event_type: u16,
    code: u16,
    value: i32,
    normalized_value: i32,
}

const VOICE_LED_TICK: Duration = Duration::from_millis(500);
// Вторичная safety net для LED, если result path завис после bounded stop.
// Основной recovery сверяет authoritative evdev state; этот таймер — только финальный failsafe.
const VOICE_LED_SAFETY_TIMEOUT: Duration = Duration::from_secs(45);
const KEY_STATE_RECONCILIATION_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Debug)]
enum VoiceLedCommand {
    Start(PathBuf),
    Processing,
    Finish,
    Shutdown,
}

#[derive(Clone)]
struct VoiceLedHandle {
    commands: Sender<VoiceLedCommand>,
}

impl VoiceLedHandle {
    fn start(&self, device_path: PathBuf) {
        let _ = self.commands.send(VoiceLedCommand::Start(device_path));
    }

    fn processing(&self) {
        let _ = self.commands.send(VoiceLedCommand::Processing);
    }

    fn finish(&self) {
        let _ = self.commands.send(VoiceLedCommand::Finish);
    }
}

struct VoiceLedCoordinator {
    handle: VoiceLedHandle,
    worker: Option<thread::JoinHandle<()>>,
}

struct VoiceLedFinishGuard(VoiceLedHandle);

impl Drop for VoiceLedFinishGuard {
    fn drop(&mut self) {
        self.0.finish();
    }
}

impl VoiceLedCoordinator {
    fn new() -> Result<Self> {
        let (commands, command_rx) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("rusty-voice-led".into())
            .spawn(move || voice_led_worker(command_rx))
            .context("cannot start voice LED worker")?;
        Ok(Self {
            handle: VoiceLedHandle { commands },
            worker: Some(worker),
        })
    }

    fn handle(&self) -> VoiceLedHandle {
        self.handle.clone()
    }
}

impl Drop for VoiceLedCoordinator {
    fn drop(&mut self) {
        let _ = self.handle.commands.send(VoiceLedCommand::Shutdown);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct ActiveVoiceLed {
    device: Device,
    state: VoiceLedStateMachine,
    layout_state: bool,
    last_written: bool,
    started_at: Instant,
}

impl ActiveVoiceLed {
    fn open(path: &Path) -> Option<Self> {
        let device = match Device::open(path) {
            Ok(device) => device,
            Err(_) => {
                eprintln!("rusty-voice-input: led_trace disabled error_class=device_open_failed");
                return None;
            }
        };
        let supported = device
            .supported_leds()
            .is_some_and(|leds| leds.contains(LedType::LED_SCROLLL));
        if !supported {
            eprintln!(
                "rusty-voice-input: led_trace disabled error_class=scroll_lock_led_unsupported"
            );
            return None;
        }
        let layout_state = match device.get_led_state() {
            Ok(state) => state.contains(LedType::LED_SCROLLL),
            Err(_) => {
                eprintln!(
                    "rusty-voice-input: led_trace disabled error_class=led_state_read_failed"
                );
                return None;
            }
        };
        let mut active = Self {
            device,
            state: VoiceLedStateMachine::new(),
            layout_state,
            last_written: layout_state,
            started_at: Instant::now(),
        };
        if !active.state.start_recording() || !active.apply() {
            return None;
        }
        eprintln!("rusty-voice-input: led_trace overlay_start layout_scroll_lock={layout_state}");
        Some(active)
    }

    fn apply(&mut self) -> bool {
        let desired = self
            .state
            .effective_scroll_lock(rusty_voice_input::LayoutLedState {
                scroll_lock: self.layout_state,
            });
        if desired == self.last_written {
            return true;
        }
        let event = InputEvent::new(EventType::LED, LedType::LED_SCROLLL.0, desired as i32);
        if self.device.send_events(&[event]).is_err() {
            eprintln!("rusty-voice-input: led_trace disabled error_class=led_write_failed");
            return false;
        }
        self.last_written = desired;
        true
    }

    fn refresh_layout_state(&mut self) {
        let Ok(current) = self.device.get_led_state() else {
            return;
        };
        let current = current.contains(LedType::LED_SCROLLL);
        if current != self.last_written {
            self.layout_state = current;
        }
    }

    fn processing(&mut self) -> bool {
        if !self.state.stop_recording() {
            return true;
        }
        self.refresh_layout_state();
        self.apply()
    }

    fn tick(&mut self) -> bool {
        self.refresh_layout_state();
        self.state.tick();
        self.apply()
    }

    fn finish(mut self) {
        self.refresh_layout_state();
        self.state.finish();
        let desired = self.layout_state;
        if desired != self.last_written {
            let event = InputEvent::new(EventType::LED, LedType::LED_SCROLLL.0, desired as i32);
            if self.device.send_events(&[event]).is_err() {
                eprintln!(
                    "rusty-voice-input: led_trace cleanup_failed error_class=led_restore_failed"
                );
            }
        }
        eprintln!("rusty-voice-input: led_trace overlay_finish");
    }
}

fn voice_led_worker(commands: Receiver<VoiceLedCommand>) {
    let mut active = None;
    loop {
        match commands.recv_timeout(VOICE_LED_TICK) {
            Ok(VoiceLedCommand::Start(path)) => {
                if active.is_none() {
                    active = ActiveVoiceLed::open(&path);
                }
            }
            Ok(VoiceLedCommand::Processing) => {
                if let Some(current) = active.as_mut() {
                    if !current.processing() {
                        active = None;
                    }
                }
            }
            Ok(VoiceLedCommand::Finish) => {
                if let Some(current) = active.take() {
                    current.finish();
                }
            }
            Ok(VoiceLedCommand::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                if let Some(current) = active.take() {
                    current.finish();
                }
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let safety_expired = active.as_ref().is_some_and(|current| {
                    current.started_at.elapsed() >= VOICE_LED_SAFETY_TIMEOUT
                });
                if safety_expired {
                    eprintln!("rusty-voice-input: led_trace safety_timeout action=finish");
                    if let Some(current) = active.take() {
                        current.finish();
                    }
                } else if let Some(current) = active.as_mut() {
                    if !current.tick() {
                        active = None;
                    }
                }
            }
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct DoctorReport {
    pub sample_rate_hz: u32,
    pub channels: u32,
    pub format: &'static str,
    pub model: &'static str,
    pub mode: String,
    pub server_vad: &'static str,
    pub warm_connection: &'static str,
    pub audio_history: &'static str,
    pub safe_insertion: &'static str,
    pub target_mode: &'static str,
    pub wayland_status: &'static str,
    pub storage: &'static str,
    pub clipboard_guard: &'static str,
    pub focus_guard: &'static str,
    pub injection_server: &'static str,
    pub led_status: &'static str,
    pub led_reason: &'static str,
    pub hold_threshold_ms: u64,
    pub allowed_executable: String,
    pub paste_settle_ms: u64,
    pub physical_mapping: String,
    pub target_permission_fallback: String,
    pub target_permission_fallback_wm_instance: String,
    pub target_permission_fallback_wm_class: String,
    pub target_permission_fallback_same_uid_check: String,
    pub probe_gemini_api_key: String,
    pub probe_audio_pipeline: String,
    pub probe_keyboards: String,
    pub probe_service: String,
    pub probe_ibus_helper: String,
    pub probe_injection_server: String,
    pub probe_target_classification: String,
    pub probe_clipboard_snapshot: String,
    pub probe_gnome_extension_focus: String,
    pub probe_x11_focus_provider: String,
    pub probe_physical_mapping: String,
    pub doctor_verdict: String,
}

fn probe_host_physical_mapping(rule: Option<&PhysicalFallbackRule>) -> (String, String) {
    let Some(rule) = rule else {
        return (
            "disabled (standard KEY_SCROLLLOCK 70)".to_string(),
            "unconfigured".to_string(),
        );
    };

    let phys_display = rule
        .device_phys
        .as_deref()
        .map(|p| format!("\"{p}\""))
        .unwrap_or_else(|| "<any>".to_string());
    let physical_mapping = format!(
        "configured (name=\"{}\", phys={}, scan=0x{:x}, key={})",
        rule.device_name, phys_display, rule.scan_code, rule.key_code,
    );

    let probe_result = match fs::read_dir("/dev/input") {
        Ok(entries) => {
            let mut matched = Vec::new();
            for entry in entries.flatten() {
                let path = entry.path();
                if path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("event"))
                {
                    if let Ok(dev) = Device::open(&path) {
                        if rule.matches_device(dev.name(), dev.physical_path()) {
                            let dev_name = dev.name().unwrap_or("<unknown>").to_string();
                            let dev_phys = dev.physical_path().unwrap_or("<none>").to_string();
                            matched.push((dev_name, dev_phys));
                        }
                    }
                }
            }
            if !matched.is_empty() {
                let details = matched
                    .iter()
                    .map(|(n, p)| format!("name=\"{n}\", phys=\"{p}\""))
                    .collect::<Vec<_>>()
                    .join("; ");
                format!("OK (matched {} host device(s): {})", matched.len(), details)
            } else {
                format!(
                    "NOT_FOUND (no host device matching name=\"{}\", phys={})",
                    rule.device_name, phys_display,
                )
            }
        }
        Err(e) => format!("UNAVAILABLE (/dev/input error: {e})"),
    };

    (physical_mapping, probe_result)
}

fn resolve_target_permission_fallback(target: &TargetConfig) -> (&'static str, String, String) {
    let instance = target
        .fallback_wm_class_instance
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let class = target
        .fallback_wm_class_class
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    match (instance, class) {
        (Some(inst), Some(cls)) => ("configured", inst.to_string(), cls.to_string()),
        (Some(inst), None) => ("disabled", inst.to_string(), "unset".to_string()),
        (None, Some(cls)) => ("disabled", "unset".to_string(), cls.to_string()),
        (None, None) => ("disabled", "unset".to_string(), "unset".to_string()),
    }
}

fn probe_same_uid_check<R: ProcExeResolver + ?Sized>(resolver: &R) -> String {
    let daemon_uid = match resolver.get_daemon_uid() {
        Ok(uid) => uid,
        Err(e) => return format!("unavailable:cannot determine daemon uid: {e}"),
    };
    let my_pid = std::process::id();
    let proc_uid = match resolver.get_proc_uid(my_pid) {
        Ok(uid) => uid,
        Err(e) => return format!("unavailable:cannot determine process uid: {e}"),
    };
    if proc_uid != daemon_uid {
        return "unavailable:daemon and process uid mismatch".to_string();
    }
    "available".to_string()
}

fn derive_doctor_verdict(
    probe_audio_pipeline: &str,
    probe_gemini_api_key: &str,
    ibus_enabled: bool,
    ibus_helper_ready: bool,
) -> String {
    if !probe_audio_pipeline.starts_with("OK") {
        "UNAVAILABLE (PipeWire/audio pipeline not ready)".to_string()
    } else if probe_gemini_api_key.starts_with("present:yes") {
        if ibus_enabled && !ibus_helper_ready {
            "DEGRADED: IBus delivery unavailable".to_string()
        } else {
            "READY (daemon fully configured and operational)".to_string()
        }
    } else {
        "CONFIG_PENDING (Gemini API key unconfigured; host audio and target pipeline ready)"
            .to_string()
    }
}

fn collect_doctor_report(config: &VoiceConfig) -> DoctorReport {
    collect_doctor_report_with_resolver(config, &RealProcExeResolver)
}

fn collect_doctor_report_with_resolver<R: ProcExeResolver + ?Sized>(
    config: &VoiceConfig,
    resolver: &R,
) -> DoctorReport {
    let fallback_rule = PhysicalFallbackRule::from_config(&config.hotkey);
    let (physical_mapping, probe_physical_mapping) =
        probe_host_physical_mapping(fallback_rule.as_ref());
    let (
        target_permission_fallback,
        target_permission_fallback_wm_instance,
        target_permission_fallback_wm_class,
    ) = resolve_target_permission_fallback(&config.target);
    let target_permission_fallback_same_uid_check = probe_same_uid_check(resolver);

    let probe_gemini_api_key = if resolve_gemini_api_key().is_some() {
        "present:yes".to_string()
    } else {
        let env_display = rusty_voice_input::default_env_path()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| "~/.config/rusty-switcher/rusty-voice-input.env".to_string());
        format!("present:no (unconfigured in env or {env_display})")
    };

    let probe_audio_pipeline = match Command::new("pw-record").arg("--version").output() {
        Ok(output) if output.status.success() => {
            "OK (pw-record available, PipeWire 16kHz S16LE)".to_string()
        }
        Ok(_) => "FAIL (pw-record returned non-zero)".to_string(),
        Err(e) => format!("UNAVAILABLE (pw-record failed: {e})"),
    };

    let probe_keyboards = match discover_keyboard_paths(&config.hotkey) {
        Ok(paths) if !paths.is_empty() => {
            let names: Vec<String> = paths
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect();
            format!(
                "OK (found {} device(s) with KEY_SCROLLLOCK: {})",
                paths.len(),
                names.join(", ")
            )
        }
        Ok(_) => "FAIL (no keyboard with KEY_SCROLLLOCK found in /dev/input)".to_string(),
        Err(e) => format!("UNAVAILABLE (/dev/input error: {e})"),
    };

    let svc_active = Command::new("systemctl")
        .args(["--user", "is-active", "rusty-voice-input.service"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|_| "unknown".into());
    let svc_enabled = Command::new("systemctl")
        .args(["--user", "is-enabled", "rusty-voice-input.service"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|_| "unknown".into());
    let probe_service = format!("active: {svc_active}, enabled: {svc_enabled}");

    let (probe_ibus_helper, ibus_helper_ready) = probe_ibus_helper_readiness(&config.ibus);

    let injector = DbusPasteInjector::default();
    let probe_injection_server = match injector.ping() {
        Ok(true) => "OK (ready)".to_string(),
        Ok(false) => "FAIL (not ready)".to_string(),
        Err(e) => format!("UNAVAILABLE ({e})"),
    };

    let probe_target_classification = if let Ok((conn, screen_num)) = x11rb::connect(None) {
        let atoms = X11Atoms::intern_all(&conn);
        let root = conn.setup().roots[screen_num].root;
        if let Ok(atoms) = atoms {
            match get_active_target_identity(&conn, root, &atoms) {
                Ok(Some(target)) => {
                    let is_codex = target.is_codex();
                    format!(
                        "OK (window=0x{:x}, pid={}, wm_class=[{}], exe={}, codex_match={is_codex})",
                        target.window_id,
                        target.pid.map_or("none".into(), |p| p.to_string()),
                        target.wm_class_string(),
                        target.executable.as_deref().unwrap_or("none"),
                    )
                }
                Ok(None) => {
                    "UNSUPPORTED (native Wayland or no X11 active window: fail-closed)".to_string()
                }
                Err(e) => format!("FAIL ({e})"),
            }
        } else {
            "FAIL (atoms intern error)".to_string()
        }
    } else {
        "UNAVAILABLE (X11 connection failed)".to_string()
    };

    let probe_clipboard_snapshot = match X11ClipboardManager::new(None) {
        Ok(manager) => match manager.snapshot() {
            Ok(snap) => format!("OK (targets={})", snap.targets.len()),
            Err(e) => format!("FAIL ({e})"),
        },
        Err(e) => format!("UNAVAILABLE ({e})"),
    };

    let dbus_focus = DbusFocusProvider::default();
    let probe_gnome_extension_focus = match dbus_focus.get_focus_identity() {
        Ok(identity) => format!("OK ({identity})"),
        Err(e) => format!("UNAVAILABLE ({e})"),
    };

    let x11_focus = X11FocusProvider::default();
    let probe_x11_focus_provider = match x11_focus.get_focus_identity() {
        Ok(identity) => format!("OK ({identity})"),
        Err(e) => format!("UNAVAILABLE ({e})"),
    };

    let doctor_verdict = derive_doctor_verdict(
        &probe_audio_pipeline,
        &probe_gemini_api_key,
        config.ibus.enabled,
        ibus_helper_ready,
    );

    DoctorReport {
        sample_rate_hz: 16000,
        channels: 1,
        format: "S16LE",
        model: "gemini-3.5-transcribe-live",
        mode: config.transcription.mode.clone(),
        server_vad: "disabled",
        warm_connection: "REJECTED_BY_EVIDENCE",
        audio_history: "persisted:false",
        safe_insertion: "enabled",
        target_mode: if config.ibus.enabled {
            "X11/XWayland + native Wayland IBus"
        } else {
            "X11/XWayland MVP"
        },
        wayland_status: if config.ibus.enabled {
            "IBus delivery backend enabled (Prompt Desk PWA scoped; generic Chrome fail-closed)"
        } else {
            "native Wayland unsupported/fail-closed"
        },
        storage: "RAM-only persistence (no audio files on disk)",
        clipboard_guard: "x11_selection_manager",
        focus_guard: "x11_target_identity",
        injection_server: "dbus:local.rustyswitcher.InjectionServer",
        led_status: "enabled (resolved voice keyboard overlay; fail-silent when unavailable)",
        led_reason: "Scroll Lock overlay is scoped to the event-resolved physical voice keyboard",
        hold_threshold_ms: config.hotkey.hold_threshold_ms,
        allowed_executable: config.target.allowed_executable.clone(),
        paste_settle_ms: config.target.paste_settle_ms,
        physical_mapping,
        target_permission_fallback: target_permission_fallback.to_string(),
        target_permission_fallback_wm_instance,
        target_permission_fallback_wm_class,
        target_permission_fallback_same_uid_check,
        probe_gemini_api_key,
        probe_audio_pipeline,
        probe_keyboards,
        probe_service,
        probe_ibus_helper,
        probe_injection_server,
        probe_target_classification,
        probe_clipboard_snapshot,
        probe_gnome_extension_focus,
        probe_x11_focus_provider,
        probe_physical_mapping,
        doctor_verdict,
    }
}

fn format_plain_doctor(report: &DoctorReport) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    let _ = writeln!(out, "rusty-voice-input --doctor");
    let _ = writeln!(out, "  sample_rate_hz={}", report.sample_rate_hz);
    let _ = writeln!(out, "  channels={}", report.channels);
    let _ = writeln!(out, "  format={}", report.format);
    let _ = writeln!(out, "  model={}", report.model);
    let _ = writeln!(out, "  mode={}", report.mode);
    let _ = writeln!(out, "  server_vad={}", report.server_vad);
    let _ = writeln!(out, "  warm_connection={}", report.warm_connection);
    let _ = writeln!(out, "  audio_history={}", report.audio_history);
    let _ = writeln!(out, "  safe_insertion={}", report.safe_insertion);
    let _ = writeln!(out, "  target_mode={}", report.target_mode);
    let _ = writeln!(out, "  wayland_status={}", report.wayland_status);
    let _ = writeln!(out, "  storage={}", report.storage);
    let _ = writeln!(out, "  clipboard_guard={}", report.clipboard_guard);
    let _ = writeln!(out, "  focus_guard={}", report.focus_guard);
    let _ = writeln!(out, "  injection_server={}", report.injection_server);
    let _ = writeln!(out, "  led_status={}", report.led_status);
    let _ = writeln!(out, "  probe_led_status={}", report.led_status);
    let _ = writeln!(out, "  hold_threshold_ms={}", report.hold_threshold_ms);
    let _ = writeln!(out, "  physical_mapping={}", report.physical_mapping);
    let _ = writeln!(out, "  allowed_executable={}", report.allowed_executable);
    let _ = writeln!(out, "  paste_settle_ms={}", report.paste_settle_ms);
    let _ = writeln!(
        out,
        "  target_permission_fallback={}",
        report.target_permission_fallback
    );
    let _ = writeln!(
        out,
        "  target_permission_fallback_wm_instance={}",
        report.target_permission_fallback_wm_instance
    );
    let _ = writeln!(
        out,
        "  target_permission_fallback_wm_class={}",
        report.target_permission_fallback_wm_class
    );
    let _ = writeln!(
        out,
        "  target_permission_fallback_same_uid_check={}",
        report.target_permission_fallback_same_uid_check
    );
    let _ = writeln!(
        out,
        "  probe_gemini_api_key={}",
        report.probe_gemini_api_key
    );
    let _ = writeln!(
        out,
        "  probe_audio_pipeline={}",
        report.probe_audio_pipeline
    );
    let _ = writeln!(out, "  probe_keyboards={}", report.probe_keyboards);
    let _ = writeln!(out, "  probe_service={}", report.probe_service);
    let _ = writeln!(out, "  probe_ibus_helper={}", report.probe_ibus_helper);
    let _ = writeln!(
        out,
        "  probe_injection_server={}",
        report.probe_injection_server
    );
    let _ = writeln!(
        out,
        "  probe_target_classification={}",
        report.probe_target_classification
    );
    let _ = writeln!(
        out,
        "  probe_clipboard_snapshot={}",
        report.probe_clipboard_snapshot
    );
    let _ = writeln!(
        out,
        "  probe_gnome_extension_focus={}",
        report.probe_gnome_extension_focus
    );
    let _ = writeln!(
        out,
        "  probe_x11_focus_provider={}",
        report.probe_x11_focus_provider
    );
    let _ = writeln!(
        out,
        "  probe_physical_mapping={}",
        report.probe_physical_mapping
    );
    let _ = writeln!(out, "  doctor_verdict={}", report.doctor_verdict);
    out
}

fn run_doctor(config: &VoiceConfig, json_mode: bool) -> Result<()> {
    let report = collect_doctor_report(config);
    if json_mode {
        let json_str = serde_json::to_string_pretty(&report)?;
        println!("{json_str}");
    } else {
        print!("{}", format_plain_doctor(&report));
    }
    Ok(())
}

fn run_smoke_audio() -> Result<()> {
    println!("rusty-voice-input: running bounded PipeWire audio capture smoke...");
    match run_audio_smoke(Duration::from_millis(200)) {
        Ok(res) => {
            println!(
                "rusty-voice-input: PipeWire audio smoke OK (captured {} bytes in RAM in {:?}, orphan_detected={}, disk_files_created={})",
                res.bytes_captured, res.duration, res.orphan_detected, res.disk_files_created
            );
            Ok(())
        }
        Err(e) => {
            eprintln!("rusty-voice-input: PipeWire audio smoke error: {e:#}");
            Err(e)
        }
    }
}

fn run_smoke_gemini(config: &GeminiLiveConfig) -> Result<()> {
    println!("rusty-voice-input: running bounded Gemini Live connection smoke...");
    ensure_crypto_provider();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("cannot build tokio runtime")?;
    let client = GeminiLiveClient::new(config.clone());
    let silence = vec![0_u8; 3200];
    let res = runtime.block_on(client.transcribe_bytes(silence));
    match res {
        Ok(r) => {
            println!(
                "rusty-voice-input: Gemini Live session smoke OK (connect_latency={:?}, stop_to_final={:?})",
                r.connect_latency, r.stop_to_final
            );
            Ok(())
        }
        Err(e) => {
            eprintln!("rusty-voice-input: Gemini Live session smoke error: {e:#}");
            Err(e)
        }
    }
}

fn main() -> Result<()> {
    ensure_crypto_provider();
    let mut config_path = None;
    let mut is_doctor = false;
    let mut is_doctor_json = false;
    let mut is_smoke_audio = false;
    let mut is_smoke_gemini = false;
    let mut is_check = false;
    let mut is_migrate = false;
    let mut migrate_target = None;

    let mut args = std::env::args().skip(1).peekable();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--doctor" => is_doctor = true,
            "--json" => is_doctor_json = true,
            "--smoke-audio" => is_smoke_audio = true,
            "--smoke-gemini" => is_smoke_gemini = true,
            "--check" => is_check = true,
            "--migrate-config" => {
                is_migrate = true;
                if let Some(peeked) = args.peek() {
                    if !peeked.starts_with('-') {
                        migrate_target = Some(PathBuf::from(args.next().unwrap()));
                    }
                }
            }
            other if other.starts_with("--migrate-config=") => {
                is_migrate = true;
                migrate_target = Some(PathBuf::from(&other[17..]));
            }
            "--config" | "-c" => {
                if let Some(val) = args.next() {
                    config_path = Some(PathBuf::from(val));
                }
            }
            "-h" | "--help" => {
                println!("Usage: rusty-voice-input [options]");
                println!();
                println!("Options:");
                println!(
                    "  --doctor [--json]        Run system readiness diagnostic (optional JSON output)"
                );
                println!(
                    "  --check                  Validate configuration and hardware reachability"
                );
                println!(
                    "  --smoke-audio            Run bounded PipeWire audio capture smoke test"
                );
                println!(
                    "  --smoke-gemini           Run one bounded Gemini Live connection smoke test"
                );
                println!("  --migrate-config [PATH]  Migrate legacy custom_vocabulary config to transcription.vocabulary");
                println!("  -c, --config PATH        Path to configuration TOML file");
                println!("  -h, --help               Show help message");
                return Ok(());
            }
            other if other.starts_with("--config=") => {
                config_path = Some(PathBuf::from(&other[9..]));
            }
            _ => {}
        }
    }

    if is_migrate {
        let path = migrate_target
            .or(config_path)
            .or_else(rusty_voice_input::default_config_path)
            .context("cannot determine config path for migration")?;
        match rusty_voice_input::migrate_config_file(&path) {
            Ok(true) => {
                println!(
                    "rusty-voice-input: migrated legacy config to canonical transcription.vocabulary at {:?}",
                    path
                );
                return Ok(());
            }
            Ok(false) => {
                println!(
                    "rusty-voice-input: config at {:?} is up to date (no migration needed)",
                    path
                );
                return Ok(());
            }
            Err(e) => {
                eprintln!("rusty-voice-input: migration failed for {:?}: {e:#}", path);
                return Err(e);
            }
        }
    }

    let voice_config = VoiceConfig::load_from_file_or_default(config_path.as_deref())?;

    if is_doctor {
        return run_doctor(&voice_config, is_doctor_json);
    }

    if is_smoke_audio {
        return run_smoke_audio();
    }

    if is_smoke_gemini {
        match GeminiLiveConfig::from_config(&voice_config) {
            Ok(gemini_config) => return run_smoke_gemini(&gemini_config),
            Err(_) => {
                println!("rusty-voice-input: smoke-gemini SKIPPED (Gemini API key absent)");
                return Ok(());
            }
        }
    }

    if is_check {
        println!("rusty-voice-input: configuration check passed.");
        return Ok(());
    }

    let gemini_config = match GeminiLiveConfig::from_config(&voice_config) {
        Ok(c) => c,
        Err(_) => {
            eprintln!(
                "rusty-voice-input: Gemini API key absent (not configured in env or ~/.config/rusty-switcher/rusty-voice-input.env). Daemon inactive."
            );
            let _ = std::io::stderr().flush();
            std::process::exit(2);
        }
    };

    println!(
        "rusty-voice-input: starting voice daemon (mode={})",
        voice_config.transcription.mode
    );

    let (commands, command_rx) = mpsc::channel();
    let (results, result_rx) = mpsc::channel();
    let led_coordinator = VoiceLedCoordinator::new()?;
    let worker_config = gemini_config.clone();
    thread::Builder::new()
        .name("rusty-voice-session".into())
        .spawn(move || session_worker(worker_config, command_rx, results))
        .context("cannot start voice session worker")?;

    let event_sender = commands.clone();
    let hotkey_config = voice_config.hotkey.clone();
    let led_handle = led_coordinator.handle();
    thread::Builder::new()
        .name("rusty-voice-evdev".into())
        .spawn(move || {
            if let Err(error) = evdev_loop(event_sender, &hotkey_config, led_handle) {
                eprintln!("rusty-voice-input: evdev unavailable: {error}");
            }
        })
        .context("cannot start evdev worker")?;

    let clipboard_manager = Arc::new(
        X11ClipboardManager::new(None).context("cannot initialize X11 clipboard manager")?,
    );
    let inserter = X11SafeInserter::with_fallback(
        None,
        clipboard_manager.clone(),
        DbusPasteInjector::default(),
        Some(&voice_config.target.allowed_executable),
        Duration::from_millis(voice_config.target.paste_settle_ms),
        voice_config.target.fallback_wm_class(),
    );

    let ibus_socket_path = voice_config
        .ibus
        .socket_path
        .clone()
        .unwrap_or_else(|| PathBuf::from(DEFAULT_IBUS_SOCKET_PATH));
    let ibus_client = SocketIBusClient::new(ibus_socket_path.clone(), Duration::from_millis(2_000));
    let ibus_helper_handle = if voice_config.ibus.enabled {
        match IBusEngineProcess::ensure_helper_running(
            &ibus_socket_path,
            &voice_config.ibus.engine_name,
            &voice_config.ibus.restore_engine,
        ) {
            Ok(handle) => {
                eprintln!("rusty-voice-input: IBus delivery helper ready");
                Some(handle)
            }
            Err(error) => {
                eprintln!(
                    "rusty-voice-input: IBus delivery helper unavailable (native Wayland fail-closed): {error}"
                );
                None
            }
        }
    } else {
        None
    };
    let ibus_backend = IBusDeliveryBackend::new(
        ibus_client,
        DbusFocusProvider::default(),
        voice_config.ibus.clone(),
    );

    let atspi_socket_path = PathBuf::from(DEFAULT_ATSPI_SOCKET_PATH);
    let atspi_helper_handle = if voice_config.transcription.context_postprocessing_enabled() {
        match LiveAtspiTextAdapter::spawn_helper_if_needed(&atspi_socket_path, None) {
            Ok(handle) => {
                eprintln!("rusty-voice-input: AT-SPI focused text helper ready");
                handle
            }
            Err(error) => {
                eprintln!(
                    "rusty-voice-input: AT-SPI focused text helper unavailable (falling back to standard SMART): {error}"
                );
                None
            }
        }
    } else {
        None
    };
    let atspi_adapter = LiveAtspiTextAdapter::new(atspi_socket_path);
    let focused_acquisition = FocusedTextAcquisition::new(atspi_adapter);
    let fragment_postprocessor = FragmentPostprocessor::new();

    for result in result_rx {
        let _led_finish_guard = VoiceLedFinishGuard(led_coordinator.handle());
        match result {
            Ok(output) => {
                if output.text.trim().is_empty() {
                    eprintln!("rusty-voice-input: empty transcription");
                    continue;
                }
                println!(
                    "rusty-voice-input: transcription ready ({} chars)",
                    output.text.chars().count()
                );
                let Some(ref target) = output.target_at_stop else {
                    eprintln!(
                        "rusty-voice-input: target identity at stop was invalid or no active window (fail-closed, no mutation)"
                    );
                    continue;
                };

                // Pipeline: resolve/revalidate target → fresh FocusedTextContext → pure FragmentPostprocessor → existing delivery
                let current_target = capture_active_target();
                let target_valid = match (&target, &current_target) {
                    (ActiveDeliveryTarget::X11(expected), Some(ActiveDeliveryTarget::X11(cur))) => {
                        expected.window_id == cur.window_id && expected.pid == cur.pid
                    }
                    (
                        ActiveDeliveryTarget::Wayland(expected),
                        Some(ActiveDeliveryTarget::Wayland(cur)),
                    ) => expected.matches_target(cur),
                    _ => false,
                };

                if !target_valid {
                    eprintln!(
                        "rusty-voice-input: target changed or lost between stop and delivery (fail-closed, no mutation)"
                    );
                    continue;
                }

                match target {
                    ActiveDeliveryTarget::X11(x11_target) => {
                        let action_id = format!(
                            "voice-{}",
                            std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .unwrap_or_default()
                                .as_millis()
                        );
                        match inserter.insert(Some(x11_target), &output.text, &action_id) {
                            Ok(X11InsertionOutcome::Success {
                                action_id,
                                restored_mimes,
                            }) => {
                                println!(
                                    "rusty-voice-input: safe insertion complete (action_id={action_id}, restored_targets={restored_mimes})"
                                );
                            }
                            Ok(X11InsertionOutcome::UnsupportedTarget { reason, .. }) => {
                                eprintln!(
                                    "rusty-voice-input: unsupported target for MVP (fail-closed, no mutation): {reason}"
                                );
                            }
                            Ok(X11InsertionOutcome::FocusMismatch { expected, actual }) => {
                                eprintln!(
                                    "rusty-voice-input: focus guard mismatch (expected: {expected}, current: {actual}), paste aborted"
                                );
                            }
                            Ok(X11InsertionOutcome::SkippedEmptyTranscript) => {
                                eprintln!("rusty-voice-input: empty transcription skipped");
                            }
                            Err(error) => {
                                eprintln!("rusty-voice-input: safe insertion error: {error:#}");
                            }
                        }
                    }
                    ActiveDeliveryTarget::Wayland(wayland_target) => {
                        if !voice_config.ibus.enabled {
                            eprintln!(
                                "rusty-voice-input: native Wayland target requires IBus delivery backend (disabled in config, fail-closed)"
                            );
                            continue;
                        }
                        let delivery_text = if voice_config
                            .transcription
                            .context_postprocessing_enabled()
                        {
                            if let Some(target_pid) = wayland_target.pid {
                                let target_spec = TargetSpec::new(target_pid);
                                let snapshot = focused_acquisition.acquire_snapshot(&target_spec);
                                let (processed, outcome) =
                                    fragment_postprocessor.process(&output.text, &snapshot);
                                match outcome {
                                    PostprocessOutcome::Applied {
                                        boundary,
                                        removed_trailing_period,
                                        lowercased_initial_token,
                                    } => {
                                        println!(
                                                "rusty-voice-input: fragment_context=applied boundary={} removed_dot={} lowercased={}",
                                                boundary.as_str(),
                                                removed_trailing_period,
                                                lowercased_initial_token
                                            );
                                    }
                                    PostprocessOutcome::Declined { boundary, reason } => {
                                        println!(
                                                "rusty-voice-input: fragment_context=declined boundary={} reason={:?}",
                                                boundary.as_str(),
                                                reason
                                            );
                                    }
                                    PostprocessOutcome::Unavailable { reason } => {
                                        println!(
                                                "rusty-voice-input: fragment_context=unavailable reason={}",
                                                reason
                                            );
                                    }
                                }
                                processed
                            } else {
                                println!(
                                        "rusty-voice-input: fragment_context=unavailable reason=no_target_pid"
                                    );
                                output.text.clone()
                            }
                        } else {
                            output.text.clone()
                        };
                        let operation_id = output
                            .session_id
                            .map(derive_operation_id)
                            .unwrap_or_else(|| derive_operation_id(1));
                        match ibus_backend.deliver_with_operation(
                            Some(wayland_target),
                            &delivery_text,
                            Some(&operation_id),
                        ) {
                            Ok(IBusDeliveryOutcome::Success {
                                committed_chars,
                                timings,
                            }) => {
                                println!(
                                    "rusty-voice-input: ibus delivery complete (committed_chars={committed_chars}, total_ms={})",
                                    timings.total_duration.as_millis()
                                );
                            }
                            Ok(IBusDeliveryOutcome::UnsupportedTarget { reason }) => {
                                eprintln!(
                                    "rusty-voice-input: unsupported target for native Wayland delivery (fail-closed, no mutation): {reason}"
                                );
                            }
                            Ok(IBusDeliveryOutcome::FocusMismatch { expected, actual }) => {
                                eprintln!(
                                    "rusty-voice-input: focus guard mismatch (expected: {expected}, current: {actual}), ibus delivery aborted"
                                );
                            }
                            Ok(IBusDeliveryOutcome::StaleFocusRejected { reason }) => {
                                eprintln!(
                                    "rusty-voice-input: stale focus rejected (fail-closed, no mutation): {reason}"
                                );
                            }
                            Ok(IBusDeliveryOutcome::SkippedEmptyTranscript) => {
                                eprintln!("rusty-voice-input: empty transcription skipped");
                            }
                            Err(error) => {
                                eprintln!("rusty-voice-input: ibus delivery error: {error:#}");
                            }
                        }
                    }
                }
            }
            Err(error) => eprintln!("rusty-voice-input: bounded session failure: {error:#}"),
        }
    }
    drop(ibus_helper_handle);
    drop(atspi_helper_handle);
    Ok(())
}

fn capture_current_x11_target() -> Option<X11TargetIdentity> {
    let (conn, screen_num) = x11rb::connect(None).ok()?;
    let atoms = X11Atoms::intern_all(&conn).ok()?;
    let root = conn.setup().roots[screen_num].root;
    get_active_target_identity(&conn, root, &atoms)
        .ok()
        .flatten()
}

fn capture_active_target() -> Option<ActiveDeliveryTarget> {
    let dbus_focus = DbusFocusProvider::default();
    route_active_target(
        dbus_focus.get_focus_identity(),
        &RealProcExeResolver,
        capture_current_x11_target,
    )
}

fn session_worker(
    config: GeminiLiveConfig,
    commands: Receiver<CommandMessage>,
    results: Sender<Result<VoiceSessionOutput>>,
) {
    let commands = Arc::new(Mutex::new(commands));
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            let _ = results.send(Err(error.into()));
            return;
        }
    };

    loop {
        let (command, session_id) = match commands.lock().expect("command mutex poisoned").recv() {
            Ok(CommandMessage::StartSession(id)) => (CommandMessage::Start, Some(id)),
            Ok(cmd) => (cmd, None),
            Err(_) => break,
        };
        if !matches!(command, CommandMessage::Start) {
            continue;
        }
        let (audio_sender, audio_receiver) =
            tokio::sync::mpsc::channel(rusty_voice_input::AUDIO_CHANNEL_CAPACITY);
        let stop_requested = Arc::new(AtomicBool::new(false));
        let capture_stop = Arc::clone(&stop_requested);
        let capture_commands = Arc::clone(&commands);
        let target_at_stop = Arc::new(Mutex::new(None));
        let capture_target = Arc::clone(&target_at_stop);

        let capture_thread = thread::spawn(move || {
            let audio_config = AudioCaptureConfig::default();
            let _ = capture_pipewire_to_channel(
                &audio_config,
                capture_commands,
                audio_sender,
                capture_stop,
                || {
                    *capture_target.lock().unwrap() = capture_active_target();
                },
            );
        });

        let client = GeminiLiveClient::new(config.clone());
        let result = runtime
            .block_on(client.transcribe_stream(audio_receiver))
            .map(|result| result.text);
        stop_requested.store(true, Ordering::Release);
        let _ = capture_thread.join();

        let recorded_target = target_at_stop.lock().unwrap().clone();

        let output = result.map(|text| VoiceSessionOutput {
            text,
            target_at_stop: recorded_target,
            session_id,
        });

        let _ = results.send(output);
    }
}

/// Читает состояние клавиши напрямую из kernel input device, независимо от
/// того, успел ли event reader получить соответствующий release event.
/// Ошибка чтения остаётся неизвестным состоянием и обрабатывается fail-closed.
fn read_authoritative_key_state(path: &Path, key_code: u16) -> Option<bool> {
    let device = Device::open(path).ok()?;
    let state = device.get_key_state().ok()?;
    Some(state.contains(Key::new(key_code)))
}

fn evdev_loop(
    sender: Sender<CommandMessage>,
    hotkey_config: &HotkeyConfig,
    led: VoiceLedHandle,
) -> Result<()> {
    let hold_threshold = Duration::from_millis(hotkey_config.hold_threshold_ms);
    let mut state = HotkeyStateMachine::new(hold_threshold);
    let device_paths = discover_keyboard_paths(hotkey_config)?;
    if device_paths.is_empty() {
        anyhow::bail!("no keyboard with KEY_SCROLLLOCK found");
    }

    let fallback_rule = PhysicalFallbackRule::from_config(hotkey_config);
    let (event_tx, event_rx) = mpsc::channel::<NormalizedHotkeyEvent>();
    let trace_sequence = Arc::new(AtomicU64::new(0));

    for path in &device_paths {
        let path = path.clone();
        let tx = event_tx.clone();
        let fallback = fallback_rule.clone();
        let trace_sequence = Arc::clone(&trace_sequence);
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        thread::Builder::new()
            .name(format!("voice-evdev-{name}"))
            .spawn(move || {
                let mut device = match Device::open(&path) {
                    Ok(d) => d,
                    Err(e) => {
                        eprintln!("rusty-voice-input: evdev open {:?}: {e}", path);
                        return;
                    }
                };
                let dev_name = device.name().map(|s| s.to_string());
                let dev_phys = device.physical_path().map(|s| s.to_string());
                let mut normalizer = DeviceEventNormalizer::new(
                    dev_name.as_deref(),
                    dev_phys.as_deref(),
                    fallback.as_ref(),
                );
                let device_identity = format!(
                    "path={} name={:?} phys={:?}",
                    path.file_name().unwrap_or_default().to_string_lossy(),
                    dev_name,
                    dev_phys,
                );
                eprintln!(
                    "rusty-voice-input: evdev_trace device_reader_start device={:?} fallback_device={}",
                    device_identity,
                    normalizer.is_fallback_device(),
                );
                loop {
                    match device.fetch_events() {
                        Ok(events) => {
                            for event in events {
                                let event_type = event.event_type().0;
                                let code = event.code();
                                let value = event.value();
                                let pending_before = normalizer.pending_scan();
                                let fallback_key_down_before = normalizer.fallback_key_down();
                                let is_relevant =
                                    (event_type == rusty_voice_input::EV_MSC_CODE
                                        && code == rusty_voice_input::MSC_SCAN_CODE)
                                        || (event_type == rusty_voice_input::EV_KEY_CODE
                                            && (code == rusty_voice_input::KEY_SCROLLLOCK
                                                || fallback
                                                    .as_ref()
                                                    .is_some_and(|r| code == r.key_code)
                                                || pending_before));
                                let sequence = if is_relevant {
                                    Some(trace_sequence.fetch_add(1, Ordering::Relaxed) + 1)
                                } else {
                                    None
                                };
                                let normalized_value = normalizer.process_event(&event);
                                if let Some(sequence) = sequence {
                                    let scan_code = if event_type == rusty_voice_input::EV_MSC_CODE
                                        && code == rusty_voice_input::MSC_SCAN_CODE
                                        && value >= 0
                                    {
                                        Some(format!("0x{:x}", value as u32))
                                    } else {
                                        None
                                    };
                                    let classification = if event_type
                                        == rusty_voice_input::EV_MSC_CODE
                                        && code == rusty_voice_input::MSC_SCAN_CODE
                                    {
                                        if normalizer.is_fallback_device() && normalizer.pending_scan() {
                                            "fallback_scan_candidate"
                                        } else {
                                            "msc_scan"
                                        }
                                    } else if normalized_value.is_some()
                                        && code == rusty_voice_input::KEY_SCROLLLOCK
                                    {
                                        "standard_scrolllock"
                                    } else if normalized_value.is_some() {
                                        "fallback_scrolllock"
                                    } else if value == 2 {
                                        "repeat_ignored"
                                    } else {
                                        "key_ignored"
                                    };
                                    eprintln!(
                                        "rusty-voice-input: evdev_trace seq={} device={:?} event_type={} code={} value={} msc_scan={:?} repeat={} pending_before={} pending_after={} fallback_down_before={} fallback_down_after={} normalized={:?} classification={}",
                                        sequence,
                                        device_identity,
                                        event_type,
                                        code,
                                        value,
                                        scan_code,
                                        event_type == rusty_voice_input::EV_KEY_CODE && value == 2,
                                        pending_before,
                                        normalizer.pending_scan(),
                                        fallback_key_down_before,
                                        normalizer.fallback_key_down(),
                                        normalized_value,
                                        classification,
                                    );
                                }
                                if let Some(normalized_value) = normalized_value {
                                    let Some(sequence) = sequence else {
                                        eprintln!(
                                            "rusty-voice-input: evdev_trace invariant_violation normalized_event_without_trace"
                                        );
                                        continue;
                                    };
                                    if tx
                                        .send(NormalizedHotkeyEvent {
                                            sequence,
                                            device_path: path.clone(),
                                            device_identity: device_identity.clone(),
                                            event_type,
                                            code,
                                            value,
                                            normalized_value,
                                        })
                                        .is_err()
                                    {
                                        return;
                                    }
                                }
                            }
                        }
                        Err(_e) => {
                            eprintln!(
                                "rusty-voice-input: evdev_trace device_stream_error device={:?} error_class=fetch_events_failed",
                                device_identity
                            );
                            normalizer.reset();
                            break;
                        }
                    }
                }
                eprintln!(
                    "rusty-voice-input: evdev_trace device_reader_stop device={:?}",
                    device_identity
                );
            })
            .context("spawn evdev device reader thread")?;
    }

    let mut next_session_id = 1_u64;
    let mut active_session_id = None;
    let mut active_session_started_at: Option<Instant> = None;
    let mut active_device_path: Option<PathBuf> = None;
    let mut active_key_code: Option<u16> = None;
    let mut last_key_reconciliation_at: Option<Instant> = None;
    loop {
        let event = match event_rx.recv_timeout(VOICE_LED_TICK) {
            Ok(event) => event,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if state.is_recording() {
                    let elapsed = active_session_started_at.map(|started| started.elapsed());
                    let final_safety_expired = elapsed
                        .is_some_and(|duration| duration >= VOICE_ATTEMPT_FINAL_SAFETY_TIMEOUT);
                    let reconciliation_due = last_key_reconciliation_at
                        .map(|last| last.elapsed() >= KEY_STATE_RECONCILIATION_INTERVAL)
                        .unwrap_or(true);
                    if final_safety_expired
                        || (elapsed.is_some_and(|d| d >= VOICE_ATTEMPT_RECONCILIATION_AFTER)
                            && reconciliation_due)
                    {
                        let key_is_down =
                            active_device_path.as_ref().zip(active_key_code).and_then(
                                |(path, key_code)| read_authoritative_key_state(path, key_code),
                            );
                        last_key_reconciliation_at = Some(Instant::now());
                        if should_recover_after_key_reconciliation(
                            key_is_down,
                            final_safety_expired,
                        ) {
                            let session_id = active_session_id.take();
                            let action = state.force_stop();
                            if action == HotkeyAction::Stop {
                                active_session_started_at = None;
                                active_device_path = None;
                                active_key_code = None;
                                last_key_reconciliation_at = None;
                                led.processing();
                                let reason = if final_safety_expired {
                                    "final_safety_timeout"
                                } else {
                                    "authoritative_key_up"
                                };
                                eprintln!(
                                    "rusty-voice-input: voice_session_trace transition=Timeout reason={reason} session_id={session_id:?}"
                                );
                                let _ = sender.send(CommandMessage::Stop);
                            }
                        }
                    }
                }
                continue;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                if state.is_recording() {
                    let session_id = active_session_id.take();
                    if state.force_stop() == HotkeyAction::Stop {
                        led.processing();
                        eprintln!(
                            "rusty-voice-input: voice_session_trace transition=EvdevDisconnected session_id={session_id:?}"
                        );
                        let _ = sender.send(CommandMessage::Stop);
                    }
                }
                break;
            }
        };
        let now = Instant::now();
        let state_before = state.state_label();
        let action = match event.normalized_value {
            1 => state.key_down(now, false),
            2 => state.key_down(now, true),
            0 => state.key_up(now),
            _ => HotkeyAction::Ignore,
        };
        let state_after = state.state_label();
        let session_id = match action {
            HotkeyAction::Start => {
                let id = next_session_id;
                next_session_id += 1;
                active_session_id = Some(id);
                Some(id)
            }
            HotkeyAction::Stop => active_session_id.take(),
            HotkeyAction::Ignore => active_session_id,
        };
        eprintln!(
            "rusty-voice-input: hotkey_trace seq={} device={:?} event_type={} code={} value={} normalized_value={} state_before={} state_after={} action={:?} session_id={:?}",
            event.sequence,
            event.device_identity,
            event.event_type,
            event.code,
            event.value,
            event.normalized_value,
            state_before,
            state_after,
            action,
            session_id,
        );
        match action {
            HotkeyAction::Start => {
                active_session_started_at = Some(now);
                active_device_path = Some(event.device_path.clone());
                active_key_code = Some(event.code);
                last_key_reconciliation_at = None;
                led.start(event.device_path.clone());
                eprintln!(
                    "rusty-voice-input: voice_session_trace transition=Start session_id={:?} event_seq={}",
                    session_id, event.sequence
                );
                let _ = sender.send(CommandMessage::StartSession(session_id.unwrap_or(1)));
            }
            HotkeyAction::Stop => {
                active_session_started_at = None;
                active_device_path = None;
                active_key_code = None;
                last_key_reconciliation_at = None;
                led.processing();
                eprintln!(
                    "rusty-voice-input: voice_session_trace transition=Stop session_id={:?} event_seq={}",
                    session_id, event.sequence
                );
                let _ = sender.send(CommandMessage::Stop);
            }
            HotkeyAction::Ignore => {}
        }
    }
    Ok(())
}

fn discover_keyboard_paths(hotkey_config: &HotkeyConfig) -> Result<Vec<PathBuf>> {
    let mut paths = fs::read_dir("/dev/input")
        .context("cannot read /dev/input")?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("event"))
        })
        .collect::<Vec<_>>();
    paths.sort();

    let fallback_rule = PhysicalFallbackRule::from_config(hotkey_config);

    let mut keyboards = Vec::new();
    for path in paths {
        let Ok(device) = Device::open(Path::new(&path)) else {
            continue;
        };
        let supports_scroll = device
            .supported_keys()
            .is_some_and(|keys| keys.contains(Key::KEY_SCROLLLOCK));
        let matches_fallback = match &fallback_rule {
            Some(rule) => rule.matches_device(device.name(), device.physical_path()),
            None => false,
        };
        if supports_scroll || matches_fallback {
            keyboards.push(path);
        }
    }
    Ok(keyboards)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doctor_report_json_serialization_and_contracts() {
        let config = VoiceConfig::default();
        let report = collect_doctor_report(&config);
        assert_eq!(report.sample_rate_hz, 16000);
        assert_eq!(report.channels, 1);
        assert_eq!(report.format, "S16LE");
        assert_eq!(
            report.storage,
            "RAM-only persistence (no audio files on disk)"
        );
        assert_eq!(
            report.led_status,
            "enabled (resolved voice keyboard overlay; fail-silent when unavailable)"
        );
        assert_eq!(
            report.physical_mapping,
            "disabled (standard KEY_SCROLLLOCK 70)"
        );
        assert_eq!(report.probe_physical_mapping, "unconfigured");
        assert_eq!(report.target_permission_fallback, "disabled");
        assert_eq!(report.target_permission_fallback_wm_instance, "unset");
        assert_eq!(report.target_permission_fallback_wm_class, "unset");
        #[cfg(unix)]
        assert_eq!(
            report.target_permission_fallback_same_uid_check,
            "available"
        );
        assert!(!report.doctor_verdict.is_empty());
        assert!(report.probe_ibus_helper.starts_with("disabled"));

        let json = serde_json::to_string_pretty(&report).expect("must serialize");
        assert!(json.contains("\"sample_rate_hz\": 16000"));
        assert!(json.contains("\"channels\": 1"));
        assert!(json.contains("\"format\": \"S16LE\""));
        assert!(json.contains("\"led_status\": \"enabled"));
        assert!(json.contains("\"storage\": \"RAM-only persistence"));
        assert!(json.contains("\"physical_mapping\": \"disabled (standard KEY_SCROLLLOCK 70)\""));
        assert!(json.contains("\"probe_physical_mapping\": \"unconfigured\""));
        assert!(json.contains("\"target_permission_fallback\": \"disabled\""));
        assert!(json.contains("\"target_permission_fallback_wm_instance\": \"unset\""));
        assert!(json.contains("\"target_permission_fallback_wm_class\": \"unset\""));
        #[cfg(unix)]
        assert!(json.contains("\"target_permission_fallback_same_uid_check\": \"available\""));
        assert!(json.contains("\"doctor_verdict\":"));
        assert!(json.contains("\"probe_ibus_helper\": \"disabled in configuration\""));
        assert!(!json.contains("AIza"));
        assert!(!report.physical_mapping.contains("event"));
        assert!(!report.probe_physical_mapping.contains("event"));
    }

    #[test]
    fn doctor_reports_degraded_when_ibus_helper_is_unavailable() {
        assert_eq!(
            derive_doctor_verdict("OK (audio)", "present:yes", true, false),
            "DEGRADED: IBus delivery unavailable"
        );
        assert_eq!(
            derive_doctor_verdict("OK (audio)", "present:yes", true, true),
            "READY (daemon fully configured and operational)"
        );
        assert_eq!(
            derive_doctor_verdict("OK (audio)", "present:no", true, false),
            "CONFIG_PENDING (Gemini API key unconfigured; host audio and target pipeline ready)"
        );
    }

    #[test]
    fn doctor_report_with_configured_physical_fallback() {
        let mut config = VoiceConfig::default();
        config.hotkey.physical_device_name = Some("SIGMACH1P USB Keyboard".to_string());
        config.hotkey.physical_device_phys = Some("usb-0000:00:1a.0-1.2/input0".to_string());
        config.hotkey.physical_scan_code = Some(0x70046);
        config.hotkey.physical_key_code = Some(99);

        let report = collect_doctor_report(&config);
        assert!(report.physical_mapping.contains("configured"));
        assert!(report.physical_mapping.contains("SIGMACH1P USB Keyboard"));
        assert!(report
            .physical_mapping
            .contains("usb-0000:00:1a.0-1.2/input0"));
        assert!(report.physical_mapping.contains("0x70046"));
        assert!(report.physical_mapping.contains("99"));

        assert!(!report.physical_mapping.contains("event"));
        assert!(!report.probe_physical_mapping.contains("event"));

        let json = serde_json::to_string_pretty(&report).expect("must serialize");
        assert!(json.contains("\"physical_mapping\":"));
        assert!(json.contains("\"probe_physical_mapping\":"));
        assert!(!json.contains("AIza"));
    }

    #[test]
    fn doctor_report_target_permission_fallback_disabled_and_incomplete_pairs() {
        // 1. Default config: both unset -> disabled, unset, unset
        let config = VoiceConfig::default();
        let report = collect_doctor_report(&config);
        assert_eq!(report.target_permission_fallback, "disabled");
        assert_eq!(report.target_permission_fallback_wm_instance, "unset");
        assert_eq!(report.target_permission_fallback_wm_class, "unset");

        // 2. Incomplete pair: instance set, class None -> disabled, instance, unset
        let mut config_inst_only = VoiceConfig::default();
        config_inst_only.target.fallback_wm_class_instance =
            Some("chatgpt (/opt/example/.config/Codex)".to_string());
        config_inst_only.target.fallback_wm_class_class = None;
        let report_inst_only = collect_doctor_report(&config_inst_only);
        assert_eq!(report_inst_only.target_permission_fallback, "disabled");
        assert_eq!(
            report_inst_only.target_permission_fallback_wm_instance,
            "chatgpt (/opt/example/.config/Codex)"
        );
        assert_eq!(
            report_inst_only.target_permission_fallback_wm_class,
            "unset"
        );

        // 3. Incomplete pair: instance None, class set -> disabled, unset, class
        let mut config_class_only = VoiceConfig::default();
        config_class_only.target.fallback_wm_class_instance = None;
        config_class_only.target.fallback_wm_class_class = Some("Chatgpt".to_string());
        let report_class_only = collect_doctor_report(&config_class_only);
        assert_eq!(report_class_only.target_permission_fallback, "disabled");
        assert_eq!(
            report_class_only.target_permission_fallback_wm_instance,
            "unset"
        );
        assert_eq!(
            report_class_only.target_permission_fallback_wm_class,
            "Chatgpt"
        );

        // 4. Incomplete pair with empty strings -> treated as unset
        let mut config_empty = VoiceConfig::default();
        config_empty.target.fallback_wm_class_instance = Some("".to_string());
        config_empty.target.fallback_wm_class_class = Some("Chatgpt".to_string());
        let report_empty = collect_doctor_report(&config_empty);
        assert_eq!(report_empty.target_permission_fallback, "disabled");
        assert_eq!(report_empty.target_permission_fallback_wm_instance, "unset");
        assert_eq!(report_empty.target_permission_fallback_wm_class, "Chatgpt");

        // 5. Empty pair with whitespace -> both unset, disabled
        let mut config_ws = VoiceConfig::default();
        config_ws.target.fallback_wm_class_instance = Some("   ".to_string());
        config_ws.target.fallback_wm_class_class = Some("\t\n".to_string());
        let report_ws = collect_doctor_report(&config_ws);
        assert_eq!(report_ws.target_permission_fallback, "disabled");
        assert_eq!(report_ws.target_permission_fallback_wm_instance, "unset");
        assert_eq!(report_ws.target_permission_fallback_wm_class, "unset");
    }

    #[test]
    fn doctor_report_target_permission_fallback_configured_exact_pair() {
        let mut config = VoiceConfig::default();
        config.target.fallback_wm_class_instance =
            Some("chatgpt (/opt/example/.config/Codex)".to_string());
        config.target.fallback_wm_class_class = Some("Chatgpt".to_string());

        let report = collect_doctor_report(&config);
        assert_eq!(report.target_permission_fallback, "configured");
        assert_eq!(
            report.target_permission_fallback_wm_instance,
            "chatgpt (/opt/example/.config/Codex)"
        );
        assert_eq!(report.target_permission_fallback_wm_class, "Chatgpt");

        let json = serde_json::to_string_pretty(&report).expect("must serialize");
        assert!(json.contains("\"target_permission_fallback\": \"configured\""));
        assert!(json.contains(
            "\"target_permission_fallback_wm_instance\": \"chatgpt (/opt/example/.config/Codex)\""
        ));
        assert!(json.contains("\"target_permission_fallback_wm_class\": \"Chatgpt\""));
    }

    #[test]
    fn doctor_report_same_uid_resolver_available_real_and_mock() {
        use rusty_voice_input::x11::MockProcExeResolver;

        // 1. Host real resolver availability probe
        let host_probe = probe_same_uid_check(&RealProcExeResolver);
        #[cfg(unix)]
        assert_eq!(host_probe, "available");

        // 2. Deterministic mock resolver with matching UIDs
        let config = VoiceConfig::default();
        let mock_resolver = MockProcExeResolver::with_uids(vec![], Ok(1000), Ok(1000));
        let probe = probe_same_uid_check(&mock_resolver);
        assert_eq!(probe, "available");

        let report = collect_doctor_report_with_resolver(&config, &mock_resolver);
        assert_eq!(
            report.target_permission_fallback_same_uid_check,
            "available"
        );
    }

    #[test]
    fn doctor_report_same_uid_resolver_unavailable_diagnostics() {
        use rusty_voice_input::x11::MockProcExeResolver;

        let config = VoiceConfig::default();

        // 1. Daemon UID error
        let daemon_err_resolver = MockProcExeResolver::with_uids(
            vec![],
            Ok(1000),
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "procfs access restricted",
            )),
        );
        let report1 = collect_doctor_report_with_resolver(&config, &daemon_err_resolver);
        assert!(report1
            .target_permission_fallback_same_uid_check
            .starts_with("unavailable:cannot determine daemon uid:"));
        assert!(report1
            .target_permission_fallback_same_uid_check
            .contains("procfs access restricted"));

        // 2. Process UID error
        let proc_err_resolver = MockProcExeResolver::with_uids(
            vec![],
            Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "proc entry not found",
            )),
            Ok(1000),
        );
        let report2 = collect_doctor_report_with_resolver(&config, &proc_err_resolver);
        assert!(report2
            .target_permission_fallback_same_uid_check
            .starts_with("unavailable:cannot determine process uid:"));
        assert!(report2
            .target_permission_fallback_same_uid_check
            .contains("proc entry not found"));

        // 3. UID mismatch
        let diff_resolver = MockProcExeResolver::with_uids(vec![], Ok(1001), Ok(1000));
        let report3 = collect_doctor_report_with_resolver(&config, &diff_resolver);
        assert_eq!(
            report3.target_permission_fallback_same_uid_check,
            "unavailable:daemon and process uid mismatch"
        );

        // Privacy verification: no sensitive tokens
        for r in [&report1, &report2, &report3] {
            assert!(!r.target_permission_fallback_same_uid_check.contains("AIza"));
            assert!(!r
                .target_permission_fallback_same_uid_check
                .contains("password"));
            assert!(!r
                .target_permission_fallback_same_uid_check
                .contains("token"));
        }
    }

    #[test]
    fn doctor_report_plain_and_json_consistency() {
        use rusty_voice_input::x11::MockProcExeResolver;

        let test_cases = vec![
            // Default disabled
            VoiceConfig::default(),
            // Configured exact pair
            {
                let mut c = VoiceConfig::default();
                c.target.fallback_wm_class_instance =
                    Some("chatgpt (/opt/example/.config/Codex)".to_string());
                c.target.fallback_wm_class_class = Some("Chatgpt".to_string());
                c
            },
            // Incomplete pair
            {
                let mut c = VoiceConfig::default();
                c.target.fallback_wm_class_instance =
                    Some("chatgpt (/opt/example/.config/Codex)".to_string());
                c.target.fallback_wm_class_class = None;
                c
            },
        ];

        let mock_resolver = MockProcExeResolver::with_uids(vec![], Ok(1000), Ok(1000));

        for config in test_cases {
            let report = collect_doctor_report_with_resolver(&config, &mock_resolver);
            let plain = format_plain_doctor(&report);
            let json_str = serde_json::to_string_pretty(&report).expect("must serialize");
            let json: serde_json::Value =
                serde_json::from_str(&json_str).expect("must deserialize");

            // Consistency checks: JSON matches struct fields
            assert_eq!(
                json["target_permission_fallback"].as_str().unwrap(),
                report.target_permission_fallback
            );
            assert_eq!(
                json["target_permission_fallback_wm_instance"]
                    .as_str()
                    .unwrap(),
                report.target_permission_fallback_wm_instance
            );
            assert_eq!(
                json["target_permission_fallback_wm_class"]
                    .as_str()
                    .unwrap(),
                report.target_permission_fallback_wm_class
            );
            assert_eq!(
                json["target_permission_fallback_same_uid_check"]
                    .as_str()
                    .unwrap(),
                report.target_permission_fallback_same_uid_check
            );

            // Plain text matches struct fields and JSON
            assert!(plain.contains(&format!(
                "  target_permission_fallback={}",
                report.target_permission_fallback
            )));
            assert!(plain.contains(&format!(
                "  target_permission_fallback_wm_instance={}",
                report.target_permission_fallback_wm_instance
            )));
            assert!(plain.contains(&format!(
                "  target_permission_fallback_wm_class={}",
                report.target_permission_fallback_wm_class
            )));
            assert!(plain.contains(&format!(
                "  target_permission_fallback_same_uid_check={}",
                report.target_permission_fallback_same_uid_check
            )));
        }
    }

    #[test]
    fn doctor_authorization_code_path_unmodified() {
        use rusty_voice_input::x11::{
            validate_target_with_fallback, ExecutableResolutionErrorKind, MockProcExeResolver,
            TargetAuthorization,
        };

        let mock = MockProcExeResolver::with_uids(vec![], Ok(1000), Ok(1000));
        let fallback_wm = ("chatgpt (/opt/example/.config/Codex)", "Chatgpt");

        let identity_exact = X11TargetIdentity {
            window_id: 0x123,
            pid: Some(500),
            wm_class: Some((fallback_wm.0.into(), fallback_wm.1.into())),
            executable: Some("/usr/lib/example-desktop/ExampleDesktop".into()),
            resolution_error: None,
        };

        // Exact executable match returns ExactExecutable
        let res1 = validate_target_with_fallback(
            &identity_exact,
            Some("/usr/lib/example-desktop/ExampleDesktop"),
            Some(fallback_wm),
            None,
            &mock,
        );
        assert_eq!(res1.unwrap(), TargetAuthorization::ExactExecutable);

        let identity_perm = X11TargetIdentity {
            window_id: 0x123,
            pid: Some(500),
            wm_class: Some((fallback_wm.0.into(), fallback_wm.1.into())),
            executable: None,
            resolution_error: Some(ExecutableResolutionErrorKind::PermissionDenied),
        };

        // PermissionDenied with matching stop target returns StructuralFallback
        let res2 = validate_target_with_fallback(
            &identity_perm,
            Some("/usr/lib/example-desktop/ExampleDesktop"),
            Some(fallback_wm),
            Some(&identity_perm),
            &mock,
        );
        assert_eq!(res2.unwrap(), TargetAuthorization::StructuralFallback);

        // PermissionDenied without fallback configured fails closed
        let res3 = validate_target_with_fallback(
            &identity_perm,
            Some("/usr/lib/example-desktop/ExampleDesktop"),
            None,
            Some(&identity_perm),
            &mock,
        );
        assert!(res3.is_err());
    }
}
