# Rusty Switcher

Date: 2026-05-03

Rusty Switcher is the umbrella project name for the Rust-based keyboard layout
switcher.

## Product Lines

### RDP-Ubuntu

Purpose:

- make Windows-side `Break` / `Shift+Break` / `Alt+Break` work inside Ubuntu
  over RDP;
- support clean `Left Ctrl` as RDP layout toggle;
- keep Windows input detection on Windows;
- use the Ubuntu layout helper to set/toggle GNOME input sources via the D-Bus API.

Main components:

- `rusty-win-rdp`: Windows daemon for the RDP-Ubuntu path;
- `ubuntu-layout-helper`: Ubuntu Rust helper API;
- GNOME Shell extension: in-process adapter to GNOME input-source APIs.

Status:

- Break-family actions passed manual tests;
- clean `Left Ctrl` toggle integration is verified and enabled by default;
- helper path is implemented;
- `KEYEVENTF_UNICODE` is not a viable replacement backend for Cyrillic in
  Ubuntu/RDP;
- do not run conflicting keyboard hook clients at the same time as the Rust RDP daemon.

### Windows Local

Purpose:

- provide enough keyboard layout switching features for daily Windows-side work while the
  Ubuntu migration is still in progress;
- keep RDP excluded so local experiments do not break the production-candidate
  RDP workflow.

Main component:

- `rusty-win-local`: Windows local daemon.

Status:

- current daily-use candidate is usable in VS Code, Chrome, and Telegram;
- `Break`: typed-buffer erase/retype backend;
- `Shift+Break`: guarded selected-text clipboard backend;
- clean `Left Ctrl`: local EN/RU layout toggle;
- `Alt+Break`: best-effort only, not production-critical.

Known local issues:

- Notepad `Break` visibly paints/retypes strangely; user accepts this for now;
- Notepad and Win+R `Alt+Break` are explicitly skipped;
- universal `Alt+Break` needs a separate focused probe if it becomes important.

## Current Coordination Problem

There are now two Rusty Switcher branches of behavior:

- RDP-Ubuntu branch;
- Windows-local branch.

Next work should evaluate whether to:

- merge them into one binary with explicit profiles/config;
- keep separate binaries but share modules;
- keep separate crates and only standardize runbooks/config conventions.

The evaluation must prioritize conflict-free operation:

- never target `mstsc.exe` from Windows-local mode;
- never run conflicting keyboard hook clients together with Rust daemons during tests;
- avoid global hook behavior that breaks normal shortcuts in unrelated apps;
- keep rollback commands obvious.
