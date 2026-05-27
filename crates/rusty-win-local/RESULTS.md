# Windows Local Probe Results

Date: 2026-05-01

## Implementation

Created a separate diagnostic Rust crate:

```text
tasks/alternative_PuntoSwitcher/rust-daemon-probe/windows-local-mode
```

This intentionally does not modify the stable Ubuntu RDP production-candidate
daemon.

Implemented:

- Raw Input + `WH_KEYBOARD_LL` probe;
- default target filter: `Code.exe`;
- active window logging:
  - hwnd;
  - thread id;
  - pid;
  - process name;
  - title;
  - active thread HKL/lang id;
- Break-family classification:
  - `Break` -> `previous_word`;
  - `Shift+Break` -> `convert_selection_layout`;
  - `Alt+Break` -> `swap_selection_case`;
  - Ctrl chords and Shift+Alt are rejected as unmapped;
- optional selected-text copy diagnostics;
- optional previous-word selection/copy diagnostics;
- optional copy method comparison:
  - `Ctrl+C`;
  - `Ctrl+Insert`;
  - both.

Safety behavior:

- no paste;
- no transform;
- no text replacement;
- Unicode clipboard is saved/restored around copy diagnostics;
- previous-word diagnostics are opt-in because they change editor selection.

## Copy Probe Iteration

Initial selected-text copy diagnostics started on Break-family keydown and
failed because Shift/Alt were still physically held:

```text
copy_probe_failed ... modifiers did not release within 700 ms
```

The probe was changed to classify on keydown but run diagnostics on Break keyup.
The repeated test still showed that Shift/Alt can remain down after Break keyup
long enough to exceed the original local timeout. The local diagnostic timeout
was therefore increased to `2500 ms`, and failure logs now include the final
modifier snapshot.

This does not change the RDP daemon. It only documents that local Windows mode
must treat modifier release as part of the action scheduling problem, not as a
fixed short sleep.

With `2500 ms`, selected-text copy succeeded in VS Code for `Shift+Break`:

```text
copy_probe_ok intent=convert_selection_layout method=ctrl-c chars=70
timings_ms=wait_modifiers:1086,clear:1,send:20,wait_clipboard:0,restore:1,total:1108

copy_probe_ok intent=convert_selection_layout method=ctrl-c chars=8
timings_ms=wait_modifiers:1159,clear:1,send:19,wait_clipboard:1,restore:1,total:1181
```

The copy operation itself is fast. The measured delay is dominated by waiting
for the physical modifier to be released. This means the local backend should
schedule copy after modifier release, and perceived latency will depend on the
user's key-release timing unless a non-keyboard copy backend is found.

`Alt+Break` was not present in that successful log segment and still needs its
own copy diagnostic pass.

Copy-method comparison then showed one useful signal, but the comparison logic
needed cleanup:

```text
method=ctrl-c      chars=0 empty=1 changed_seq=0 wait_clipboard:1509 total:2597
method=ctrl-insert chars=9 empty=0 changed_seq=1 wait_clipboard:0    total:1519
```

This suggests `Ctrl+Insert` may be a better local copy chord for VS Code, but
the first implementation waited for modifier release separately for every copy
method. The probe was changed so modifier release is waited once per action,
then copy methods are compared after the same release point.

The next log confirmed the user did press `Alt+Break`, but only the low-level
hook saw it while the Raw Input message loop was blocked by a long copy
diagnostic from the previous `Shift+Break`:

```text
hook_break_down ... LA=1,A=1
hook_break_up   ... LA=1,A=1
```

No Raw Input `intent=swap_selection_case` appeared for that `Alt+Break`.
The probe was changed so copy diagnostics run in a worker thread and the Raw
Input message loop remains free. This is diagnostic-probe architecture only;
the stable RDP daemon is unchanged.

After moving diagnostics to a worker thread, both selected-text actions were
captured correctly in VS Code:

```text
intent=convert_selection_layout
method=ctrl-c      chars=13 wait_modifiers:208 send:20 wait_clipboard:0 total:22
method=ctrl-insert chars=13 wait_modifiers:208 send:20 wait_clipboard:0 total:21

intent=swap_selection_case
method=ctrl-c      chars=13 wait_modifiers:55 send:24 wait_clipboard:0 total:25
method=ctrl-insert chars=13 wait_modifiers:55 send:19 wait_clipboard:0 total:20
```

Conclusion for selected-text copy in VS Code:

