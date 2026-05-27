# Resume Claims: Rusty Switcher

Дата: 2026-05-27  
Repo: `rusty-switcher`

## Назначение документа

Этот документ связывает публичную поверхность `rusty-switcher` с честными формулировками для резюме и технического reviewer path.

`rusty-switcher` — **secondary portfolio proof**, а не главный карьерный центр. Основная роль проекта в резюме: показать Rust/Cargo discipline, low-level Windows integration, cross-OS helper boundary, RDP-aware debugging и аккуратную operational discipline.

## Рекомендуемый resume bullet

```md
Rusty Switcher — Rust workspace for Windows ↔ Ubuntu-over-RDP keyboard workflow automation: Win32 Raw Input / low-level keyboard hooks, RDP-aware process filtering, GNOME layout helper via D-Bus/gdbus, shared EN/RU transform core, CI-backed unit tests and manual smoke-test runbook discipline.
```

Короткая версия:

```md
Rusty Switcher — Rust/Cargo workspace for Windows ↔ Ubuntu-over-RDP keyboard automation, combining Win32 keyboard hooks, RDP-aware filtering, a GNOME/D-Bus helper, shared text-transform core and documented smoke-test discipline.
```

## Evidence-backed claims

### Claim 1 — Rust workspace with shared pure core and profile-specific binaries

Формулировка:

```md
Built a Rust Cargo workspace with shared pure layout-transformation logic and separate binaries for RDP-Ubuntu, Windows-local and Ubuntu helper paths.
```

Что подтверждает:

- `Cargo.toml` — workspace members:
  - `crates/rusty-switcher-core`
  - `crates/rusty-win-rdp`
  - `crates/rusty-win-local`
  - `crates/ubuntu-layout-helper`
- `crates/rusty-switcher-core/src/lib.rs` — shared EN/RU transform, target detection, swap-case and previous-word cleanup logic.
- `docs/ARCHITECTURE_OPTIONS.md` — staged architecture rationale: separate binaries with shared modules instead of premature single-binary unification.

Не overclaim:

- не писать, что это production-ready library для широкого external reuse;
- не писать, что все OS-specific paths полностью covered by automated tests.

### Claim 2 — Low-level Windows input handling and RDP-aware filtering

Формулировка:

```md
Implemented Windows-side keyboard workflow daemons using Win32 Raw Input / low-level keyboard hooks, foreground process filtering and RDP-aware separation between `mstsc.exe` and local Windows apps.
```

Что подтверждает:

- `crates/rusty-win-rdp/src/main.rs` — RDP Windows daemon path, `mstsc.exe` targeting, Raw Input / hook handling, helper sync boundary.
- `crates/rusty-win-local/` — Windows-local daemon and explicit separation from RDP profile.
- `docs/RUSTY_SWITCHER.md` — product lines: RDP-Ubuntu and Windows Local.
- `docs/ARCHITECTURE_OPTIONS.md` — rationale for keeping RDP/local profiles separated until soak testing is mature.

Не overclaim:

- не писать kernel/driver-level tooling;
- не писать universal keyboard switcher / Punto Switcher replacement;
- не писать, что CI validates live hook behavior.

### Claim 3 — Cross-OS helper boundary and operational discipline

Формулировка:

```md
Designed a cross-OS boundary where the Windows daemon delegates Ubuntu layout changes to a lightweight GNOME helper, with token-guarded local HTTP interaction, runbook-based manual smoke checks and rollback procedures.
```

Что подтверждает:

- `crates/ubuntu-layout-helper/src/main.rs` — Ubuntu/GNOME helper path, HTTP endpoint, token check, GNOME/D-Bus/gdbus integration.
- `docs/RUNBOOK.ru.md` — manual smoke, safe run/stop/rollback procedure.
- `docs/REVIEWER_GUIDE.md` — external reviewer path and explicit split between machine-check and OS-specific manual smoke.
- `.github/workflows/ci.yml` — CI minimum for portable checks.

Не overclaim:

- не писать Dockerized demo;
- не писать cloud/backend service;
- не писать that manual smoke is fully automated.

## Claims to avoid

Не использовать в резюме или public README:

- production-ready end-user product;
- universal Punto Switcher replacement;
- deep Rust expert;
- kernel-mode / driver-level Windows tooling;
- Docker/Kubernetes/cloud-native relevance;
- CI covers live Windows keyboard hooks, RDP window matching, GNOME switching or clipboard timing races;
- one-command containerized demo.

## Public-review positioning

Recommended framing:

```md
A focused developer workflow utility showing low-level systems integration and operational discipline, not a general-purpose desktop product.
```

Для резюме проект должен идти после основного `family-recipe` / LLM backend portfolio block:

```text
Selected additional project / Systems automation / Developer tooling
```

## Reviewer path

Для быстрой проверки reviewer'у или AI-agent'у достаточно:

1. `README.en.md`
2. `docs/REVIEWER_GUIDE.md`
3. `Cargo.toml`
4. `crates/rusty-switcher-core/src/lib.rs`
5. `crates/rusty-win-rdp/src/main.rs`
6. `crates/rusty-win-local/`
7. `crates/ubuntu-layout-helper/src/main.rs`
8. `docs/ARCHITECTURE_OPTIONS.md`
9. `docs/RUNBOOK.ru.md`
10. `.github/workflows/ci.yml`

## Verification note

Portable validation:

```bash
cargo fmt --check
cargo test --workspace
```

OS-specific validation remains manual smoke territory and is documented in `docs/RUNBOOK.ru.md`.

Docker is intentionally a non-goal for this repository because the important behavior depends on host OS input hooks, foreground windows, RDP client state, clipboard timing and GNOME/D-Bus integration.
