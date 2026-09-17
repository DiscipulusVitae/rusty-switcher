<#
.SYNOPSIS
    Шаблон скрипта запуска Windows Local демона (rusty-win-local).
.DESCRIPTION
    Этот файл является примером/шаблоном. Скопируйте его в run-local.local.ps1
    и настройте под свои нужды. Файлы *.local.ps1 игнорируются git-ом.
#>

$ErrorActionPreference = "Stop"

# Определение корня проекта относительно пути скрипта
$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$ProjectRoot = Resolve-Path (Join-Path $ScriptDir "..\..")

Write-Host "[Local Daemon Startup] Корень проекта: $ProjectRoot" -ForegroundColor Cyan

# Путь к конфигурационному файлу
$ConfigPath = Join-Path $ProjectRoot "config\rusty-win-local.local.toml"
if (-not (Test-Path $ConfigPath)) {
    Write-Host "[WARNING] Файл конфигурации $ConfigPath не найден!" -ForegroundColor Yellow
    Write-Host "Создайте его на основе config\rusty-win-local.example.toml перед запуском." -ForegroundColor Yellow
    # Используем example в качестве fallback для демонстрации, но предупреждаем
    $ConfigPath = Join-Path $ProjectRoot "config\rusty-win-local.example.toml"
}

# Поиск исполняемого файла
$BinaryName = "rusty-win-local.exe"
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
    Write-Host "[ERROR] Бинарный файл $BinaryName не найден!" -ForegroundColor Red
    Write-Host "Пожалуйста, соберите проект с помощью:" -ForegroundColor Yellow
    Write-Host "  cargo build -p rusty-win-local --release" -ForegroundColor Yellow
    Write-Host "или выполните отдельный шаг переноса runtime-кода, если он нужен вашей установке." -ForegroundColor Yellow
    Exit 1
}

# Все параметры daily-use профиля (Targets, Denylist, CopyMethod, TypedRetype, LctrlToggle, TypedBuffer, Actions)
# рекомендуется настраивать в конфигурационном файле config\rusty-win-local.local.toml.
# Переменные окружения остаются поддержаны как override/debug fallback.

Write-Host "[Local Daemon Startup] Запуск бинарного файла: $DaemonBinary" -ForegroundColor Green
Write-Host "[Local Daemon Startup] Конфигурация: $ConfigPath" -ForegroundColor Green

# Запуск демона с передачей пути к конфигурации
& $DaemonBinary --config $ConfigPath
