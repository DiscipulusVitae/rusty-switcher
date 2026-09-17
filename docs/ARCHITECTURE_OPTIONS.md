# Architecture notes

## Product evolution

Rusty Switcher keeps two related but distinct concerns visible in the workspace:

1. the earlier Windows/RDP keyboard workflow line, with separate RDP and local binaries;
2. the current Rusty Voice line, with one Linux daemon and explicit delivery backends.

This is a deliberate portfolio boundary. It shows the evolution without pretending that host-specific input hooks, RDP targeting, audio capture, and compositor delivery share the same failure model.

## Rusty Voice composition

```text
hotkey + PipeWire audio
        |
        v
Gemini Live session -> transcript finalization
        |
        v
focus/target resolution and revalidation
        |
        +--> FocusedTextContext -> conservative fragment postprocessor
        |
        +--> X11/XWayland guarded insertion
        |
        +--> supported native Wayland -> IBus semantic commit
```

The routing decision is compositor-authoritative. Unknown compositor state does not fall back to an arbitrary X11 window. Each delivery backend rechecks the target before mutating user-visible state.

## Why the backends differ

- X11/XWayland can use selection/clipboard-based insertion, so the implementation preserves and restores the multi-MIME clipboard around a bounded paste operation.
- Native Wayland does not expose a universal global keystroke insertion API. The IBus path commits text semantically and requires an authorized target, active engine, and stable focus/epoch evidence.
- Focused text is optional context, not a transcript store. If AT-SPI context is missing, stale, selected, or ambiguous, the postprocessor returns the original candidate unchanged.

## Explicit non-goals

There is no claim of universal Wayland/compositor coverage, provider-agnostic production transcription, kernel/driver implementation, Android production support, or fully automated OS integration testing.
