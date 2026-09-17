# Скрипты Windows для Rusty Switcher

В этой директории содержатся скрипты запуска и управления Windows-демонами:
- `rusty-win-rdp` (RDP режим)
- `rusty-win-local` (локальный режим)

## Правила использования

1. **Не используйте абсолютные пути:**
   Все пути в скриптах должны быть относительными (относительно корня репозитория) или вычисляться динамически на основе местоположения самого скрипта.

2. **Запуск и настройка:**
   - Для настройки скопируйте `run-*.example.ps1` в `run-*.local.ps1` (например, `run-rdp.local.ps1`).
   - Локальные скрипты добавлены в `.gitignore`.
   - Запускайте `*.local.ps1` файлы для локального тестирования и работы.

3. **Автозапуск:**
   Не создавайте `.lnk` файлы и не модифицируйте Startup папку Windows (`Shell:Startup`) в рамках общих скриптов репозитория. Пользователь должен настраивать автозапуск самостоятельно.

---

## Runbook: Windows Startup cutover с setup repo на `<setup-repo>`

Предполагается, что оба демона (`rusty-win-local`, `rusty-win-rdp`) уже собраны через `cargo build -p <crate> --release`.

### Шаг 1. Собрать бинарные файлы

```powershell
# PowerShell в корне репозитория <setup-repo>
cargo build -p rusty-win-local --release
cargo build -p rusty-win-rdp --release
```

Выходные файлы окажутся в `target\release\`. Если `cargo` не настроен для MSVC, используйте `scripts\windows\build-rdp.ps1` в качестве справки по настройке окружения.

### Шаг 2. Создать файлы конфигурации TOML и локальные скрипты

Для настройки демонов используйте TOML-файлы в папке `config/` и локальные скрипты:

```powershell
# Скопируйте шаблоны конфигураций в локальные файлы (игнорируются git)
Copy-Item config\rusty-win-local.example.toml config\rusty-win-local.local.toml
Copy-Item config\rusty-win-rdp.example.toml config\rusty-win-rdp.local.toml

# Также скопируйте шаблоны скриптов запуска
Copy-Item scripts\windows\run-local.example.ps1 scripts\windows\run-local.local.ps1
Copy-Item scripts\windows\run-rdp.example.ps1 scripts\windows\run-rdp.local.ps1
```

### Шаг 3. Настройка параметров

Заполните созданные `*.local.toml` файлы реальными параметрами:
- Для локального режима (`config\rusty-win-local.local.toml`): настройте `allowlist`, `denylist`, `copy_method`, `enable_lctrl_toggle` и другие runtime-флаги.
- Для RDP-режима (`config\rusty-win-rdp.local.toml`): укажите параметры подключения к хелперу (хост, порт, токен авторизации, таймаут) и флаг `enable_lctrl_toggle`.

**Приоритет настроек:**
Если вам нужно временно переопределить параметр или запустить отладку, вы можете задать его через переменные окружения перед запуском скрипта. При конфликте действует приоритет:
1. Явные переменные окружения (env override).
2. Конфигурационный TOML-файл (`*.local.toml`).
3. Безопасные дефолты кода.

### Шаг 4. Остановить старые процессы

```powershell
# Остановить локальный демон
Get-Process -Name rusty-win-local -ErrorAction SilentlyContinue | Stop-Process -Force

# Остановить RDP демон
Get-Process -Name rusty-win-rdp -ErrorAction SilentlyContinue | Stop-Process -Force

# Остановить legacy процессы (если остались от старого setup repo)
Get-Process -Name windows-local-probe -ErrorAction SilentlyContinue | Stop-Process -Force
Get-Process -Name input-daemon-mvp -ErrorAction SilentlyContinue | Stop-Process -Force
```

### Шаг 5. Заменить ярлыки в Startup папке Windows

> **Важно:** этот шаг делается только вручную пользователем, не автоматически.

1. Откройте Shell: `Win+R` → `shell:startup` → Enter.
2. Удалите старые `.vbs` / `.lnk` ссылки, которые указывают на предыдущий setup repo.
3. Для silent startup создайте локальные `.vbs`-обёртки рядом со скриптами запуска. Файлы `*.local.vbs` игнорируются git-ом:
   ```vbscript
   ' scripts\windows\run-local.local.vbs
   Set WshShell = CreateObject("WScript.Shell")
   WshShell.Run "powershell.exe -NoProfile -ExecutionPolicy Bypass -File ""<setup-repo>\scripts\windows\run-local.local.ps1""", 0, False
   Set WshShell = Nothing
   ```
   ```vbscript
   ' scripts\windows\run-rdp.local.vbs
   Set WshShell = CreateObject("WScript.Shell")
   WshShell.Run "powershell.exe -NoProfile -ExecutionPolicy Bypass -File ""<setup-repo>\scripts\windows\run-rdp.local.ps1""", 0, False
   Set WshShell = Nothing
   ```
4. Создайте или обновите Startup ярлыки так, чтобы они запускали `wscript.exe` с аргументом на нужный `*.local.vbs`, а не напрямую `powershell.exe`.
5. Проверьте свойства ярлыка: путь должен указывать на `<setup-repo>`, а не на старый путь разработчика.

### Шаг 6. Верификация

```powershell
# Убедиться, что запущенные процессы берутся из <setup-repo>
Get-Process -Name rusty-win-local -ErrorAction SilentlyContinue | Format-Table Id, ProcessName, Path
Get-Process -Name rusty-win-rdp   -ErrorAction SilentlyContinue | Format-Table Id, ProcessName, Path
```

В столбце `Path` ожидается `<setup-repo>\target\release\...`. Старые пути найдёте через:

```powershell
rg -n "C:\\Users\\<developer>|<machine-name>|192\\.168\\.|<dev-token>" <setup-repo>\scripts\windows
# Должен вернуть пустой результат.
```

Legacy процессы не должны оставаться запущенными:

```powershell
Get-Process -Name windows-local-probe -ErrorAction SilentlyContinue
# Должно вернуть пустой результат (только если процесс действительно запущен появится строка).

Get-Process -Name input-daemon-mvp -ErrorAction SilentlyContinue
# Должно вернуть пустой результат.
```

Если по каким-то причинам старые ярлыки не удалось заменить сразу, оставьте только новые и удалите старые на следующем этапе — не оставляйте две пары параллельно.