- `Alt+Break` detection is viable when the Raw Input loop is not blocked.
- `Ctrl+C` and `Ctrl+Insert` both work in the clean worker-thread probe.
- In this run, the practical latency was dominated by modifier-release timing,
  not clipboard arrival.
- `Ctrl+Insert` was slightly faster in send/total timing, but not enough to
  justify choosing it solely from this small sample. It remains a useful
  fallback candidate.

Plain `Break` previous-word diagnostics also succeeded in VS Code:

```text
intent=previous_word
method=ctrl-c      chars=15 wait_modifiers:0 select_previous:89 send:28 wait_clipboard:38 total:157
method=ctrl-insert chars=15 wait_modifiers:0 select_previous:81 send:20 wait_clipboard:34 total:136
```

This makes local VS Code diagnostics good enough to try an explicitly opt-in
active backend in the separate `windows-local-mode` crate. It should still
start with `Code.exe` only.

## Active Backend MVP

Added an explicitly opt-in active mode to the separate `rusty-win-local`
crate:

```powershell
.\scripts\run-probe.ps1 -Background -Actions -CopyMethod ctrl-insert
```

Behavior:

- `Break`: select previous word, copy, EN/RU transform, paste;
- `Shift+Break`: copy selected text, EN/RU transform, paste;
- `Alt+Break`: copy selected text, swap case, paste.

Safety boundaries:

- default remains diagnostics-only;
- target allowlist still defaults to `Code.exe`;
- stable RDP daemon remains unchanged;
- clipboard restore is still Unicode text only;
- Windows layout switching is not implemented in this local mode yet;
- `both` copy method resolves to `ctrl-insert` in active mode.

## Verification

Build/test checks:

```text
cargo test
4 passed

.\scripts\build.ps1
Finished `dev` profile [unoptimized + debuginfo]
```

The stable RDP daemon files were not changed.

## First Manual Test Plan

Run passive logging first:

```powershell
cd <setup-repo>\tasks\alternative_PuntoSwitcher\rust-daemon-probe\windows-local-mode
.\scripts\run-probe.ps1 -Background
```

In VS Code editor text area, press:

- `Break`;
- `Shift+Break`;
- `Alt+Break`;
- `Ctrl+Break`;
- `Shift+Alt+Break`.

Expected:

- Break-family events are logged only when foreground process is `Code.exe`;
- active window metadata and layout snapshot are present;
- no text is changed.

If classification is correct, run selected-text copy diagnostics:

```powershell
.\scripts\run-probe.ps1 -Background -CopyProbe
```

Select text in a normal VS Code editor, then press:

- `Shift+Break`;
- `Alt+Break`.

Expected:

- `copy_probe_ok` includes copied char count;
- timing fields show where local delay is spent;
- clipboard is restored.

If selected-text copy diagnostics are stable, run previous-word diagnostics:

```powershell
.\scripts\run-probe.ps1 -Background -CopyProbe -PreviousWordProbe
```

Type a wrong-layout word in a normal VS Code editor and press `Break`.

Expected:

- previous word becomes selected;
- `copy_probe_ok` includes copied char count;
- no paste/replacement occurs.

## Active Backend First Smoke

First active smoke with `-Actions -CopyMethod ctrl-insert` showed selected-text conversion worked, but plain `Break` previous-word correction pasted the converted word before the original wrong word instead of replacing it. Log reported success, so the issue is likely selection preservation during the local previous-word copy/paste sequence, not text transform. Next A/B test: active mode with `Ctrl+C` copy method.

The same previous-word insertion-before-original behavior reproduced with
`Ctrl+C`, so the problem is not the selected copy chord. It is a local VS Code
selection preservation issue after the previous-word copy path.

The user then clarified that the converted and original text were separated by
a newline from the beginning. That points to the physical local `Break` key
reaching VS Code and causing editor behavior before the daemon action completes.
Unlike the RDP path, local Windows mode can suppress the physical key through
`WH_KEYBOARD_LL`.

The active local mode was changed to handle Break-family shortcuts in the
low-level hook and return non-zero for target `Code.exe` Break events, so the
physical `Break` should not reach VS Code. The earlier delete-after-paste
workaround was removed because suppression should be tested first.

Suppression worked according to the hook log, but newline plus old text still
appeared. The log showed `chars=7` for a five-character wrong-layout word,
which means the local notebook/editor copy path can include CR/LF or other
surrounding whitespace in the previous-word selection. The active `Break` path
now trims control/whitespace around the copied previous-word text before
transforming it, then deletes the original word to the right after paste. This
remains local VS Code behavior, not RDP behavior.

