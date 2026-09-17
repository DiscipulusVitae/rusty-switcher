# Rusty Switcher product context

Rusty Switcher started as a personally used keyboard, layout, window, and clipboard workflow utility. The public v2 slice makes the later Rusty Voice direction visible without importing the private repository’s operational history.

## Current Rusty Voice path

```text
hotkey/audio -> Gemini Live -> target resolution and revalidation
             -> optional focused-text context -> fragment postprocessing
             -> X11/XWayland insertion or native Wayland IBus commit
```

The safety boundary is part of the product: focus can change during an operation, process identity can be unavailable, text insertion has Unicode and clipboard semantics, and input-method/compositor support is not uniform. Rusty Voice therefore prefers a structural rejection to an unverified insertion.

## Earlier line

The Windows/RDP crates show the preceding product line: separate RDP and local daemons, a shared pure transformation core, and a GNOME layout helper. They remain separate because the RDP boundary and local Windows hooks have different failure modes.

## Current limitations

- Gemini Live is the visible production provider path.
- Native Wayland delivery is supported only for proven target/IBus conditions, not universally.
- X11/XWayland insertion is host-sensitive and includes clipboard timing concerns.
- PipeWire, evdev, AT-SPI, D-Bus, X11, IBus, and compositor behavior require manual desktop evidence.
- This repository is a reviewer-ready portfolio artifact, not a general-purpose end-user application.
