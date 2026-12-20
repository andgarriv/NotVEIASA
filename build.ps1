# Compila NotVEIASA como un único .exe portable (sin instalador) en la carpeta `release`.
#
# Uso (desde PowerShell, en la carpeta del proyecto):
#   .\build.ps1              tests + clippy + release\NotVEIASA.exe
#   .\build.ps1 -SkipChecks  solo el .exe
#   .\build.ps1 -Installer   además, el instalador NSIS (opcional)
#
# Si PowerShell no deja ejecutar scripts:
#   powershell -ExecutionPolicy Bypass -File .\build.ps1

param([switch]$SkipChecks, [switch]$Installer)

$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot

function Assert-Command($name, $hint) {
    if (-not (Get-Command $name -ErrorAction SilentlyContinue)) {
        Write-Host "Falta '$name'. $hint" -ForegroundColor Red
        exit 1
    }
}

function Invoke-Step($title, [scriptblock]$action) {
    Write-Host "==> $title" -ForegroundColor Cyan
    & $action
    if ($LASTEXITCODE -ne 0) {
        Write-Host "Fallo en: $title" -ForegroundColor Red
        exit 1
    }
}

Assert-Command cargo 'Instala Rust desde https://rustup.rs (toolchain stable-msvc).'
Assert-Command npm 'Instala Node.js LTS: winget install OpenJS.NodeJS.LTS'

if (-not (Test-Path node_modules)) {
    Invoke-Step 'npm install' { npm install }
}
if (-not (Get-Command cargo-tauri -ErrorAction SilentlyContinue)) {
    Invoke-Step 'Instalar tauri-cli' { cargo install tauri-cli --version '^2' --locked }
}

if (-not $SkipChecks) {
    Push-Location src-tauri
    try {
        Invoke-Step 'cargo test' { cargo test }
        Invoke-Step 'cargo clippy' { cargo clippy --all-targets -- -D warnings }
    }
    finally {
        Pop-Location
    }
}

# `cargo tauri build` (y no `cargo build`) mete la interfaz dentro del .exe.
if ($Installer) {
    Invoke-Step 'cargo tauri build (exe + instalador)' { cargo tauri build }
}
else {
    Invoke-Step 'cargo tauri build (exe portable)' { cargo tauri build --no-bundle }
}

$release = Join-Path $PSScriptRoot 'release'
New-Item -ItemType Directory -Force $release | Out-Null
$exe = Join-Path $release 'NotVEIASA.exe'
Copy-Item 'src-tauri\target\release\NotVEIASA.exe' $exe -Force
Write-Host ''
Write-Host "Listo: $exe ($([math]::Round((Get-Item $exe).Length / 1MB, 1)) MB)" -ForegroundColor Green
if ($Installer) {
    $setup = Get-ChildItem 'src-tauri\target\release\bundle\nsis\*.exe' | Sort-Object LastWriteTime -Descending | Select-Object -First 1
    Write-Host "Instalador: $($setup.FullName)" -ForegroundColor Green
}