A later notebook-cell test showed the active previous-word path can copy a large
fragment rather than one word (`chars=67`, `chars=115`). Active `Break` now
aborts when the normalized previous-word text contains internal whitespace,
control characters, or exceeds `48` chars. The delete strategy was also changed
from visible per-character `Delete` after paste to a single `Ctrl+Delete`
before paste.

The invalid-fragment guard initially left the `Ctrl+Shift+Left` selection active,
so repeated `Break` appeared to jump between words. The abort path now collapses
the invalid previous-word selection to the right before returning without paste.

Known issue after the collapse fix:

- In VS Code notebook cells, invalid `Break` attempts can still visibly select a
  word, move the caret to the beginning of that word, then move one character
  right.
- Logs show the action is safely aborted with
  `copied action text is empty after normalization`, so the text is not mutated.
- This is still poor UX and should be revisited after refactoring. A likely
  product fix is to avoid `Ctrl+Shift+Left` in notebook cells unless a safer
  text range backend is available, or to move to a VS Code extension/API
  backend for editor/notebook buffers.

## Refactor Pass

Date: 2026-05-02

Split the original `src/main.rs` monolith without intentional behavior changes.
The stable RDP daemon remains untouched.

Current module layout:

```text
src/main.rs          message loop, hook/raw input wiring
src/actions.rs       diagnostic workers and active text actions
src/active_window.rs foreground hwnd/process/title/layout inspection
src/clipboard.rs     CF_UNICODETEXT clipboard save/read/write/restore
src/config.rs        environment flags, target allowlist, copy method config
src/input_state.rs   Break pending-state storage
src/keyboard.rs      Break classification, modifiers, SendInput helpers
src/logging.rs       timestamped structured probe logs
src/transforms.rs    EN/RU keyboard layout transform and case swap
src/types.rs         shared structs/enums
src/util.rs          small formatting/time helpers
```

Verification:

```text
cargo test
5 passed

.\scripts\build.ps1
Finished dev build

git diff --check
ok
```

Largest source files after the split:

```text
actions.rs 445
main.rs    441
```

## Notebook Abort Collapse Probe

Date: 2026-05-02

After the refactor, changed only the invalid `Break` abort cleanup path for
VS Code local mode:

- previous behavior: invalid previous-word copy used plain `Right` to collapse
  the selection;
- new behavior: invalid previous-word copy uses `Ctrl+Right` to collapse toward
  the end of the word.

Reason: in VS Code notebook cells, plain `Right` visually collapsed the
selection near the beginning of the selected word and advanced one character.
`Ctrl+Right` is a targeted probe to restore closer to the original post-word
caret position without changing the successful replacement path.

Verification:

```text
cargo test
5 passed

.\scripts\build.ps1
Finished dev build
```

Manual retest after focused-hwnd/layout/Alt cleanup:

- `Shift+Break` with selected text works well and fast; no language popup was
  observed in that successful path;
- `Alt+Break` with selected text works after moving `Esc` cleanup before
  copy/paste;
- `Alt+Break` without selected text is unsafe because VS Code can copy the
  current line when there is no selection (`editor.emptySelectionClipboard`
  behavior), so the daemon cannot treat a non-empty copy as proof of selection;
- `Break` still corrects some words but remains unsafe in notebook cells:
  repeated use can fail to change the intended word, can show the language
  popup, and can leave selection/caret artifacts or extra characters.

Important log fact:

```text
focus=0x3407A8 focus_class="Chrome_WidgetWin_1"
```

`GetGUIThreadInfo` reports only the top-level Electron/Chromium window for the
VS Code notebook. There is no deeper Win32 text-edit hwnd to target with
messages. This limits what the Windows keyboard-simulation backend can make
reliable for notebook/editor buffers.

Current product conclusion:

- keep the working selected-text paths as a narrow probe;
- treat local `Break` previous-word in VS Code notebook as unsafe until a deeper
  backend exists;
- likely deeper backend for VS Code is a small VS Code extension/API bridge that
  can read and replace editor/notebook selections directly, instead of relying
  on `Ctrl+Shift+Left`, clipboard, and layout hotkeys.

Implemented safety gate:

- in active mode, plain `Break` is skipped by default for VS Code notebook
  windows (`.ipynb` in the title);
- the physical Break is still suppressed, so the notebook should not receive a
  stray Break key;
- override for experiments:

```powershell
$env:RUSTY_WIN_LOCAL_NOTEBOOK_BREAK = "1"
```

Selected-text `Shift+Break` and `Alt+Break` remain enabled.

Manual verification of the safety gate:

