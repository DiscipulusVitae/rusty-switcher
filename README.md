# Rusty Switcher

English: [README.en.md](README.en.md) | Гид для ревьюера: [REVIEWER_GUIDE.md](docs/REVIEWER_GUIDE.md)

Rusty Switcher — системная Rust-утилита для клавиатурного workflow в связке Windows ↔ Ubuntu over RDP.

> [!IMPORTANT]
> **Утилита для разработчиков**: Проект является специализированным инструментом для workflow разработчика (focused developer workflow utility), а не универсальным коробочным продуктом для конечных пользователей. Он оптимизирован под гибридное рабочее место: Windows в качестве основной ОС и гостевая Ubuntu через RDP (`mstsc.exe`).

Проект решает практическую инженерную задачу: сохранить надежное EN/RU-переключение раскладки, конвертацию уже набранного текста и обработку горячих клавиш в смешанном окружении Windows + Ubuntu over RDP, не ломая стандартные горячие клавиши IDE (`Ctrl+C`, `Ctrl+V`, `Ctrl+Shift+P`) и не конфликтуя с другими hook-клиентами.

---

## Почему это важно для Backend / Application разработчиков

Хотя Rusty Switcher является локальной утилитой, проект демонстрирует инженерные подходы, критичные для системной и бэкенд-разработки:
* **Низкоуровневая интеграция с ОС**: Прямая работа с Win32 API Raw Input и low-level keyboard hooks (`WH_KEYBOARD_LL`) на Rust для эффективной и неблокирующей обработки системных событий.
* **Сетевое взаимодействие между ОС**: Синхронизация раскладки Windows и GNOME Shell через легковесный REST-сервис (с Bearer token авторизацией), управляющий раскладкой Linux через шину DBus.
* **Асинхронность и предотвращение Race Conditions**: Успешное решение проблем таймингов при эмуляции клавиатурного ввода, сохранении и восстановлении буфера обмена.
* **Инженерная культура и предсказуемость**: Использование строго валидируемых профилей конфигурации `.toml`, режимов сухой проверки (dry-run), детального руководства по развертыванию и чек-листов ручного тестирования.

---

## Быстрая проверка (Machine-Check)

Эти команды запускаются в CI (`.github/workflows/ci.yml`) для быстрой автоматической проверки корректности кода и форматирования при каждом коммите:

```bash
# Проверка форматирования
cargo fmt --check

# Запуск модульных тестов (unit tests) во всем workspace
cargo test --workspace
```

> [!NOTE]
> В CI выполняются только быстрые статические проверки и модульные тесты (unit tests), не требующие окружения Windows/RDP/GNOME. Специфичное поведение перехватчиков ввода (keyboard hooks), взаимодействие с RDP-окнами и переключение раскладок GNOME проверяются исключительно в рамках ручного тестирования (manual smoke) согласно [инструкции](docs/RUNBOOK.ru.md).

> [!NOTE]
> Docker намеренно не используется. Ключевое поведение зависит от host OS keyboard hooks, foreground-window/RDP targeting, таймингов буфера обмена и управления GNOME input sources; эти сценарии нельзя осмысленно продемонстрировать внутри контейнера. Для portable validation используются Cargo-проверки выше, для OS-specific поведения — manual smoke по runbook.

---

## Что показывает проект

* **Архитектура Cargo Workspace**: Разделение чистой логики конвертации набранного текста и специфичных для ОС/профилей демонов на отдельные крейты.
* **RDP-Aware фильтрация**: Разделение демонов — RDP-демон обслуживает только `mstsc.exe`, а локальный демон явно исключает `mstsc.exe`, исключая двойной перехват хуков.
* **Интеграция с Linux GNOME**: Легковесный хелпер раскладки на Ubuntu, взаимодействующий с GNOME input sources через `gdbus` / DBus.
* **Алгоритмы трансформации текста**: Общая библиотека для конвертации раскладки слова по границам ввода, изменения регистра (case-swap) и обработки clipboard-сценариев.
* **Чек-лист ручного тестирования**: Структурированный ручной smoke-тест для выявления ложных срабатываний и конфликтов с IDE-командами.
* **AI-Agent разработка**: Проект спроектирован и реализован по схеме Architect → Coder → Tester (*правила адаптеров и инструкции находятся во внутреннем файле `AGENTS.md`, исключенном из публичной ветки*).

---

## Архитектура проекта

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

## Что посмотреть ревьюеру (Technical Reviewer Path)

Для быстрого ознакомления (60-90 секунд) рекомендуется изучить следующие файлы:

1. [`docs/REVIEWER_GUIDE.md`](docs/REVIEWER_GUIDE.md) — Англоязычный гид для ревьюера с детальным техническим обзором.
2. [`crates/rusty-switcher-core/src/lib.rs`](crates/rusty-switcher-core/src/lib.rs) — Чистая логика перевода раскладки и unit-тесты.
3. [`crates/rusty-win-rdp/src/main.rs`](crates/rusty-win-rdp/src/main.rs) — Перехватчик Win32 Raw Input/хуков и клиент сетевой синхронизации.
4. [`crates/ubuntu-layout-helper/src/main.rs`](crates/ubuntu-layout-helper/src/main.rs) — Сервер управления раскладкой Ubuntu через DBus API.
5. [`crates/rusty-win-local/`](crates/rusty-win-local/) — Демон для локальных Windows-приложений с typed-buffer логикой.
6. [`docs/ARCHITECTURE_OPTIONS.md`](docs/ARCHITECTURE_OPTIONS.md) — Описание архитектурных альтернатив и обоснование отказа от преждевременного слияния бинарников.
7. [`docs/RUNBOOK.ru.md`](docs/RUNBOOK.ru.md) — Руководство по тестированию, запуску и восстановлению системы.

---

## Ограничения проекта

* **Не конечный продукт**: Отсутствуют инсталляторы, автозапуск служб и GUI-настройки. Настройка производится вручную через файлы `.toml`.
* **Раздельные бинарные файлы**: Профили RDP и Windows Local намеренно собираются в отдельные исполняемые файлы для минимизации взаимных сбоев на этапе обкатки.
* **Тайминги буфера обмена**: Операции над выделенным текстом зависят от скорости отклика буфера обмена ОС, для защиты от гонок используются настраиваемые задержки.
* **Эксклюзивность хуков**: Во время тестов не должны запускаться другие менеджеры раскладки и глобальные перехватчики клавиатуры.
* **Без Docker-демо**: Docker является non-goal, потому что важное поведение зависит от host OS input hooks, foreground windows, состояния RDP-клиента, таймингов clipboard и GNOME/D-Bus integration.

---

## Подробная документация

* [Product lines and current status](docs/RUSTY_SWITCHER.md)
* [Architecture options and decisions](docs/ARCHITECTURE_OPTIONS.md)
* [Runbook (Russian)](docs/RUNBOOK.ru.md)
* [Publication policy & File Sets](docs/PUBLIC_SURFACE.md)
