# Rusty Switcher Architecture Options

Date: 2026-05-03

This note evaluates how to coordinate the two current Rusty Switcher branches:

- RDP-Ubuntu: `input-daemon-mvp` + `ubuntu-layout-helper` + GNOME extension;
- Windows-local: `windows-local-mode`.

The immediate goal is conflict-free daily use, not a cosmetic unification.

## Current Facts

The branches share concepts but not operational risk:

- both classify Break-family shortcuts and clean `Left Ctrl`;
- both use EN/RU transform and swap-case logic;
- both have Unicode clipboard helpers for selected text;
- RDP-Ubuntu targets only `mstsc.exe` and calls the Ubuntu helper for layout;
- Windows-local explicitly denies `mstsc.exe`, owns local Windows layout changes,
  and uses a typed-buffer backend for plain `Break`.

The RDP daemon is still a single-file MVP. The Windows-local branch is already
split into modules because it has more local-app-specific behavior.

## Option A: One Binary With Profiles

Shape:

```text
rusty-switcher.exe --profile rdp-ubuntu
rusty-switcher.exe --profile windows-local
```

Pros:

- one process to install and supervise;
- one config file can make mutual exclusion explicit;
- eventual user-facing product is simpler.

Cons:

- high short-term regression risk: the two profiles have different hook
  policies, target filters, layout backends, and clipboard timing assumptions;
- a bug in process-wide hook/action state can break both RDP and local use;
- refactor pressure is high while both branches still need manual soak time;
- harder rollback: one binary change affects both branches.

Judgment:

- wrong next step;
- viable later after shared modules are extracted and both profiles have more
  soak-test history.

Codex-generated estimate:

- 2-4 sessions for a careful merge;
- high risk of subtle regressions in hooks, Alt behavior, and layout state.

## Option B: Separate Binaries With Shared Modules

Shape:

```text
crates/rusty-core/
crates/rusty-win/
input-daemon-mvp/
windows-local-mode/
```

Shared candidates:

- EN/RU transform and case swap;
- Break intent names/types;
- Unicode clipboard save/read/write/restore;
- logging helpers;
- Win32 send-input helpers and synthetic-input markers;
- selected-text action primitives, after the RDP and local timing differences
  are made explicit in config.

Kept profile-specific:

- target filtering (`mstsc.exe` only vs `mstsc.exe` denylist);
- RDP Ubuntu helper client;
- Windows local layout setter and layout override map;
- typed-buffer backend;
- local app exclusions such as Notepad and Win+R `Alt+Break`;
- exact hook suppression policy.

Pros:

- reduces duplicated core code without forcing behavioral unification;
- keeps rollback simple: RDP and local remain different executables/scripts;
- makes tests for transforms/clipboard/layout decisions reusable;
- allows gradual migration module by module.

Cons:

- needs workspace/crate cleanup;
- some duplicated code will remain intentionally duplicated until behavior is
  proven equivalent;
- public module boundaries must be chosen conservatively to avoid overfitting
  the current MVP code.

Judgment:

- best medium-term architecture;
- should be done incrementally, with small commits and tests after each moved
  module.

Codex-generated estimate:

- 1 session to create a workspace and extract pure transform code;
- 1-2 sessions to extract shared clipboard/send-input/logging helpers;
- 1-2 sessions to adapt both binaries cleanly;
- medium risk, manageable if RDP behavior is tested after each slice.

## Option C: Separate Crates, Shared Conventions Only

Shape:

```text
input-daemon-mvp/       stays independent
windows-local-mode/     stays independent
RUNBOOK.ru.md           documents safe operation
RUSTY_SWITCHER.md       names the product lines
```

Pros:

- lowest immediate risk;
- preserves the currently usable Windows-local profile;
- preserves the RDP production-candidate path;
- no refactor tax while manual daily-use testing is still young.

Cons:

- duplicated transform and clipboard code can diverge;
- future fixes may need to be applied twice;
- one-project mental model remains weaker.

Judgment:

- best immediate state for a production-candidate soak period;
- not enough as the final architecture if both branches continue to grow.

Codex-generated estimate:

- 0.5 session for docs/runbook polishing;
- low risk.

## Recommendation

Use a staged version of Option B:

1. Keep both binaries and both run scripts.
2. Keep `mstsc.exe` as a hard boundary:
   - RDP-Ubuntu owns `mstsc.exe`;
   - Windows-local denies `mstsc.exe`.
3. Do not create one binary until both branches are stable under normal daily
   use.
4. Extract only low-risk shared code first:
   - transforms;
   - shared enum/type names where useful;
   - unit tests for EN/RU and case swap.
5. Extract clipboard and send-input helpers later, only after their timing and
   failure contracts are documented per profile.

The practical next implementation step is not a full merge. It is:

```text
create Rust workspace -> add rusty-switcher-core -> move transforms + tests
```

That should be one small commit. It gives real deduplication while avoiding
changes to hooks, process filters, clipboard timing, or layout switching.

## Acceptance Criteria For The First Refactor Slice

- `input-daemon-mvp` still builds and tests pass;
- `windows-local-mode` still builds and tests pass;
- `rusty-switcher-core` has transform unit tests;
- no run script behavior changes;
- no daemon auto-start;
- no target filter changes;
- no clipboard behavior changes.

## When To Reconsider One Binary

Revisit one-binary profiles only after:

- RDP-Ubuntu has passed daily use without clipboard/RDP freezes;
- Windows-local has passed daily use in VS Code, Chrome, Telegram, and normal
  Ctrl shortcuts;
- local `Left Ctrl` has no false positives in real work;
- config defaults are explicit enough that `rdp-ubuntu` and `windows-local`
  cannot both target the same foreground app class accidentally.