- plain `Break` in a VS Code notebook produced no visible action, no language
  popup, and no artifacts;
- log shows `local_action_skipped_unsafe_notebook_break` while the physical
  Break key is still suppressed;
- selected-text `Shift+Break` works;
- selected-text `Alt+Break` works.

This is the current safe Windows-local notebook behavior.

Manual test still needed:

```powershell
.\scripts\run-probe.ps1 -Background -Actions -CopyMethod ctrl-c
```

In a VS Code notebook cell, press plain `Break` in the previously problematic
position. Expected: if the copied fragment is invalid, text is still not
mutated, and the caret should return closer to the end of the selected word
instead of ending at word-start plus one character.

## Local Layout And Alt Cleanup Probe

Date: 2026-05-02

Manual test after the abort-collapse probe showed:

- `Alt+Break` case swap could work only intermittently; the VS Code notebook
  cell sometimes lost focus;
- `Shift+Break` converted selected text but did not switch the Windows layout
  to the converted result;
- plain `Break` could correct a word, but subsequent invalid attempts still
  selected the edge word and moved the caret;
- the Windows language popup appeared briefly.

Log facts:

- text actions reported `local_action_ok` for many `Alt+Break` events, so the
  intermittent user-visible failure is likely an Alt/menu focus side effect
  rather than transform failure;
- `Shift+Break` reported `target_layout=en|ru`, but no local layout setter was
  implemented yet;
- the active thread layout changed between `0x0419` and `0x0409` during tests
  even without an explicit setter, which is consistent with the `Ctrl+Shift`
  part of `Ctrl+Shift+Left` triggering the user's Windows input-language
  hotkey.

Implemented next probes:

- after successful layout conversion, set the foreground Windows layout to the
  conversion result through `LoadKeyboardLayoutW`, `ActivateKeyboardLayout`, and
  `WM_INPUTLANGCHANGEREQUEST`;
- after `Alt+Break`, send `Esc` as a targeted cleanup to clear Alt/menu focus
  state after paste.

Still unresolved:

- the previous-word backend still uses `Ctrl+Shift+Left`, which can conflict
  with the user's Windows `Ctrl+Shift` layout hotkey and can still cause the
  language popup. A deeper previous-word selection backend is needed if this
  remains unacceptable.

Manual retest showed the first local layout probe was not enough:

- `Break` still corrected only the first word, then fell into the invalid
  selection/caret movement path;
- `Shift+Break` still converted text but did not reliably switch the effective
  typing layout;
- `Alt+Break` still produced focus flicker and did not visibly complete for the
  user, despite `local_action_ok` in logs;
- the language popup still appeared.

Log facts from that run:

- the explicit layout setter returned `layout_set=ok`;
- the next hook event did show the active thread HKL change after some actions,
  but the user-visible typing layout was still not reliable;
- `Alt+Break` reached `local_action_ok`, so the remaining issue is likely Alt
  menu/focus state before copy/paste, not transform logic.

Implemented next probes:

- inspect/log the focused hwnd/class for the active GUI thread with
  `GetGUIThreadInfo`;
- send `WM_INPUTLANGCHANGEREQUEST` through `SendMessageTimeoutW` to both the
  foreground hwnd and the focused hwnd;
- send `Esc` immediately after Alt is released and before copy/paste for the
  `Alt+Break` case-swap path, instead of cleaning up only after paste.

Verification:

```text
cargo test
5 passed

.\scripts\build.ps1
Finished dev build
```

## Typed Buffer Passive Probe

Date: 2026-05-03

Implemented the first passive/dry-run typed-buffer backend for Windows-local
mode. This is intentionally not an active erase/retype backend yet.

Added:

- source audit notes at
  `tasks/alternative_PuntoSwitcher/researcher/260502_Punto_alternatives_opensource_Windows/SOURCE_AUDIT.md`;
- local ignored vendor clones under
  `tasks/alternative_PuntoSwitcher/researcher/vendor/`;
- `RUSTY_WIN_LOCAL_TYPED_BUFFER=1`;
- `RUSTY_WIN_LOCAL_TYPED_TEXT=1` for raw text logging in an empty manual
  test file;
- `run-probe.ps1 -TypedBuffer`;
- `run-probe.ps1 -TypedBuffer -TypedText`.

Behavior:

- typed-buffer capture runs from `WH_KEYBOARD_LL`, not Raw Input;
- it only updates for allowlisted foreground targets;
- it uses the active foreground thread HKL and `ToUnicodeEx` with
  no-keyboard-state-change flag (`wFlags = 4`);
