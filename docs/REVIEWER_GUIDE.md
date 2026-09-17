# Reviewer guide

This is a compact technical path through the current Rusty Voice slice. It is designed for a 60–90 second first pass.

## 1. See the system boundary

Read the root [`README.md`](../README.md). The central flow is hotkey/audio capture, Gemini Live transcription, target revalidation, optional focused-text context, conservative fragment processing, and environment-specific delivery.

## 2. Inspect the portable seams

1. [`src/lib.rs`](../crates/rusty-voice-input/src/lib.rs) — bounded hotkey state, audio buffering, configuration, Gemini Live WebSocket setup, frame decoding, transcript accumulation, and voice-activity handling.
2. [`src/routing.rs`](../crates/rusty-voice-input/src/routing.rs) — compositor-authoritative choice between X11/XWayland and native Wayland delivery.
3. [`src/focus_guard.rs`](../crates/rusty-voice-input/src/focus_guard.rs) — focus identity and fail-closed checks.
4. [`src/focused_text/context.rs`](../crates/rusty-voice-input/src/focused_text/context.rs) and [`src/fragment_postprocessor/mod.rs`](../crates/rusty-voice-input/src/fragment_postprocessor/mod.rs) — bounded text context and insertion-aware fragment handling.
5. [`src/x11/inserter.rs`](../crates/rusty-voice-input/src/x11/inserter.rs) — guarded X11/XWayland insertion and clipboard restoration.
6. [`src/ibus/backend.rs`](../crates/rusty-voice-input/src/ibus/backend.rs) — native Wayland semantic commit with target revalidation and structural diagnostics.

## 3. Verify the engineering claims

```bash
cargo fmt --check
cargo clippy --workspace --all-targets
cargo test --workspace
```

The unit and mock-backed integration tests cover state transitions, frame decoding, focus changes, contextual processing, routing, X11 clipboard behavior, and IBus delivery decisions. They do not replace a live desktop acceptance run.

## 4. Keep the limits visible

Production transcription is Gemini-specific. X11/XWayland and native Wayland use different delivery boundaries. Native Wayland support is limited to targets and sessions whose identity and IBus preconditions can be proven; unsupported or stale targets fail closed. PipeWire, evdev, AT-SPI, X11, IBus, and compositor behavior require manual validation on a matching Ubuntu desktop.

The earlier Windows/RDP crates remain as product history and are intentionally separate from the voice path.
