# Rusty Switcher

Rusty Switcher is a focused Rust desktop utility that evolved from keyboard/layout automation into Rusty Voice: system-wide voice input for Ubuntu desktops.

The current voice path is deliberately conservative:

```text
hotkey + audio -> Gemini Live transcription -> target revalidation
              -> optional focused-text context -> fragment postprocessing
              -> environment-specific text delivery
```

It is a portfolio project, not a general-purpose dictation product. The repository shows the implementation seams and their tests without claiming that every Linux compositor or application is supported.

## What is public here

- `crates/rusty-voice-input/` — the Rusty Voice daemon and reusable seams for audio capture, Gemini Live frames, focus identity, contextual fragments, routing, X11/XWayland insertion, and native Wayland IBus delivery.
- `crates/rusty-switcher-core/`, `rusty-win-rdp`, `rusty-win-local`, and `ubuntu-layout-helper` — the earlier keyboard/layout automation line that explains the project’s evolution.
- `docs/REVIEWER_GUIDE.md` — a 60–90 second technical review path.
- `docs/RESUME_CLAIMS.md` — concise claims tied to visible evidence.
- `docs/RUNBOOK.md` — portable checks and the boundaries of manual desktop validation.

## Quick start

```bash
git clone https://github.com/DiscipulusVitae/rusty-switcher.git
cd rusty-switcher
cargo fmt --check
cargo clippy --workspace --all-targets
cargo test --workspace
```

The voice daemon needs a Linux desktop with PipeWire, evdev access, a Gemini API key supplied through the environment, and the relevant X11 or IBus/Wayland session services. Keep credentials outside the repository; see `config/rusty-voice-input.example.toml` and `scripts/ubuntu/rusty-voice-input.service.example`.

## Routing boundaries

- X11/XWayland uses the guarded insertion path, including target identity checks and clipboard-preserving text insertion.
- A supported native Wayland path can use IBus semantic commit, with focus/epoch checks and fail-closed behavior.
- Unknown targets, stale focus, unavailable context, or unproven delivery preconditions do not get silently guessed through.

This is not a universal Wayland/compositor integration. Live desktop behavior remains environment-sensitive and must be tested manually on the intended host.

## What works today

- The portable Rust tests cover hotkey/audio session state, Gemini Live frame decoding, target safety, focused-text context, conservative fragment processing, X11 insertion, and IBus routing decisions.
- The daemon can use Gemini Live transcription and route a fragment through the guarded X11/XWayland or supported native-Wayland IBus seam.
- Delivery is fail-closed when focus, target identity, context, or the selected platform boundary cannot be proven.

## Reviewer path

Start with [`docs/REVIEWER_GUIDE.md`](docs/REVIEWER_GUIDE.md), then inspect [`crates/rusty-voice-input/src/routing.rs`](crates/rusty-voice-input/src/routing.rs), [`crates/rusty-voice-input/src/focused_text/context.rs`](crates/rusty-voice-input/src/focused_text/context.rs), [`crates/rusty-voice-input/src/fragment_postprocessor/mod.rs`](crates/rusty-voice-input/src/fragment_postprocessor/mod.rs), [`crates/rusty-voice-input/src/x11/inserter.rs`](crates/rusty-voice-input/src/x11/inserter.rs), and [`crates/rusty-voice-input/src/ibus/backend.rs`](crates/rusty-voice-input/src/ibus/backend.rs).

The hard part is not speech-to-text alone: reliable system dictation must preserve the intended target across focus changes, respect Unicode insertion semantics, cross compositor/input-method boundaries, avoid clipboard races, and handle text fragments in context.

## Scope and limitations

Rusty Voice currently uses the Gemini Live API rather than presenting a provider-agnostic production abstraction. Android experiments, kernel/driver work, and fully automated OS-level acceptance are outside this repository. The Windows/RDP line remains visible as historical product context; it is not the current voice delivery path.

See [`docs/RUNBOOK.md`](docs/RUNBOOK.md) for the portable validation contract and manual gates.
