# Compila la app de Android como un único .apk firmado en la carpeta `release`.
#
# Uso (desde PowerShell, en la carpeta del proyecto):
#   .\build-android.ps1              tests + clippy + release\NotVEIASA.apk
#   .\build-android.ps1 -SkipChecks  solo el .apk
#
# Necesita el JDK 17 y el SDK y el NDK de Android. Si no están definidas JAVA_HOME, ANDROID_HOME y
# NDK_HOME, los busca en %LOCALAPPDATA%\Android (jdk-17 y Sdk). Ver «Para desarrollo» en el README.
#
# La primera vez crea la clave de firma en %USERPROFILE%\.android\notveiasa. Guarda una copia: sin
# ella no se pueden publicar actualizaciones (habría que desinstalar la app para instalar otra).

param([switch]$SkipChecks)

$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot

function Stop-Build($message) {
    Write-Host $message -ForegroundColor Red
    exit 1
}

function Invoke-Step($title, [scriptblock]$action) {
    Write-Host "==> $title" -ForegroundColor Cyan
    & $action
    if ($LASTEXITCODE -ne 0) { Stop-Build "Fallo en: $title" }
}

$android = Join-Path $env:LOCALAPPDATA 'Android'
if (-not $env:JAVA_HOME) { $env:JAVA_HOME = Join-Path $android 'jdk-17' }
if (-not $env:ANDROID_HOME) { $env:ANDROID_HOME = Join-Path $android 'Sdk' }
if (-not $env:NDK_HOME) {
    $ndk = Get-ChildItem (Join-Path $env:ANDROID_HOME 'ndk') -Directory -ErrorAction SilentlyContinue |
        Sort-Object { [version]$_.Name } -Descending | Select-Object -First 1
    if ($ndk) { $env:NDK_HOME = $ndk.FullName }
}
$keytool = Join-Path $env:JAVA_HOME 'bin\keytool.exe'
if (-not (Test-Path $keytool)) { Stop-Build "No hay un JDK en $env:JAVA_HOME." }
if (-not (Test-Path (Join-Path $env:ANDROID_HOME 'platforms'))) { Stop-Build "No hay un SDK de Android en $env:ANDROID_HOME." }
if (-not $env:NDK_HOME -or -not (Test-Path $env:NDK_HOME)) { Stop-Build 'Falta el NDK de Android.' }

if (-not (Test-Path node_modules)) {
    Invoke-Step 'npm install' { npm install }
}
Invoke-Step 'Destinos de Rust para Android' { rustup target add aarch64-linux-android armv7-linux-androideabi }

$keyFolder = Join-Path $env:USERPROFILE '.android\notveiasa'
$keyStore = Join-Path $keyFolder 'notveiasa.jks'
$keyConfig = Join-Path $keyFolder 'keystore.properties'
if (-not (Test-Path $keyConfig)) {
    if (Test-Path $keyStore) { Stop-Build "Está la clave ($keyStore) pero falta $keyConfig, con su contraseña." }
    New-Item -ItemType Directory -Force $keyFolder | Out-Null
    $bytes = New-Object byte[] 24
    $random = [Security.Cryptography.RandomNumberGenerator]::Create()
    $random.GetBytes($bytes)
    $env:NOTVEIASA_KEY_PASSWORD = [BitConverter]::ToString($bytes).Replace('-', '').ToLower()
    # La contraseña va por una variable de entorno, no a la vista en la línea de órdenes.
    Invoke-Step 'Crear la clave de firma' {
        & $keytool -genkeypair -keystore $keyStore -alias notveiasa -keyalg RSA -keysize 4096 -validity 20000 `
            -dname 'CN=NotVEIASA' -storetype PKCS12 -storepass:env NOTVEIASA_KEY_PASSWORD
    }
    $lines = "storeFile=$($keyStore.Replace('\', '/'))", 'keyAlias=notveiasa', "password=$env:NOTVEIASA_KEY_PASSWORD"
    [IO.File]::WriteAllLines($keyConfig, $lines)
    Remove-Item Env:NOTVEIASA_KEY_PASSWORD
    Write-Host "Clave de firma creada en $keyFolder. Guarda una copia de esa carpeta." -ForegroundColor Yellow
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

# Los dos tipos de procesador de los móviles: 64 bits (casi todos) y 32 bits (antiguos o básicos).
Invoke-Step 'tauri android build' { npx tauri android build --apk --target aarch64 armv7 }

$apk = 'src-tauri\gen\android\app\build\outputs\apk\universal\release\app-universal-release.apk'
if (-not (Test-Path $apk)) { Stop-Build "No se ha generado el APK firmado ($apk)." }
$release = Join-Path $PSScriptRoot 'release'
New-Item -ItemType Directory -Force $release | Out-Null
$target = Join-Path $release 'NotVEIASA.apk'
Copy-Item $apk $target -Force
Write-Host ''
Write-Host "Listo: $target ($([math]::Round((Get-Item $target).Length / 1MB, 1)) MB)" -ForegroundColor Green
