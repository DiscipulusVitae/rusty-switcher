# Публичная поверхность (Public Surface)

Документ описывает стратегию публикации репозитория `rusty-switcher`, определяет состав публичных и внутренних файлов, а также фиксирует правила очистки (scrub) и аудита перед публикацией.

## 1. Стратегия публикации

Для предотвращения утечки чувствительных данных, содержащихся в истории коммитов (абсолютные пути разработчиков, имена хостов и т.д.), принята стратегия **curated orphan/squash public branch**:

- Публичный репозиторий создаётся как **orphan branch** (ветка без истории предыдущих коммитов).
- В публичную ветку переносится только одобренный набор файлов (Public File Set).
- Вся внутренняя инфраструктура разработки (задачи, отчёты, тесты агентов, конфигурация Kilo/Antigravity) исключается.

---

## 2. Разделение файлов (File Sets)

### 2.1 Public File Set (переносятся в публичную ветку)
В состав публичного релиза входят исходный код, документация пользователя, примеры конфигураций и скрипты запуска:

- `crates/` — исходный код всех компонентов (`rusty-switcher-core`, `rusty-win-rdp`, `rusty-win-local`, `ubuntu-layout-helper`).
- `config/` — только шаблоны конфигурационных файлов (`*.example.toml`, `README.md`).
- `docs/` — ключевая архитектурная и пользовательская документация:
  - `docs/RUSTY_SWITCHER.md`
  - `docs/ARCHITECTURE_OPTIONS.md`
  - `docs/RUNBOOK.ru.md`
  - `docs/PUBLICATION_POLICY.md`
  - `docs/PUBLIC_SURFACE.md` (этот документ)
  - `docs/REVIEWER_GUIDE.md` (техническое руководство для ревьюера)
  - `docs/RESUME_CLAIMS.md` (evidence-backed resume claims)
- `scripts/` — скрипты сборки и запуска для Windows и Ubuntu.
- `Cargo.toml`, `Cargo.lock` — конфигурация сборки Cargo workspace.
- `README.md`, `README.en.md` — описание проекта на русском и английском языках.
- `.gitignore`, `.gitattributes` — системные файлы Git.
- `.github/` — конфигурация CI workflow для автоматической проверки кода.

### 2.2 Internal-only File Set (остаются только во внутреннем репозитории)
Исключаются из публикации:

- `tasks/` — исторические отчёты о задачах, содержащие machine-specific пути и имена хостов.
- `.agents/` — правила, инструкции и навыки (skills) для AI-агентов.
- `tools/` — локальные обёртки для AI-инструментов (agy, kilo, gemini).
- `tests/` — тесты инфраструктуры агентов.
- `AGENTS.md` — руководство по onboarding для AI-агентов.
- `kilo.jsonc` — конфигурация Kilo CLI.
- `.prompts/` — Jupyter/IPython ноутбуки и промпты для LLM.
- `.kilo/`, `.agy/`, `.gemini/` — локальные директории логов и кэша агентов.

---

## 3. Правила очистки (Scrub Rules)

Перед созданием публичной ветки к файлам из **Public File Set** применяются следующие правила:

1. **Замена токенов в документах**: bare `dev-token` заменяется на нейтральный плейсхолдер `<dev-token>`.
2. **Замена machine-specific путей**: пути вида `A:\rusty-switcher` или домашние директории разработчика заменяются на `<setup-repo>` или `<redacted-user-home>`.
3. **Локальные файлы**: проверяется отсутствие любых локальных файлов `.env`, `*.local.toml`, `*.local.ps1`, `*.local.vbs` в списке отслеживаемых файлов (`git ls-files`).

---

## 4. Docker decision

Docker намеренно не входит в Public File Set и не является требованием к публикации.

Причина: ключевое поведение `rusty-switcher` зависит от host OS features, которые контейнер не демонстрирует осмысленно:

- Windows Raw Input и low-level keyboard hooks;
- foreground window / process filtering;
- RDP client targeting через `mstsc.exe`;
- clipboard timing и synthetic keystroke behavior;
- GNOME input sources и D-Bus / `gdbus` на стороне Ubuntu.

Публичная проверка проекта должна опираться на:

- `cargo fmt --check`;
- `cargo test --workspace`;
- `.github/workflows/ci.yml` для portable checks;
- `docs/REVIEWER_GUIDE.md` для быстрого technical review;
- `docs/RUNBOOK.ru.md` для ручного OS-specific smoke testing.

Docker не является пропущенным deliverable для этого repo. Для backend-проектов вроде `family-recipe` Docker Compose может быть полезным demo/runtime proof, но для `rusty-switcher` он создаёт ложное ожидание контейнерной воспроизводимости OS-level behavior.

---

## 5. Повторный аудит (Audit Commands)

Для проверки кандидата публичной ветки (public branch candidate) необходимо выполнить следующие команды:

```bash
# 1. Убедиться в отсутствии незакоммиченных изменений
git status --short

# 2. Проверить список отслеживаемых файлов на отсутствие внутренних директорий
git ls-files | grep -E "^(tasks/|tests/|tools/|.agents/|AGENTS.md|kilo.jsonc)"

# 3. Сканирование на наличие приватных данных и bare-токенов
git grep -n -E "Legion-Y7000|C:\\Users\\D|/home/d|Bearer [^<}]|UBUNTU_LAYOUT_HELPER_TOKEN=dev-token|token = \"[^<][^\"]+\"" -- .

# 4. Проверка корректности форматирования и тестов в коде
cargo fmt --check
cargo test --workspace
```

> [!NOTE]
> Допускаются только unit-test fixtures (`crates/ubuntu-layout-helper/src/main.rs`) и разрешённые примеры в `docs/PUBLICATION_POLICY.md`.