- keyboard state is built from `GetAsyncKeyState`, following the source audit
  finding that `GetKeyboardState` is not reliable inside a low-level hook
  thread;
- synthetic daemon input is ignored through the existing synthetic marker/window
  guard;
- Backspace pops the current word;
- Space/Enter/Tab close the current word;
- mouse button down events reset the buffer through a minimal `WH_MOUSE_LL`
  hook that is installed only when typed-buffer mode is enabled;
- navigation/destructive keys and Ctrl/Alt chords reset the buffer;
- by default logs only text shape/length, not raw text.

`Break` behavior in typed-buffer mode:

- for allowlisted targets, physical Break is suppressed;
- plain `Break` logs `typed_break_dry_run`;
- it reports previous/current word shape, conversion candidate shape, target
  layout, changed flag, and planned erase length;
- if `RUSTY_WIN_LOCAL_TYPED_TEXT=1` is set, logs raw word/candidate text;
- it does not select, copy, paste, erase, or mutate text;
- `Shift+Break` and `Alt+Break` are suppressed and logged as
  `typed_break_ignored` in this passive mode.

Verification:

```text
cargo test
7 passed
```

Manual smoke still needed:

```powershell
.\scripts\run-probe.ps1 -Background -TypedBuffer -TypedText
```

Target: `Code.exe` editing a normal empty `.txt`, not a notebook cell.

Manual smoke result:

- log file:
  `logs/rusty-win-local-20260503-134322.log`;
- stderr log was empty;
- target was `Code.exe` editing `typed-buffer-smoke.txt`;
- EN/RU text was captured from `WH_KEYBOARD_LL` with the expected active HKL;
- `руддщ` produced dry-run candidate `hello` and `target_layout=en`;
- `ghbdtn` produced dry-run candidate `привет` and `target_layout=ru`;
- `hellx` + Backspace + `o` left the buffer as `hello`;
- `one two` dry-run used `two`, not `one two`;
- `Shift+Break` was suppressed and logged as
  `typed_break_ignored intent=convert_selection_layout`;
- `Alt+Break` was suppressed and logged as
  `typed_break_ignored intent=swap_selection_case`;
- mouse clicks reset the buffer;
- Ctrl/Alt chords reset the buffer;
- no copy/paste/action path was enabled.

Conclusion:

- passive typed-buffer probe is good enough to move to the next planned step:
  typed-buffer `Break` dry-run without raw-text logging by default, then active
  erase/retype A/B in the same plain `.txt` target.

## Active Typed-Buffer Break MVP

Date: 2026-05-03

Implemented the first active typed-buffer `Break` path for Windows-local mode.
This remains inside the separate `windows-local-mode` crate; the stable RDP
daemon is unchanged.

Activation:

```powershell
.\scripts\run-probe.ps1 -Background -TypedBuffer -Actions -TypedText
```

Retype backend A/B:

```powershell
.\scripts\run-probe.ps1 -Background -TypedBuffer -Actions -TypedRetypeMethod unicode
.\scripts\run-probe.ps1 -Background -TypedBuffer -Actions -TypedRetypeMethod physical
```

Behavior:

- only plain `Break` is active in typed-buffer mode;
- `Shift+Break` and `Alt+Break` stay suppressed/logged as ignored in this mode;
- the action uses the current typed word from the buffer;
- it does not use `Ctrl+Shift+Left`, copy, paste, or clipboard;
- it checks that the foreground target did not change before mutation;
- it sets the target Windows layout before mutation;
- it erases the buffered word with `Backspace`;
- `unicode` retypes through `SendInput(KEYEVENTF_UNICODE)`;
- `physical` retypes through `VkKeyScanExW` plus physical key events under the
  target layout;
- synthetic input is still marked and ignored by the typed buffer.

MVP limitation:

- active replacement currently requires `current_word`; if the word was already
  closed by Space/Enter/Tab, the action logs
  `typed_action_skipped_after_boundary` and does not mutate text. This avoids
  guessing how many separator characters must be erased.

Manual smoke result in `Code.exe` with a normal `.txt`:

- user reported all requested checks passed;
- `руддщ` + `Break` using `unicode` became `hello`;
- `ghbdtn` + `Break` using `unicode` became `привет`;
- the same core checks passed with `physical`;
- continuing to type after correction preserved the expected result layout;
- `руддщ ` + `Break` skipped without text mutation;
- no Windows language popup was reported.

Both background `rusty-win-local` processes left from the smoke run were
stopped before committing.

## Hybrid Windows-Local Profile

