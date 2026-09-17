# `rusty-voice-input`

Rusty Voice is a Linux desktop voice-input daemon built around a bounded hotkey/audio session and Gemini Live transcription.

The crate also contains the delivery seams that make system-wide insertion safe enough to reason about:

- target and focus identity are resolved and revalidated before delivery;
- X11/XWayland uses guarded insertion with clipboard preservation;
- supported native Wayland targets use semantic IBus commit instead of simulated keystrokes;
- `FocusedTextContext` and the fragment postprocessor provide bounded context-aware insertion;
- unknown, stale, or unproven states fail closed.

`GEMINI_API_KEY` or `GOOGLE_API_KEY` is read from the process environment or a user-owned environment file. Credentials and transcript/audio history are not repository inputs and are not written by the daemon as application data.

The module-level tests are the portable contract. PipeWire, evdev, AT-SPI, X11, IBus, and compositor behavior still require manual validation on a matching Linux desktop.
