# Rusty Switcher Windows Local

Windows-local branch of Rusty Switcher.

The stable RDP-Ubuntu daemon is intentionally not used here. The local profile
must keep `mstsc.exe` denied so the RDP workflow remains owned by the separate
RDP-Ubuntu branch.

Current planning lives in `ROADMAP.md`. Completed historical plans are in
`done/`.

## Local Profile

Current daily-use candidate for local Windows apps except RDP:

```powershell
.\scripts\run-local-profile.ps1
.\scripts\status-local-profile.ps1
.\scripts\stop-local-profile.ps1
```

`run-local-profile.ps1` starts:

```text
TypedBuffer + Actions + TypedRetypeMethod unicode
Targets *
Target denylist mstsc.exe
Left Ctrl toggle enabled
```

It intentionally does not enable raw typed-text logging. Use `run-probe.ps1
-TypedText` only for temporary empty-file diagnostics.

RDP is hard-excluded by the default denylist because the stable RDP workflow is
owned by the separate production-candidate daemon/helper path.

Current hybrid behavior:

- `Break`: typed-buffer erase/retype. It does not use `Ctrl+Shift+Left`, copy,
  paste, or clipboard;
- `Shift+Break`: selected-text layout conversion through the guarded clipboard
  backend;
- `Alt+Break`: selected-text case swap through the guarded clipboard backend.
- clean `Left Ctrl` tap: local Windows EN/RU layout toggle.

Current product-candidate status:

- good enough for daily use in VS Code, Chrome, and Telegram;
- Notepad `Break` is known to paint/retype strangely and is accepted for now;
- universal `Alt+Break` is not production-safe and is lower priority.

Manual daily-use smoke matrix:

| Target | Checks |
|---|---|
| VS Code `.txt` | `Break`, selected `Shift+Break`, selected `Alt+Break`, clean `Left Ctrl`, no-selection `Shift/Alt+Break` |
| Notepad | same checks |
| Chrome textarea | same checks |
| Telegram/input app | same checks |

Negative cases:

- `Break` after Space/Enter/Tab should skip without mutation;
- no-selection `Shift+Break` / `Alt+Break` should not mutate text;
- `Ctrl+key` chords should not toggle layout;
- VS Code full-line/multiline selection may be rejected by the current
  conservative CR/LF guard.

Temporary narrow-target example:

```powershell
.\scripts\run-local-profile.ps1 -Targets "Code.exe,notepad.exe"
```

Stop the profile before changing targets or retype method. Do not remove
`mstsc.exe` from the denylist during RDP work.

Disable local `Left Ctrl` toggle for a run:

```powershell
.\scripts\run-local-profile.ps1 -NoLctrlToggle
```

## Probe Commands

Default run logs Break-family classification only:

```powershell
.\scripts\run-probe.ps1
```

Background run:

```powershell
.\scripts\run-probe.ps1 -Background
```

Enable selected-text copy diagnostics for `Shift+Break` / `Alt+Break`:

```powershell
.\scripts\run-probe.ps1 -Background -CopyProbe
```

Compare copy key strategies:

```powershell
.\scripts\run-probe.ps1 -Background -CopyProbe -CopyMethod both
```

Enable passive typed-buffer diagnostics for a normal `.txt` editor target:

```powershell
.\scripts\run-probe.ps1 -Background -TypedBuffer
```

For a temporary empty `.txt` smoke test, raw typed text can be logged:

```powershell
.\scripts\run-probe.ps1 -Background -TypedBuffer -TypedText
```

In typed-buffer mode, `Break` is suppressed for allowlisted targets and only
logs a dry-run previous-word conversion candidate. It does not select, copy,
paste, or mutate text.

Enable the current hybrid local profile manually for a normal `.txt` editor
target:

```powershell
.\scripts\run-probe.ps1 -Background -TypedBuffer -Actions
```

Hybrid behavior:

- `Break`: typed-buffer erase/retype. It does not use `Ctrl+Shift+Left`, copy,
  paste, or clipboard;
- `Shift+Break`: selected-text layout conversion through the guarded clipboard
  backend;
