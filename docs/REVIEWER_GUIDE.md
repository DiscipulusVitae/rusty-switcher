# Technical Reviewer Guide

This guide is designed to help a technical reviewer inspect and validate the **Rusty Switcher** repository in 60-90 seconds.

## Focused Developer Utility, Not an End-User Product

Rusty Switcher is a **focused developer workflow utility**, not a general-purpose, plug-and-play end-user software. It is optimized for a specific hybrid workspace:
* Main host: **Windows 11** (runs the daemons, catches keys, transforms layout).
* Target guest: **Ubuntu 26.04 over RDP via mstsc.exe** (runs the layout helper).

The tool guarantees that keyboard layouts remain synchronized and character-conversion rules function smoothly across the RDP boundary without introducing latency, blocking standard IDE hotkeys (like `Ctrl+C`, `Ctrl+V`, `Ctrl+Shift+P`), or conflicting with host-side hooks.

---

## Why This Matters for Backend / Application Roles

Even though this is a desktop utility, it demonstrates engineering practices highly relevant to backend and systems development:
1. **Low-Level Operating System Integration**: Utilizes Win32 API Raw Input and low-level keyboard hooks (`WH_KEYBOARD_LL`) in Rust to achieve high-performance, low-overhead event intercepting.
2. **Networked Layout Sync**: Implements a cross-OS layout synchronization via a lightweight HTTP client-server communication using token-based authorization and UNIX DBus interactions.
3. **Concurrency and State Management**: Solves timing races in OS-level event propagation, synthetic keystroke injection, and clipboard state backup/restore.
4. **Configuration and Rollback Discipline**: Uses strict validation of `.toml` configuration profiles, dry-run capabilities, and manual smoke-testing checklists to ensure system stability.

---

## Quick Validation (Machine-Check)

These commands are run in CI (`.github/workflows/ci.yml`) to automatically verify code correctness and formatting on every commit:

```bash
# Verify formatting
cargo fmt --check

# Run unit tests across the workspace (core logic, config parsers, layout helper)
cargo test --workspace
```

> [!NOTE]
> CI only performs fast static checks and unit tests that do not require a live Windows/RDP/GNOME environment. Specific low-level keyboard hook behaviors, RDP window matching, and GNOME layout switching must be validated manually using the [manual smoke test suite](docs/RUNBOOK.ru.md).

---

## What to Inspect (Public Code Surface)

The core architecture consists of independent binaries sharing a common pure utility library, avoiding premature complexity:

1. **Shared Core Logic**:
   * [`crates/rusty-switcher-core/src/lib.rs`](../crates/rusty-switcher-core/src/lib.rs): The core layout conversion and swap-case state machine. Highly tested with unit tests.

2. **RDP Windows Daemon**:
   * [`crates/rusty-win-rdp/src/main.rs`](../crates/rusty-win-rdp/src/main.rs): Windows daemon targeting `mstsc.exe` foreground windows. Intercepts `Break` keys and sends layout swap HTTP requests to the Ubuntu helper.

3. **Ubuntu Layout Helper**:
   * [`crates/ubuntu-layout-helper/src/main.rs`](../crates/ubuntu-layout-helper/src/main.rs): A lightweight web server running on the Ubuntu guest. Listens to layout swap requests, validates Bearer tokens, and updates GNOME input sources using `gdbus` / DBus calls.

4. **Windows Local Daemon**:
   * [`crates/rusty-win-local/src/main.rs`](../crates/rusty-win-local/src/main.rs): Local daemon focusing on local apps with typed-buffer layout conversion and safety exclusions.

5. **Operational Guide**:
   * [`docs/RUNBOOK.ru.md`](RUNBOOK.ru.md): Step-by-step instructions for manual smoke-testing, running, and safe rollback.

---

## Manual Smoke-Testing (Windows/Ubuntu Host-Guest Setup)

Because keyboard hook side-effects cannot be fully validated in isolated unit tests, manual testing is documented:
* **Layout Swapping**: `Break` transforms previous word, `Shift+Break` transforms selected text.
* **Control Checks**: Verifies that rapid shortcuts (`Ctrl+C`, `Ctrl+V`, `Ctrl+Shift+P`) do not toggle layouts.
* **Rollback Action**: Explicitly kills daemons to restore default OS keyboard hooks.
* *Refer to [RUNBOOK.ru.md](RUNBOOK.ru.md) for full execution scripts.*

---

## Internal-Only Artifacts (Excluded from Public Branch)

To avoid leaking private paths, API tokens, and local development configurations, the public branch (`orphan/squash` candidate) excludes the following internal directories and files:
* `tasks/` – Local agent task definitions and reports (internal-only).
* `.agents/` – AI-agent behavior specifications and prompts (internal-only).
* `tools/` – Wrapper launchers for local LLM tools (internal-only).
* `AGENTS.md` – Onboarding rules for agents (internal-only).
* `kilo.jsonc` – Configuration for Kilo wrapper (internal-only).
* `.kilo/`, `.agy/`, `.gemini/` – Local telemetry, caches, and logs (internal-only).

These internal-only artifacts are listed in [`docs/PUBLIC_SURFACE.md`](PUBLIC_SURFACE.md).
