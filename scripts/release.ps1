<#
.SYNOPSIS
    Compila YouDownload y genera el instalador (Setup.exe), el portable y los paquetes de
    actualización con Velopack.

.DESCRIPTION
    1. Compila la app en release con la fuente de actualizaciones indicada.
    2. Descarga y verifica yt-dlp, Deno y ffmpeg en vendor\tools (si ya están, no repite).
    3. Prepara dist\ con YouDownload.exe y tools\.
    4. Empaqueta con `vpk pack` en la carpeta de salida. Si ahí está la versión anterior, vpk
       crea también el paquete delta, que hace las actualizaciones mucho más pequeñas.

    La versión sale de Cargo.toml: súbela ahí antes de sacar una versión nueva.
    Requiere vpk: dotnet tool install -g vpk

.EXAMPLE
    .\scripts\release.ps1

.EXAMPLE
    # Prueba de actualizaciones desde una carpeta local:
    .\scripts\release.ps1 -OutputDir C:\tmp\releases -UpdateSource C:\tmp\releases
#>
param(
    [string]$OutputDir = "Releases",
    [string]$UpdateSource = "https://github.com/TaobT/YouDownload"
)

$ErrorActionPreference = "Stop"
Set-Location (Split-Path $PSScriptRoot -Parent)

function Invoke-Native([scriptblock]$Command) {
    # cargo y vpk escriben el progreso por stderr: en PowerShell 5, con "Stop", eso cuenta como
    # error si la salida está redirigida. Lo que manda es el código de salida.
    $previous = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try { & $Command } finally { $ErrorActionPreference = $previous }
    if ($LASTEXITCODE -ne 0) { throw "Falló (código $LASTEXITCODE): $Command" }
}

$version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"(.+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
if (-not (Get-Command vpk -ErrorAction SilentlyContinue)) { $env:PATH += ";$env:USERPROFILE\.dotnet\tools" }
if (-not (Get-Command vpk -ErrorAction SilentlyContinue)) { throw "Falta vpk. Instálalo con: dotnet tool install -g vpk" }

Write-Host "== YouDownload $version (actualizaciones: $UpdateSource)" -ForegroundColor Cyan

Write-Host "== Compilando" -ForegroundColor Cyan
$env:YOUDOWNLOAD_UPDATE_SOURCE = $UpdateSource
Invoke-Native { cargo build --release --bin YouDownload }

Write-Host "== Herramientas" -ForegroundColor Cyan
Invoke-Native { cargo run --release --quiet --bin fetch-tools -- vendor/tools }

Write-Host "== Preparando dist\" -ForegroundColor Cyan
if (Test-Path dist) { Remove-Item dist -Recurse -Force }
New-Item -ItemType Directory dist | Out-Null
Copy-Item target\release\YouDownload.exe dist\
Copy-Item vendor\tools dist\tools -Recurse
if (Test-Path dist\tools\.downloads) { Remove-Item dist\tools\.downloads -Recurse -Force }

Write-Host "== Empaquetando" -ForegroundColor Cyan
Invoke-Native {
    vpk pack --packId YouDownload --packVersion $version --packDir dist --mainExe YouDownload.exe --runtime win-x64 `
        --packTitle YouDownload --packAuthors TaobT `
        --icon assets\icon.ico --splashImage assets\splash.png `
        --outputDir $OutputDir
}

Write-Host "== Listo: $OutputDir" -ForegroundColor Green
Get-ChildItem $OutputDir | Sort-Object LastWriteTime | Format-Table Name, @{ n = "MB"; e = { [math]::Round($_.Length / 1MB, 1) } } -AutoSize
