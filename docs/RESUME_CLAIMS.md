# Resume-safe claims

These claims are intentionally limited to behavior visible in the public tree.

## Claim 1 — Rust workspace and product evolution

Built a Rust Cargo workspace that evolved from separate Windows/RDP keyboard workflow binaries into a Rusty Voice system-input slice.

Evidence: [`Cargo.toml`](../Cargo.toml), [`crates/rusty-switcher-core/`](../crates/rusty-switcher-core/), [`crates/rusty-win-rdp/`](../crates/rusty-win-rdp/), [`crates/rusty-win-local/`](../crates/rusty-win-local/), [`crates/rusty-voice-input/`](../crates/rusty-voice-input/).

## Claim 2 — Streaming transcription and bounded input state

Implemented a Gemini Live WebSocket path with PCM chunking, explicit activity finalization, transcript accumulation, and bounded hotkey/audio state.

Evidence: [`src/lib.rs`](../crates/rusty-voice-input/src/lib.rs), [`src/audio.rs`](../crates/rusty-voice-input/src/audio.rs).

## Claim 3 — Environment-aware text delivery

Designed fail-closed routing between guarded X11/XWayland insertion and native Wayland IBus semantic commit, with target identity revalidation.

Evidence: [`src/routing.rs`](../crates/rusty-voice-input/src/routing.rs), [`src/x11/target.rs`](../crates/rusty-voice-input/src/x11/target.rs), [`src/x11/inserter.rs`](../crates/rusty-voice-input/src/x11/inserter.rs), [`src/ibus/backend.rs`](../crates/rusty-voice-input/src/ibus/backend.rs), [`tests/`](../crates/rusty-voice-input/tests/).

## Claim 4 — Context-aware insertion safety

Added reusable focused-text context and conservative fragment postprocessing so an insertion can account for the existing text around the caret without requiring a full document model.

Evidence: [`src/focused_text/context.rs`](../crates/rusty-voice-input/src/focused_text/context.rs), [`src/focused_text/adapter.rs`](../crates/rusty-voice-input/src/focused_text/adapter.rs), [`src/fragment_postprocessor/mod.rs`](../crates/rusty-voice-input/src/fragment_postprocessor/mod.rs).

## Do not claim

- universal Wayland or compositor support;
- provider-agnostic production transcription;
- a production Android dictation product;
- kernel/driver implementation;
- fully automated OS integration testing;
- a general-purpose end-user product.
