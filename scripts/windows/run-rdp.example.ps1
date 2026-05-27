<#
.SYNOPSIS
    Шаблон скрипта запуска RDP-демона Rusty Switcher (rusty-win-rdp).
.DESCRIPTION
    Этот файл является примером/шаблоном. Скопируйте его в run-rdp.local.ps1
    и настройте под свои нужды. Файлы *.local.ps1 игнорируются git-ом.
    Скрипт не содержит реальных значений URL/токена — используйте
    локальные переменные окружения или *.local.ps1 файл.
#>

$ErrorActionPreference = "Stop"

# Определение корня проекта относительно пути скрипта
$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$ProjectRoot = Resolve-Path (Join-Path $ScriptDir "..\..")

Write-Host "[RDP Daemon Startup] Kor' proekta: $ProjectRoot" -ForegroundColor Cyan

# === Конфигурация RDP-демона ===
# Рекомендуется настраивать все параметры (URL хелпера, токен авторизации, таймаут, enable_lctrl_toggle)
# в конфигурационном файле config\rusty-win-rdp.local.toml.
# Переменные окружения (RUSTY_WIN_RDP_LAYOUT_HELPER_URL, RUSTY_WIN_RDP_LAYOUT_HELPER_TOKEN и др.)
# остаются доступны как override/debug fallback, но не требуются скриптом принудительно.

# === Put' k konfiguratsionnomu fajlu ===
$ConfigPath = Join-Path $ProjectRoot "config\rusty-win-rdp.local.toml"
if (-not (Test-Path $ConfigPath)) {
    Write-Host "[WARNING] Konfiguratsionnyj fajl $ConfigPath ne naiden!" -ForegroundColor Yellow
    Write-Host "Sozdayte ego na osnove config\rusty-win-rdp.example.toml." -ForegroundColor Yellow
    # Ispl'zuem example v kachestve fallback dlya demonstracii, no preduprezhdaem
    $ConfigPath = Join-Path $ProjectRoot "config\rusty-win-rdp.example.toml"
}

# === Poisk ispolnjaemogo fajla ===
$BinaryName = "rusty-win-rdp.exe"
$SearchPaths = @(
    (Join-Path $ProjectRoot "target\release\$BinaryName"),
    (Join-Path $ProjectRoot "target\debug\$BinaryName")
)

$DaemonBinary = $null
foreach ($path in $SearchPaths) {
    if (Test-Path $path) {
        $DaemonBinary = $path
        break
    }
}

if ($null -eq $DaemonBinary) {
    Write-Host "[ERROR] Binarnyj fajl $BinaryName ne naiden!" -ForegroundColor Red
    Write-Host "Pora snachala sobrat' proekt:" -ForegroundColor Yellow
    Write-Host "  cargo build -p rusty-win-rdp --release" -ForegroundColor Yellow
    Write-Host "ili ispol'zujte scripts\windows\build-rdp.ps1." -ForegroundColor Yellow
    Exit 1
}

Write-Host "[RDP Daemon Startup] Zapusk: $DaemonBinary" -ForegroundColor Green
Write-Host "[RDP Daemon Startup] Konfiguraciya: $ConfigPath" -ForegroundColor Green

# === Zapusk demona ===
& $DaemonBinary --config $ConfigPath