Date: 2026-05-03

Implemented the first combined daily-use candidate for `Code.exe` normal `.txt`
targets:

```text
Break       -> typed-buffer erase/retype
Shift+Break -> guarded selected-text layout conversion
Alt+Break   -> guarded selected-text case swap
```

Important boundary:

- plain `Break` still does not use `Ctrl+Shift+Left`, copy, paste, or
  clipboard;
- `Shift+Break` and `Alt+Break` intentionally continue to use the selected-text
  clipboard backend;
- in VS Code, selected-text actions now reject copied text ending in `CR/LF` as
  a likely `editor.emptySelectionClipboard` current-line copy. This protects the
  no-selection case at the cost of rejecting some selected full-line/multiline
  cases until a deeper selection API exists.

Manual smoke result:

- user reported all requested checks passed;
- `руддщ` + `Break` -> `hello`;
- selected `руддщ` + `Shift+Break` -> `hello`;
- selected `Hello` + `Alt+Break` -> `hELLO`;
- `Alt+Break` without selection did not mutate text;
- `Shift+Break` without selection did not mutate text;
- no Windows language popup was reported.

The background `rusty-win-local` process from the smoke run was stopped
before committing.

## Local Profile Scripts

Date: 2026-05-03

Added convenience scripts for the current Windows-local hybrid daily-use
candidate:

```powershell
.\scripts\run-local-profile.ps1
.\scripts\status-local-profile.ps1
.\scripts\stop-local-profile.ps1
```

Defaults:

- targets: `*`;
- target denylist: `mstsc.exe`;
- typed retype backend: `unicode`;
- clean `Left Ctrl` tap layout toggle: enabled by default in
  `run-local-profile.ps1`;
- raw typed text logging: disabled;
- active behavior: `Break` through typed-buffer, `Shift+Break` / `Alt+Break`
  through guarded selected-text clipboard backend.

Safety behavior:

- `run-local-profile.ps1` refuses to start if a `rusty-win-local` process is
  already running from this workspace;
- RDP remains excluded through the default `mstsc.exe` denylist;
- `stop-local-profile.ps1` stops only `rusty-win-local` processes whose path
  is under this workspace;
- `status-local-profile.ps1` reports matching processes and the latest log/error
  log paths.

Manual matrix recorded in `README.md`:

- VS Code `.txt`;
- Notepad after target expansion;
- Chrome textarea after target expansion;
- Telegram/input app after target expansion;
- negative cases: no-selection `Shift/Alt+Break`, `Break` after boundary, and
  CR/LF full-line/multiline selection guard.

Script smoke:

- `status-local-profile.ps1` on a clean state reported `Running=False`;
- `run-local-profile.ps1` started one background `rusty-win-local` process;
- latest log confirmed:
  - `target processes: *`;
  - `target denylist: mstsc.exe`;
  - `active actions: enabled`;
  - `typed buffer: enabled`;
  - `typed text logging: disabled`;
  - `typed retype method: unicode`;
- `stop-local-profile.ps1` stopped the matching process;
- final status reported `Running=False`.

## Local Profile Wildcard Targets

Date: 2026-05-03

Expanded the local profile from `Code.exe` to all local Windows processes except
RDP:

- `run-local-profile.ps1` now defaults to `-Targets "*"`; raw `run-probe.ps1`
  diagnostics still default to `Code.exe`;
- `RUSTY_WIN_LOCAL_TARGET_DENYLIST` defaults to `mstsc.exe`;
- the target matcher treats `*` and `all` as wildcard allowlist values, then
  applies the denylist first;
- unit tests cover wildcard behavior and the preserved raw-probe default.

Script smoke:

- `run-local-profile.ps1` started one background process;
- latest log confirmed:
  - `target processes: *`;
  - `target denylist: mstsc.exe`;
  - `typed text logging: disabled`;
- `stop-local-profile.ps1` stopped the matching process;
- final status reported `Running=False`.

## Local Left Ctrl Toggle

Date: 2026-05-03

Added local Windows `Left Ctrl` layout toggle to the hybrid profile:

- enabled by default in `run-local-profile.ps1`;
- can be disabled with `run-local-profile.ps1 -NoLctrlToggle`;
- raw probe commands do not enable it unless
  `RUSTY_WIN_LOCAL_LCTRL_TOGGLE=1` is set explicitly;
- only a clean left-Ctrl tap toggles layout;
- any `Ctrl+key`, mouse click, or other keydown while left Ctrl is held cancels
  the candidate;
