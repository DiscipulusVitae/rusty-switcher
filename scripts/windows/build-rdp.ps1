param(
    [switch] $Release
)

$ErrorActionPreference = "Stop"

# Определение корня проекта относительно пути скрипта
$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$ProjectRoot = Resolve-Path (Join-Path $ScriptDir "..\..")

Write-Host "[RDP Daemon Build] Попытка сборки напрямую через cargo..." -ForegroundColor Cyan

$CargoArgs = @("build", "-p", "rusty-win-rdp")
if ($Release) {
    $CargoArgs += "--release"
}

# 1. Попытка собрать напрямую в текущем окружении
Push-Location $ProjectRoot
$BuildSuccess = $false
try {
    & cargo $CargoArgs
    $BuildSuccess = $true
}
catch {
    Write-Host "[RDP Daemon Build] Прямая сборка завершилась ошибкой. Пробуем настроить окружение MSVC..." -ForegroundColor Yellow
}
finally {
    Pop-Location
}

if ($BuildSuccess) {
    Write-Host "[RDP Daemon Build] Сборка успешно завершена!" -ForegroundColor Green
    Exit 0
}

# 2. Если прямая сборка не сработала, ищем MSVC окружение
$VsInstallations = @(
    "C:\Program Files\Microsoft Visual Studio\2022\Enterprise",
    "C:\Program Files\Microsoft Visual Studio\2022\Professional",
    "C:\Program Files\Microsoft Visual Studio\2022\Community",
    "C:\Program Files\Microsoft Visual Studio\2022\BuildTools",
    "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools",
    "C:\Program Files (x86)\Microsoft Visual Studio\2019\Enterprise",
    "C:\Program Files (x86)\Microsoft Visual Studio\2019\Professional",
    "C:\Program Files (x86)\Microsoft Visual Studio\2019\Community",
    "C:\Program Files (x86)\Microsoft Visual Studio\2019\BuildTools"
)

$VsRoot = $null
foreach ($path in $VsInstallations) {
    if (Test-Path $path) {
        $VsRoot = $path
        break
    }
}

if ($null -eq $VsRoot) {
    Write-Error "Не удалось найти установленную версию Visual Studio или Build Tools в стандартных директориях."
    Exit 1
}

$MsvcRoot = Join-Path $VsRoot "VC\Tools\MSVC"
if (-not (Test-Path $MsvcRoot)) {
    Write-Error "Директория MSVC не найдена по пути: $MsvcRoot"
    Exit 1
}

$MsvcVersion = Get-ChildItem -LiteralPath $MsvcRoot -Directory |
    Sort-Object Name -Descending |
    Select-Object -First 1

if (-not $MsvcVersion) {
    Write-Error "Компилятор MSVC не найден в $MsvcRoot"
    Exit 1
}

$SdkRoots = @(
    "C:\Program Files (x86)\Windows Kits\10",
    "C:\Program Files\Windows Kits\10"
)

$SdkRoot = $null
foreach ($path in $SdkRoots) {
    if (Test-Path (Join-Path $path "Lib")) {
        $SdkRoot = $path
        break
    }
}

if ($null -eq $SdkRoot) {
    Write-Error "Windows SDK Kits не найден."
    Exit 1
}

$SdkVersion = Get-ChildItem -LiteralPath (Join-Path $SdkRoot "Lib") -Directory |
    Sort-Object Name -Descending |
    Select-Object -First 1

if (-not $SdkVersion) {
    Write-Error "Библиотеки Windows SDK не найдены в $SdkRoot\Lib"
    Exit 1
}

Write-Host "[RDP Daemon Build] Найдена VS: $VsRoot" -ForegroundColor Cyan
Write-Host "[RDP Daemon Build] Использование MSVC версии: $($MsvcVersion.Name)" -ForegroundColor Cyan
Write-Host "[RDP Daemon Build] Использование SDK версии: $($SdkVersion.Name)" -ForegroundColor Cyan

# Сохранение старых переменных
$OldPath = $env:PATH
$OldInclude = $env:INCLUDE
$OldLib = $env:LIB

# Настройка переменных окружения для MSVC
$env:PATH = @(
    (Join-Path $MsvcVersion.FullName "bin\Hostx64\x64")
    (Join-Path $SdkRoot "bin\$($SdkVersion.Name)\x64")
    $env:PATH
) -join ";"

$env:INCLUDE = @(
    (Join-Path $MsvcVersion.FullName "include")
    (Join-Path $SdkRoot "Include\$($SdkVersion.Name)\ucrt")
    (Join-Path $SdkRoot "Include\$($SdkVersion.Name)\um")
    (Join-Path $SdkRoot "Include\$($SdkVersion.Name)\shared")
    (Join-Path $SdkRoot "Include\$($SdkVersion.Name)\winrt")
    (Join-Path $SdkRoot "Include\$($SdkVersion.Name)\cppwinrt")
) -join ";"

$env:LIB = @(
    (Join-Path $MsvcVersion.FullName "lib\x64")
    (Join-Path $SdkRoot "Lib\$($SdkVersion.Name)\ucrt\x64")
    (Join-Path $SdkRoot "Lib\$($SdkVersion.Name)\um\x64")
) -join ";"

# Запуск cargo build с настроенным окружением
Push-Location $ProjectRoot
try {
    & cargo $CargoArgs
    Write-Host "[RDP Daemon Build] Сборка с окружением MSVC завершена успешно!" -ForegroundColor Green
}
finally {
    Pop-Location
    # Восстановление окружения
    $env:PATH = $OldPath
    $env:INCLUDE = $OldInclude
    $env:LIB = $OldLib
}
