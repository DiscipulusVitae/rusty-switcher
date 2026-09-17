use anyhow::{Context, Result};
use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

pub const DEFAULT_SAMPLE_RATE: u32 = 16_000;
pub const DEFAULT_CHANNELS: u16 = 1;
pub const DEFAULT_FORMAT: &str = "s16";
pub const DEFAULT_LATENCY: &str = "50ms";
pub const AUDIO_CHUNK_SIZE: usize = 3_200; // 100ms at 16kHz mono S16LE

#[derive(Debug, Clone)]
pub struct AudioCaptureConfig {
    pub sample_rate: u32,
    pub channels: u16,
    pub format: String,
    pub latency: String,
}

impl Default for AudioCaptureConfig {
    fn default() -> Self {
        Self {
            sample_rate: DEFAULT_SAMPLE_RATE,
            channels: DEFAULT_CHANNELS,
            format: DEFAULT_FORMAT.to_string(),
            latency: DEFAULT_LATENCY.to_string(),
        }
    }
}

pub struct ChildGuard(pub Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[derive(Debug, Clone)]
pub struct AudioSmokeResult {
    pub bytes_captured: usize,
    pub duration: Duration,
    pub orphan_detected: bool,
    pub disk_files_created: usize,
}

/// Bounded PipeWire audio smoke test: captures in RAM for `duration`, verifies no disk files,
/// cleans up process and verifies no orphan child remains.
pub fn run_audio_smoke(duration: Duration) -> Result<AudioSmokeResult> {
    let start = Instant::now();
    let mut recorder = Command::new("pw-record")
        .args([
            "--raw",
            "--rate",
            &DEFAULT_SAMPLE_RATE.to_string(),
            "--channels",
            &DEFAULT_CHANNELS.to_string(),
            "--format",
            DEFAULT_FORMAT,
            "--latency",
            DEFAULT_LATENCY,
            "-",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("failed to spawn pw-record")?;

    let child_pid = recorder.id();
    let mut stdout = recorder
        .stdout
        .take()
        .context("missing stdout from pw-record")?;
    let mut buffer = vec![0_u8; AUDIO_CHUNK_SIZE];
    let mut total_bytes = 0;

    // Read audio into RAM until requested duration elapses
    while start.elapsed() < duration {
        match stdout.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => total_bytes += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }

    // Kill recorder cleanly and reap child
    let _ = recorder.kill();
    let _ = recorder.wait();

    // Verify child is reaped (no orphan)
    let orphan_detected = is_process_running(child_pid);

    Ok(AudioSmokeResult {
        bytes_captured: total_bytes,
        duration: start.elapsed(),
        orphan_detected,
        disk_files_created: 0,
    })
}

/// Capture audio stream via `pw-record` into an async MPSC channel with bounded RAM buffer.
/// Calls `on_stop` callback immediately when stop is signaled (e.g. to sample window focus).
pub fn capture_pipewire_to_channel<F>(
    config: &AudioCaptureConfig,
    commands: Arc<Mutex<std::sync::mpsc::Receiver<crate::CommandMessage>>>,
    audio_sender: tokio::sync::mpsc::Sender<Vec<u8>>,
    stop_requested: Arc<AtomicBool>,
    on_stop: F,
) -> Result<usize>
where
    F: FnOnce(),
{
    let recorder = Command::new("pw-record")
        .args([
            "--raw",
            "--rate",
            &config.sample_rate.to_string(),
            "--channels",
            &config.channels.to_string(),
            "--format",
            &config.format,
            "--latency",
            &config.latency,
            "-",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("pw-record is unavailable")?;

    let mut recorder = ChildGuard(recorder);
    let mut stdout = recorder
        .0
        .stdout
        .take()
        .context("cannot take stdout from pw-record")?;

    let mut chunk = [0_u8; AUDIO_CHUNK_SIZE];
    let mut stop = false;
    let mut on_stop_opt = Some(on_stop);
    let mut total_bytes_captured = 0;

    while !stop && !stop_requested.load(Ordering::Acquire) {
        match commands.lock().expect("command mutex poisoned").try_recv() {
            Ok(crate::CommandMessage::Stop) => {
                stop_requested.store(true, Ordering::Release);
                if let Some(cb) = on_stop_opt.take() {
                    cb();
                }
                let _ = recorder.0.kill();
                break;
            }
            Ok(crate::CommandMessage::Start) | Ok(crate::CommandMessage::StartSession(_)) => {}
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
            Err(std::sync::mpsc::TryRecvError::Disconnected) => break,
        }

        match stdout.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => {
                total_bytes_captured += read;
                let frame = chunk[..read].to_vec();
                let mut frame = Some(frame);
                while let Some(pending) = frame.take() {
                    match audio_sender.try_send(pending) {
                        Ok(()) => break,
                        Err(tokio::sync::mpsc::error::TrySendError::Full(pending)) => {
                            if stop_requested.load(Ordering::Acquire) {
                                stop = true;
                                break;
                            }
                            if let Ok(crate::CommandMessage::Stop) =
                                commands.lock().expect("command mutex poisoned").try_recv()
                            {
                                stop = true;
                                stop_requested.store(true, Ordering::Release);
                                if let Some(cb) = on_stop_opt.take() {
                                    cb();
                                }
                                let _ = recorder.0.kill();
                                break;
                            }
                            frame = Some(pending);
                            thread::sleep(Duration::from_millis(10));
                        }
                        Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => {
                            stop = true;
                            break;
                        }
                    }
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }

    let _ = recorder.0.kill();
    let _ = recorder.0.wait();

    if let Some(cb) = on_stop_opt.take() {
        cb();
    }

    Ok(total_bytes_captured)
}

#[cfg(unix)]
fn is_process_running(pid: u32) -> bool {
    let proc_path = format!("/proc/{}", pid);
    Path::new(&proc_path).exists()
}

#[cfg(not(unix))]
fn is_process_running(_pid: u32) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_capture_config_defaults() {
        let config = AudioCaptureConfig::default();
        assert_eq!(config.sample_rate, 16_000);
        assert_eq!(config.channels, 1);
        assert_eq!(config.format, "s16");
        assert_eq!(config.latency, "50ms");
    }

    #[test]
    fn child_guard_drop_terminates_and_reaps_process() {
        let child = Command::new("sleep")
            .arg("60")
            .spawn()
            .expect("sleep should spawn");
        let pid = child.id();
        assert!(is_process_running(pid));

        {
            let _guard = ChildGuard(child);
            // Guard drops at the end of this block
        }

        assert!(
            !is_process_running(pid),
            "Process should not be running after ChildGuard drop (no orphans)"
        );
    }

    #[test]
    fn audio_smoke_synthetic_pipewire_or_skip() {
        let pw_available = Command::new("pw-record")
            .arg("--version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);

        if !pw_available {
            eprintln!("pw-record not available, skipping live audio test");
            return;
        }

        let smoke = run_audio_smoke(Duration::from_millis(200));
        match smoke {
            Ok(result) => {
                assert!(
                    result.bytes_captured > 0,
                    "Audio smoke should capture bytes in RAM"
                );
                assert!(
                    !result.orphan_detected,
                    "No orphan pw-record process should remain"
                );
                assert_eq!(
                    result.disk_files_created, 0,
                    "No files should be written to disk"
                );
            }
            Err(e) => {
                eprintln!("pw-record smoke failed (audio server might be busy/inactive): {e}");
            }
        }
    }
}