- the daemon does not suppress the physical Ctrl key, so normal Ctrl shortcuts
  remain available;
- layout toggling uses the same local `set_active_window_layout` path as
  Break/Shift+Break result layout setting.

Also changed `Alt+Break` cleanup to send `Esc` after the action as well as
before copy. This targets the observed Notepad menu focus side effect where
`Файл` could remain selected after physical Alt release.

Manual smoke needed:

- clean `Left Ctrl` toggles EN/RU in VS Code, Notepad, and common text fields;
- `Ctrl+C`, `Ctrl+V`, `Ctrl+A`, `Ctrl+S`, and `Ctrl+Left/Right` do not toggle;
- `Alt+Break` in Notepad no longer leaves `Файл` selected.

Script smoke:

- `run-local-profile.ps1` started one background process;
- latest log confirmed:
  - `target processes: *`;
  - `target denylist: mstsc.exe`;
  - `left ctrl toggle: enabled`;
  - `typed text logging: disabled`;
- `stop-local-profile.ps1` stopped the matching process;
- final status reported `Running=False`.

## Daily-Use Feedback Fixes

Date: 2026-05-03

Manual feedback:

- clean `Left Ctrl` toggled correctly;
- `Break` did not work in Notepad, while `Shift+Break` did;
- `Alt+Break` could close/cancel Telegram Desktop, Chrome rename fields, and
  the Win+R dialog;
- `Alt+Break` in Notepad could leave `Файл` selected.

Log finding for Notepad:

```text
typed_action_skipped_after_boundary current_chars=0 previous_chars=0
proc="Notepad.exe" title="*ntcnbv — Блокнот"
```

Root cause:

- typed-buffer target identity included the foreground window title;
- Windows 11 Notepad title can change with the edited text/tab state;
- title changes reset the typed buffer before `Break`.

Fixes:

- typed-buffer target identity no longer includes `title`; it uses hwnd,
  focused hwnd, pid, and thread id;
- global `Alt+Break` `Esc` cleanup was removed because `Esc` cancels rename
  fields, dialogs, and chats;
- Alt menu cleanup is now limited to `Notepad.exe`.

Manual retest needed:

- Notepad: type wrong-layout word, press `Break`;
- Notepad: selected `Alt+Break` should not leave `Файл` selected;
- Telegram Desktop: selected `Alt+Break` should swap case and not close chat;
- Chrome rename field: `Alt+Break` should not cancel rename;
- Win+R: `Alt+Break` should not close the dialog.

Follow-up Notepad log finding:

- `Break` could succeed but leave the typed-buffer `current_word` as the
  replacement via `typed_buffer_replaced`;
- subsequent typing appended to that replacement in the internal buffer;
- the next `Break` then acted on a synthetic combined word, not just the newly
  typed fragment.

Fix:

- after successful active typed-buffer `Break`, clear current/previous words and
  log `typed_buffer_reset reason=typed_action_success`;
- this makes repeated `Break` after a correction a no-op until the user types a
  fresh word.

Retest after this follow-up:

- Notepad `Break`: still strange/broken;
- Notepad selected `Alt+Break`: worse than before, as if physical Alt remained
  held and menu mode stayed active;
- Telegram Desktop selected `Alt+Break`: OK, no chat close;
- Chrome rename field `Alt+Break`: OK, rename was not cancelled;
- Win+R `Alt+Break`: does not work; Windows plays the impossible-action sound,
  but the dialog no longer closes.

Immediate conclusion:

- do not keep experimenting by adding more global `Esc`/Alt cleanup;
- Notepad needs app-specific handling or exclusion for `Alt+Break`;
- Win+R likely cannot use the current selected-text clipboard backend for
  `Alt+Break`;
- Notepad `Break` needs deeper investigation with raw text logging or a
  Notepad-specific backend because the typed-buffer plan/action logs can report
  success while visible behavior is wrong.

Rollback/workaround until fixed:

- if daily use is needed before the next debugging pass, avoid `Alt+Break` in
  Notepad and Win+R;
- consider running local profile narrowly against apps that already passed:
  VS Code, Telegram Desktop, Chrome normal chat/text fields;
- keep RDP excluded through `mstsc.exe` denylist.

Applied follow-up:

- removed the remaining Notepad-only `Esc` cleanup from `Alt+Break`; global and
  app-specific `Esc` cleanup is now out of the active path;
- added an explicit selected-text action skip for `Alt+Break` in Notepad and
  Win+R (`explorer.exe` + title `Выполнить` + focused `Edit`) instead of
  waiting for clipboard timeout or trying to repair Alt/menu state;