- `Alt+Break`: selected-text case swap through the guarded clipboard backend.
- `Alt+Break` is intentionally skipped in Notepad and Win+R because those
  targets currently put Alt/menu or clipboard handling into an unreliable
  state.
- `Alt+Break` is lower priority than `Break`, `Shift+Break`, and clean
  `Left Ctrl`; failed hook-level Alt suppression attempts are documented in
  `RESULTS.md` and should not be reintroduced without a separate focused probe.

The typed-buffer `Break` path erases the current typed word with Backspace,
switches to the candidate layout, and retypes the candidate. It is intentionally
limited to the current unfinished word in this MVP; if the word was already
closed by Space/Enter/Tab, active replacement is skipped.

Typed-buffer character extraction uses the active target's Win32 HKL by default.
When this daemon itself changes layout through `Break` or clean `Left Ctrl`, it
keeps an internal per-window layout override for subsequent typed-buffer
decoding. This avoids at least one observed Notepad mismatch where
`GetKeyboardLayout` reported EN while the editor was accepting RU text.

For VS Code selected-text actions, copied text ending in a line break is rejected
as a likely empty-selection current-line copy. This is a conservative guard
against `editor.emptySelectionClipboard` corrupting text when `Shift+Break` or
`Alt+Break` is pressed without a selection.

Retype backend A/B:

```powershell
.\scripts\run-probe.ps1 -Background -TypedBuffer -Actions -TypedRetypeMethod unicode
.\scripts\run-probe.ps1 -Background -TypedBuffer -Actions -TypedRetypeMethod physical
```

Enable previous-word diagnostics for plain `Break`.
This sends `Ctrl+Shift+Left`, copies the selected previous word, then restores
the Unicode clipboard. It does not paste or transform text, but it does change
the editor selection.

```powershell
.\scripts\run-probe.ps1 -Background -CopyProbe -PreviousWordProbe
```

## Active Mode

Active mode is explicitly opt-in and still targets `Code.exe` by default. It
uses the same isolated worker-thread backend measured by the diagnostics.

```powershell
.\scripts\run-probe.ps1 -Background -Actions -CopyMethod ctrl-insert
```

Active behavior:

- `Break`: selects previous word, copies it, EN/RU layout-converts it, pastes it
  back. In VS Code notebook windows (`.ipynb`), this action is disabled by
  default because the current keyboard backend is unsafe there;
- `Shift+Break`: copies selected text, EN/RU layout-converts it, pastes it back;
- `Alt+Break`: copies selected text, swaps case, pastes it back.

Still not included:

- full clipboard preservation beyond Unicode text;
- non-`Code.exe` target validation.

Environment variables:

 - `RUSTY_WIN_LOCAL_TARGETS`: comma-separated process allowlist, default
  `Code.exe` for raw probe commands. `*` or `all` means every process except the
  denylist.
- `RUSTY_WIN_LOCAL_TARGET_DENYLIST`: comma-separated process denylist,
  default `mstsc.exe`.
- `RUSTY_WIN_LOCAL_COPY=1`: enable selected-text copy diagnostics.
- `RUSTY_WIN_LOCAL_PREVIOUS_WORD=1`: enable previous-word selection/copy
  diagnostics.
- `RUSTY_WIN_LOCAL_TYPED_BUFFER=1`: enable passive typed-buffer logging.
- `RUSTY_WIN_LOCAL_TYPED_TEXT=1`: include raw current/previous word text in
  typed-buffer logs. Use only in a temporary empty test file.
- `RUSTY_WIN_LOCAL_TYPED_RETYPE`: active typed-buffer retype backend:
  `unicode` or `physical`, default `unicode`.
- `RUSTY_WIN_LOCAL_LCTRL_TOGGLE=1`: enable clean `Left Ctrl` tap layout
  toggle.
- `RUSTY_WIN_LOCAL_ACTIONS=1`: enable active text replacement.
- `RUSTY_WIN_LOCAL_COPY_METHOD`: `ctrl-c`, `ctrl-insert`, or `both`.
- `RUSTY_WIN_LOCAL_NOTEBOOK_BREAK=1`: re-enable unsafe VS Code notebook
  `Break` previous-word probing.

For active mode, `both` resolves to `ctrl-insert`; `both` is intended for
diagnostics, not production behavior.
