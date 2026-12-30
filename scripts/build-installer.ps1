#requires -Version 5.1
<#
.SYNOPSIS
    Build the release app, embed the standard-user (asInvoker) manifest,
    and compile the one-click elevated Inno Setup installer that also installs PawnIO.

.DESCRIPTION
    Produces:
      dist\win11-tray-monitor.exe      non-elevated standalone release exe
      dist\Win11TrayMonitor-Setup.exe  elevated one-click installer (app + PawnIO driver)

    build.rs embeds assets\logo.ico into the exe at link time (rc.exe); this script
    stages the exe with app.manifest embedded via mt.exe, and ISCC.exe compiles the
    installer with the same icon for Setup, shortcuts, Start Menu and Add/Remove Programs.

    Requires mt.exe / rc.exe (Windows SDK / Visual Studio) and ISCC.exe (Inno Setup 7).
    If ISCC.exe cannot be found, Inno Setup 7.1.1 is downloaded into .temp\inno.

.PARAMETER Iscc
    Explicit path to ISCC.exe.

.PARAMETER Mt
    Explicit path to mt.exe.

.PARAMETER SkipCargo
    Skip `cargo build --release` (reuse the existing target\release exe).
#>
[CmdletBinding()]
param(
    [string]$Iscc,
    [string]$Mt,
    [switch]$SkipCargo
)

$ErrorActionPreference = "Stop"

# SHA-256 of the official Inno Setup 7.1.1 x64 installer
# (https://github.com/jrsoftware/issrc/releases/download/is-7_1_1/innosetup-7.1.1-x64.exe).
$ExpectedInnoSha256 = '8a5a6711c3766a6e5fb74f280ba0e3551e719ce94538d901fdbd1f8f9920b3f0'