- added a per-window internal layout override after daemon-owned layout changes
  (`Break`, clean `Left Ctrl`) and made typed-buffer character extraction prefer
  that override over raw `GetKeyboardLayout`;
- reason: latest Notepad log showed typed-buffer decoding `hello` from raw EN
  HKL while Notepad title already showed visible RU text `руддщ`; this is a
  layout-source mismatch, not only an erase/retype issue;
- `typed_buffer_push` now logs `effective_hkl=...` only when the override
  differs from the raw active-window HKL.

Verification:

```text
cargo test
.\scripts\build.ps1
```

Result:

- `cargo test`: 11 passed;
- build: passed without warnings.

Manual retest needed:

- Notepad after clean `Left Ctrl` to RU: type physical `hello`, press `Break`;
  expected visible correction to `hello` and log `typed_buffer_push` as
  Cyrillic/effective HKL mismatch before action;
- Notepad selected `Alt+Break`: expected no replacement attempt and no
  clipboard timeout; menu behavior may still depend on native Notepad Alt
  handling, but daemon no longer sends `Esc`;
- Win+R selected `Alt+Break`: expected skip/no clipboard timeout;
- Telegram/Chrome selected `Alt+Break`: should remain working.

Manual retest feedback:

- Notepad `ghbdtn` + `Break`: user saw `пр` first and then remaining letters
  one by one;
- log shows the daemon sent the whole `привет` action successfully in 99 ms,
  then Notepad title updates lagged through `*пр`, `*прив`, `*привет`;
- current interpretation: Notepad D2D/RichEdit paints/updates this path in
  chunks, while the daemon action itself is not partial;
- Notepad `Alt+Break`: skip alone was insufficient because Notepad still saw
  the native Alt key as standalone menu activation;
- Win+R `Alt+Break`: skip produced no visible action, as intended, but native
  Alt gating is still needed generally.

Applied follow-up for Alt, attempt 1:

- added a hook-level Alt gate in typed-buffer mode;
- Alt keydown was deferred for target windows;
- this was too aggressive: manual feedback showed `Alt+Break` and normal
  `Alt+F` stopped reacting in tested apps.

Applied follow-up for Alt, attempt 2:

- removed Alt keydown deferral/replay;
- normal Alt keydown now passes through;
- after an observed `Alt+Break` chord, only the matching Alt-up is suppressed;
- goal: keep normal Alt shortcuts working while preventing standalone Alt/menu
  activation after the Break chord.

Manual retest feedback for Alt attempts:

- attempt 1: `Alt+Break` and normal `Alt+F` produced no reaction in tested apps;
- attempt 2: `Alt+F` still produced no reaction, `Alt+Break` caused stuck/native
  Alt state across Notepad, Win+R, Chrome/Telegram, and VS Code;
- selected-text case swap did not run under the hook-level Alt gates.

Decision:

- reverted hook-level Alt gating completely;
- keep the previous best state: no global `Esc`, no Alt suppression, explicit
  skip for Notepad and Win+R, and working selected-text `Alt+Break` only in
  apps where the guarded clipboard backend naturally supports it;
- `Alt+Break` is less valuable than `Break`, `Shift+Break`, and clean
  `Left Ctrl`, so do not block the local profile on this feature.

Known issue:

- `Alt+Break` is not production-safe as a universal local-mode shortcut;
- Notepad/Win+R are explicitly skipped;
- Telegram/Chrome may work, but any future universal fix needs a separate
  focused probe and must verify normal Alt shortcuts such as `Alt+F`.

Final user feedback before compaction:

- `Ctrl+Alt+S` in Notepad worked;
- there may simply be no useful native Alt shortcuts in the tested Notepad
  context;
- `Shift+Break` works as before;
- Notepad `Break` still visibly behaves strangely (`ghbdtn` + `Break` first
  shows `пр`);
- Notepad is accepted as non-blocking for now;
- VS Code, Chrome, and Telegram are good enough for daily work;
- current implementation is considered sufficient for use;
- project name chosen: Rusty Switcher.

Verification:

```text
cargo test
.\scripts\build.ps1
```

Result:

- `cargo test`: 11 passed;
- build: passed without warnings.

Manual retest needed:

- normal Alt shortcut sanity check, for example `Alt+F` in Notepad, should open
  the menu again after reverting the Alt gates;
- Telegram/Chrome selected `Alt+Break` can be smoke-tested as best-effort only;
- Notepad/Win+R `Alt+Break` remain known issues and should not be treated as
  blockers for the local profile.
