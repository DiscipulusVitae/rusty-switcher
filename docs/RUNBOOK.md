# Validation and manual runbook

## Portable checks

From a clean clone:

```bash
cargo fmt --check
cargo clippy --workspace --all-targets
cargo test --workspace
```

These checks are the CI contract. They validate Rust formatting, static analysis, pure logic, protocol parsing, mock-backed focus/routing behavior, and insertion decisions.

## Voice desktop prerequisites

The live daemon expects a Linux graphical session with PipeWire audio, readable evdev input, and the session services needed by the selected delivery path. Keep `GEMINI_API_KEY` or `GOOGLE_API_KEY` in the environment or a user-owned environment file with restrictive permissions; never commit it.

Copy [`config/rusty-voice-input.example.toml`](../config/rusty-voice-input.example.toml), set an application-specific target allowlist, and enable IBus only after the native Wayland helper is installed and understood. The systemd example is [`scripts/ubuntu/rusty-voice-input.service.example`](../scripts/ubuntu/rusty-voice-input.service.example).

## Manual acceptance boundary

On a matching desktop, verify separately:

1. hotkey press/hold/latch behavior and cleanup after a lost key-up;
2. audio capture and final transcript arrival;
3. X11/XWayland insertion into an explicitly allowed target, including clipboard preservation;
4. native Wayland IBus commit only in an authorized target, and rejection after focus/epoch change;
5. focused-text context and conservative fragment processing in a real editor.

Do not interpret a passing Cargo run as proof of live compositor, audio, clipboard, or input-method behavior.
