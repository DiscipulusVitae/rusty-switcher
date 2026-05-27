# Rusty Switcher

Russian: [README.md](README.md) | Technical Reviewer Path: [REVIEWER_GUIDE.md](docs/REVIEWER_GUIDE.md)

Rusty Switcher is a Rust-based keyboard workflow utility for a hybrid Windows ↔ Ubuntu-over-RDP development setup.

> [!IMPORTANT]
> **Focused Developer Utility**: This is a focused developer workflow utility, not a general-purpose end-user product. It is custom-built for developers who work primarily on Windows but interface with Ubuntu development environments over RDP (`mstsc.exe`).

The project solves a practical engineering challenge: maintaining reliable EN/RU layout switching, typed-text conversion, and shortcut handling across local Windows apps and Ubuntu RDP sessions. It does this without breaking native system shortcuts (`Ctrl+C`, `Ctrl+V`, `Ctrl+Shift+P`) and without conflicting with other keyboard hooks.

---

## Why This Matters for Backend / Application Roles

Even though Rusty Switcher operates as a desktop utility, it demonstrates strong backend and systems-level development patterns:
* **System-Level Debugging & Win32 Hooks**: Hand-crafted low-level keyboard intercepts (`WH_KEYBOARD_LL`) and Raw Input filtering in Rust to optimize OS event loops without lag.
* **Cross-OS Networking Boundaries**: Implements layout syncing between Windows and GNOME via a lightweight, secure (Bearer token) HTTP client-server channel.
* **Concurrency & Race Condition Prevention**: Resolves timing races in OS-level event propagation, synthetic keystroke injection, and clipboard buffer state backup/restore.
* **Production-Grade Rigor**: Features structured config profiles, dry-run modes, safe runbook procedures, and AI-assisted validation checklists.

---

## Quick Validation (Machine-Check)

These commands are run in CI (`.github/workflows/ci.yml`) to automatically verify code correctness and formatting on every commit:

```bash
# Check formatting compliance
cargo fmt --check

# Run unit tests across the workspace (core transforms, config parsers, helper logic)
cargo test --workspace
```

> [!NOTE]
> CI only performs fast static checks and unit tests that do not require a live Windows/RDP/GNOME environment. Specific low-level keyboard hook behaviors, RDP window matching, and GNOME layout switching must be validated manually using the [manual smoke test suite](docs/RUNBOOK.ru.md).

> [!NOTE]
> Docker is intentionally not provided. The core behavior depends on host OS keyboard hooks, RDP foreground-window targeting, clipboard timing, and GNOME input-source control; these paths cannot be meaningfully demonstrated inside a container. Use the Cargo checks above for portable validation and the runbook for OS-specific smoke testing.

---

## What This Project Demonstrates

* **Cargo Workspace Architecture**: Multi-crate workspace separating pure utility logic from target-specific execution profiles.
* **RDP-Aware Filtering**: The RDP profile targets `mstsc.exe`, while the local profile explicitly denies `mstsc.exe` to prevent hooks from double-triggering.
* **Linux GNOME Integration**: An Ubuntu layout helper that wraps GNOME input source switcher APIs using UNIX `gdbus` / DBus.
* **Robust Text Transformations**: Core algorithms for EN/RU layout swapping, case flipping, and typed-word boundary calculations.
* **Manual Smoke Testing Checklists**: Structured workflows to verify hook behaviors against normal shortcut interactions.
* **AI-Agent Workflow**: Developed using an automated Architect → Coder → Tester pipeline (*onboarding rules are described in the internal-only `AGENTS.md`, excluded from the public branch*).

---

## Architecture at a glance

```text
crates/
  rusty-switcher-core/    # shared pure logic: EN/RU transforms, swap-case, previous-word cleanup
  rusty-win-rdp/          # Windows daemon for Ubuntu-over-RDP workflow
  rusty-win-local/        # Windows-local daemon for local apps
  ubuntu-layout-helper/   # Ubuntu-side helper for GNOME layout control

docs/
  RUSTY_SWITCHER.md       # product lines and current status
  ARCHITECTURE_OPTIONS.md # architecture decisions and trade-offs
  RUNBOOK.ru.md           # safe run/test/rollback procedure (Russian)
  REVIEWER_GUIDE.md       # quick technical reviewer path (English)
```

---

## Technical Reviewer Path (What to Inspect)

For a fast-track review (60-90 seconds), focus on these core files:

1. [`docs/REVIEWER_GUIDE.md`](docs/REVIEWER_GUIDE.md) — Detailed technical overview and backend justification.
2. [`crates/rusty-switcher-core/src/lib.rs`](crates/rusty-switcher-core/src/lib.rs) — Pure layout transformations and unit tests.
3. [`crates/rusty-win-rdp/src/main.rs`](crates/rusty-win-rdp/src/main.rs) — Windows Raw Input, low-level hook filter, and HTTP sync daemon.
4. [`crates/ubuntu-layout-helper/src/main.rs`](crates/ubuntu-layout-helper/src/main.rs) — HTTP layout control endpoint interface running DBus scripts on GNOME.
5. [`crates/rusty-win-local/`](crates/rusty-win-local/) — Local Windows application daemon with typed buffer matching.
6. [`docs/ARCHITECTURE_OPTIONS.md`](docs/ARCHITECTURE_OPTIONS.md) — Architectural trade-offs, staged integration vs. early unification.
7. [`docs/RUNBOOK.ru.md`](docs/RUNBOOK.ru.md) — Operational runbook and manual verification checklist.

---

## Limitations & Non-Goals

* **Not an End-User Product**: No installers, autostart services, or GUI settings. Configured manually via `.toml` files.
* **Staged Binaries**: RDP and Local profiles are kept in separate executables to prevent crash escalation during development soak periods.
* **Clipboard Limitations**: Text-swapping features depend on OS clipboard speeds; guarded delays are used to avoid race conditions.
* **Exclusive Hooks**: Conflicting keyboard hooks (e.g., other key-mapping tools) must not run simultaneously during testing.
* **No Docker Demo**: Docker is a non-goal because the important behavior depends on host OS input hooks, foreground windows, RDP client state, clipboard timing, and GNOME/D-Bus integration.

---

## Detailed Documentation

* [Product lines and current status](docs/RUSTY_SWITCHER.md)
* [Architecture options and decisions](docs/ARCHITECTURE_OPTIONS.md)
* [Runbook (Russian)](docs/RUNBOOK.ru.md)
* [Publication policy & File Sets](docs/PUBLIC_SURFACE.md)
