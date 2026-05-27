# Runbook: Rusty Switcher Windows daemon + Ubuntu helper

Краткая памятка для ручного запуска, остановки и тестов двухкомпонентной схемы с использованием безопасной конфигурации.

## Подготовка конфигурации

Перед запуском скопируйте шаблоны конфигураций и настройте локальные параметры:

```powershell
# В корне репозитория на Windows
Copy-Item config/rusty-win-rdp.example.toml config/rusty-win-rdp.local.toml
Copy-Item config/rusty-win-local.example.toml config/rusty-win-local.local.toml
Copy-Item config/ubuntu-layout-helper.example.toml config/ubuntu-layout-helper.local.toml

# Или на Ubuntu
cp config/ubuntu-layout-helper.example.toml config/ubuntu-layout-helper.local.toml
```

Отредактируйте созданные файлы `*.local.toml` и впишите туда ваши реальные значения (хосты, порты, токены). Они игнорируются git-ом и не будут закоммичены.

## Ubuntu Helper

Helper должен работать на Ubuntu стороне как user systemd service.

### Настройка службы
Для генерации и установки службы выполните скрипт:
```bash
# Скопируйте шаблон скрипта
cp scripts/ubuntu/setup-service.example.sh scripts/ubuntu/setup-service.local.sh
chmod +x scripts/ubuntu/setup-service.local.sh

# Запустите его (он автоматически подставит пути из вашей конфигурации)
./scripts/ubuntu/setup-service.local.sh
```

### Управление службой

Проверить статус:

```bash
systemctl --user status ubuntu-layout-helper.service --no-pager
```

Смотреть live logs:

```bash
journalctl --user -u ubuntu-layout-helper.service -f
```

Остановить:

```bash
systemctl --user stop ubuntu-layout-helper.service
```

Запустить:

```bash
systemctl --user start ubuntu-layout-helper.service
```

Проверить, что порт слушается (например, 8765):

```bash
ss -ltnp | grep 8765
```

## Windows Checks

Проверить хелпер по сетевому имени хоста (рекомендуется для автоопределения IP при переключении LAN/WiFi). Реальные значения параметров `<ubuntu-host>` и `<dev-token>` должны соответствовать настроенным в `config/rusty-win-rdp.local.toml`:

```powershell
Invoke-RestMethod -Uri 'http://<ubuntu-host>:<helper-port>/health' -TimeoutSec 3

$headers = @{ Authorization = 'Bearer <dev-token>' }
Invoke-RestMethod -Headers $headers -Uri 'http://<ubuntu-host>:<helper-port>/layout' -TimeoutSec 3
```

Если по сетевому имени хост недоступен, проверить статические IP-адреса:

```powershell
# Если подключен по WiFi
Invoke-RestMethod -Uri 'http://<ubuntu-wifi-ip>:<helper-port>/health' -TimeoutSec 3
# Если подключен по LAN
Invoke-RestMethod -Uri 'http://<ubuntu-lan-ip>:<helper-port>/health' -TimeoutSec 3
```

Проверить ручное переключение через API:

```powershell
$headers = @{ Authorization = 'Bearer <dev-token>' }
Invoke-RestMethod -Method Post -Headers $headers -Uri 'http://<ubuntu-host>:<helper-port>/layout/ru' -TimeoutSec 3
Invoke-RestMethod -Method Post -Headers $headers -Uri 'http://<ubuntu-host>:<helper-port>/layout/en' -TimeoutSec 3
```

## Windows Daemon

Перед тестами не запускать одновременно:

- сторонние конфликтующие хук-клиенты и менеджеры раскладки;
- несколько копий демонов.

Проверить запущенные процессы:

```powershell
Get-Process | Where-Object {
    $_.ProcessName -match '^(rusty-win-rdp|rusty-win-local)$'
} | Select-Object ProcessName,Id,Path
```

Остановить запущенные демоны:

```powershell
Get-Process -Name rusty-win-rdp -ErrorAction SilentlyContinue | Stop-Process
Get-Process -Name rusty-win-local -ErrorAction SilentlyContinue | Stop-Process
```

### Сборка и запуск демона с использованием скриптов

Перед запуском соберите RDP-демон с помощью скрипта сборки:
```powershell
# Сборка RDP-демона (автоматически находит MSVC / Windows SDK при необходимости)
.\scripts\windows\build-rdp.ps1
```

Скопируйте шаблон запуска:
```powershell
Copy-Item scripts/windows/run-rdp.example.ps1 scripts/windows/run-rdp.local.ps1
Copy-Item scripts/windows/run-local.example.ps1 scripts/windows/run-local.local.ps1
```

Отредактируйте `*.local.ps1` при необходимости (например, настроив дополнительные переменные, такие как `RUSTY_WIN_RDP_TITLE_EXTRA` для кастомного матчинга заголовка RDP-окна), а затем запустите:
```powershell
# Запуск RDP-демона
.\scripts\windows\run-rdp.local.ps1

# Запуск локального демона
.\scripts\windows\run-local.local.ps1
```

Посмотреть последний лог (путь к логам настраивается в параметре `log_dir` конфигурационного файла):
```powershell
$log = Get-ChildItem <log-dir> -Filter 'daemon-*.log' |
    Sort-Object LastWriteTime -Descending |
    Select-Object -First 1 -ExpandProperty FullName
Get-Content -LiteralPath $log -Tail 120
```


## Manual Test Checklist

Rusty Switcher / основной путь:

- `Break`: предыдущее слово конвертируется, Ubuntu layout становится layout результата.
- `Shift+Break`: выделенный текст конвертируется, Ubuntu layout становится layout результата.
- `Alt+Break`: выделенный текст меняет case, Ubuntu layout не меняется.

`Left Ctrl` toggle:

- clean `Left Ctrl` tap: layout должен переключиться.
- fast `Ctrl+C`: layout не должен переключиться.
- fast `Ctrl+V`: layout не должен переключиться.
- fast `Ctrl+A`: layout не должен переключиться.
- `Ctrl+Shift+P`: layout не должен переключиться.
- удержание `Left Ctrl` дольше окна tap: layout не должен переключиться.
- смена фокуса во время удержания `Left Ctrl`: layout не должен переключиться.

Если есть false positive на обычных Ctrl-командах, выключите переключение по Left Ctrl в конфигурационном файле (`enable_lctrl_toggle = false` в секции `[daemon]`) или временно переопределите через переменную окружения перед запуском:

```powershell
# Для RDP-демона:
$env:RUSTY_WIN_RDP_ENABLE_LCTRL_TOGGLE = "0"

# Для локального демона:
$env:RUSTY_WIN_LOCAL_LCTRL_TOGGLE = "0"
```