$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    function Resolve-Mt {
        param([string]$Explicit)
        if ($Explicit) {
            if (Test-Path $Explicit) { return (Resolve-Path $Explicit).Path }
            throw "mt.exe not found at '$Explicit'."
        }
        if ($env:MT -and (Test-Path $env:MT)) { return (Resolve-Path $env:MT).Path }
        $cmd = Get-Command mt.exe -ErrorAction SilentlyContinue
        if ($cmd) { return $cmd.Source }

        $kitBins = @()
        foreach ($base in @("${env:ProgramFiles(x86)}\Windows Kits\10\bin", "$env:ProgramFiles\Windows Kits\10\bin")) {
            if (Test-Path $base) {
                $kitBins += Get-ChildItem $base -Directory -ErrorAction SilentlyContinue |
                    Where-Object { $_.Name -match '^\d+(\.\d+)+$' } |
                    Sort-Object { [version]$_.Name } -Descending
            }
        }
        foreach ($dir in $kitBins) {
            $candidate = Join-Path $dir.FullName 'x64\mt.exe'
            if (Test-Path $candidate) { return $candidate }
        }
        throw "mt.exe was not found. Install the Windows SDK (or run from a Visual Studio Developer Command Prompt) and pass -Mt <path>."
    }

    function Resolve-Iscc {
        param([string]$Explicit)
        if ($Explicit) {
            if (Test-Path $Explicit) { return (Resolve-Path $Explicit).Path }
            throw "ISCC.exe not found at '$Explicit'."
        }
        if ($env:ISCC -and (Test-Path $env:ISCC)) { return (Resolve-Path $env:ISCC).Path }
        $candidates = @(
            "$env:ProgramFiles\Inno Setup 7\ISCC.exe",
            "${env:ProgramFiles(x86)}\Inno Setup 7\ISCC.exe",
            "$env:ProgramFiles\Inno Setup 6\ISCC.exe",
            "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
            (Join-Path $root '.temp\inno\ISCC.exe')
        )
        foreach ($candidate in $candidates) {
            if ($candidate -and (Test-Path $candidate)) { return (Resolve-Path $candidate).Path }
        }

        # Bootstrap a local portable copy of Inno Setup 7.1.1 into .temp\inno.
        $url = 'https://github.com/jrsoftware/issrc/releases/download/is-7_1_1/innosetup-7.1.1-x64.exe'
        $tempDir = Join-Path $root '.temp'
        $setupExe = Join-Path $tempDir 'innosetup-7.1.1-x64.exe'
        $innoDir = Join-Path $tempDir 'inno'
        New-Item -ItemType Directory -Force $tempDir | Out-Null
        if (-not (Test-Path $setupExe)) {
            Write-Host "Downloading Inno Setup 7.1.1..."
            Invoke-WebRequest -Uri $url -OutFile $setupExe -UseBasicParsing
        }
        # Pin both the digest and the Authenticode signature before executing.
        $actualHash = (Get-FileHash -Path $setupExe -Algorithm SHA256).Hash
        if ($actualHash -ne $ExpectedInnoSha256) {
            throw "Inno Setup bootstrap hash mismatch: expected $ExpectedInnoSha256, got $actualHash."
        }
        $sig = Get-AuthenticodeSignature -FilePath $setupExe
        if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Subject -notmatch 'CN=Pyrsys B\.V\.') {
            throw "Inno Setup bootstrap Authenticode verification failed: $($sig.Status)."
        }
        Write-Host "Extracting Inno Setup 7.1.1 to $innoDir..."
        $proc = Start-Process -FilePath $setupExe -ArgumentList @(
            '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/SP-', '/CURRENTUSER', "/DIR=$innoDir"
        ) -PassThru -Wait
        if ($proc.ExitCode -ne 0) { throw "Inno Setup bootstrap failed with exit code $($proc.ExitCode)." }
        $found = Join-Path $innoDir 'ISCC.exe'
        if (-not (Test-Path $found)) { throw "ISCC.exe not found after Inno Setup extraction." }
        return $found
    }

    # Read the package version from Cargo.toml.
    $cargoToml = Get-Content (Join-Path $root 'Cargo.toml') -Raw
    if ($cargoToml -notmatch '(?ms)^\[package\].*?^version\s*=\s*"([^"]+)"') {
        throw 'Could not read package version from Cargo.toml.'
    }
    $version = $Matches[1]
    if ($version -notmatch '^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$') {
        throw "Invalid package version '$version' in Cargo.toml."
    }

    $mtPath = Resolve-Mt -Explicit $Mt
    $isccPath = Resolve-Iscc -Explicit $Iscc

    if (-not $SkipCargo) {
        Write-Host "Building release executable..."
        & cargo build --release
        if ($LASTEXITCODE -ne 0) { throw 'cargo build --release failed.' }
    }

    $distDir = Join-Path $root 'dist'
    New-Item -ItemType Directory -Force $distDir | Out-Null

    $releaseExe = Join-Path $root 'target\release\win11-tray-monitor.exe'
    if (-not (Test-Path $releaseExe)) { throw "Release executable not found at $releaseExe." }
    $distExe = Join-Path $distDir 'win11-tray-monitor.exe'
    Copy-Item $releaseExe $distExe -Force

    $manifest = Join-Path $root 'app.manifest'
    Write-Host "Embedding standard-user manifest into $distExe..."
    # Antivirus/indexer scans can briefly hold a freshly copied exe open; retry.
    $embedded = $false
    for ($attempt = 1; $attempt -le 5; $attempt++) {
        & $mtPath -nologo -manifest $manifest "-outputresource:$distExe;#1"
        if ($LASTEXITCODE -eq 0) { $embedded = $true; break }
        Start-Sleep -Milliseconds 600
    }
    if (-not $embedded) { throw 'mt.exe failed to embed app.manifest.' }

    # Verify the embedded manifest is readable and does NOT request elevation.
    $checkDir = Join-Path $env:TEMP "win11tm-manifest-$PID-$([System.IO.Path]::GetRandomFileName())"
    New-Item -ItemType Directory -Path $checkDir -Force | Out-Null
    $checkXml = Join-Path $checkDir 'manifest.xml'
    try {
        & $mtPath -nologo "-inputresource:$distExe;#1" "-out:$checkXml"
        if ($LASTEXITCODE -ne 0) { throw 'Embedded manifest could not be read back with mt.exe.' }
        $xmlText = Get-Content $checkXml -Raw
        if ($xmlText -match 'level="(requireAdministrator|highestAvailable)"') {
            throw 'Embedded manifest requests elevation; expected level="asInvoker".'
        }
        if ($xmlText -notmatch 'level="asInvoker"') {
            throw 'Embedded manifest does not request asInvoker.'
        }
    } finally {
        Remove-Item $checkDir -Recurse -Force -ErrorAction SilentlyContinue
    }

    $iss = Join-Path $root 'installer\Win11TrayMonitor.iss'
    Write-Host "Compiling one-click installer with $isccPath..."
    & $isccPath "/DMyAppVersion=$version" $iss
    if ($LASTEXITCODE -ne 0) { throw 'ISCC.exe failed to compile the installer.' }

    $setup = Join-Path $distDir 'Win11TrayMonitor-Setup.exe'
    if (-not (Test-Path $setup)) { throw "Installer not found at $setup after compilation." }

    # Ship the license notices alongside the standalone exe/installer.
    Copy-Item (Join-Path $root 'LICENSE') (Join-Path $distDir 'LICENSE') -Force
    Copy-Item (Join-Path $root 'THIRD_PARTY_LICENSES.txt') (Join-Path $distDir 'THIRD_PARTY_LICENSES.txt') -Force

    Write-Host ''
    Write-Host 'Build complete:'
    Get-Item $distExe, $setup | ForEach-Object {
        '{0}  ({1:N0} bytes, {2:yyyy-MM-dd HH:mm:ss})' -f $_.FullName, $_.Length, $_.LastWriteTime
    }
} finally {
    Pop-Location
}
