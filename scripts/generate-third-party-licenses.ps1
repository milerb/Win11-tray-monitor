#requires -Version 5.1
<#
.SYNOPSIS
    Generate THIRD_PARTY_LICENSES.txt for the Windows release.

.DESCRIPTION
    Resolves the crates used by the x86_64-pc-windows-msvc build with
    `cargo metadata`, collects each crate's license files from the local Cargo
    registry cache, and falls back to fetching root license files from the
    crate's GitHub repository when the published package does not include them.

    Identical license texts are stored once (deduplicated by SHA-256) and
    referenced from each crate entry.

.PARAMETER Output
    Optional output path. Defaults to THIRD_PARTY_LICENSES.txt in the repo root.
#>
[CmdletBinding()]
param(
    [string]$Output
)

$ErrorActionPreference = "Stop"

$root = Split-Path -Parent $PSScriptRoot
if (-not $Output) { $Output = Join-Path $root 'THIRD_PARTY_LICENSES.txt' }

function Get-LicenseFiles {
    param([string]$Dir)
    if (-not (Test-Path $Dir)) { return @() }
    Get-ChildItem $Dir -Recurse -File -ErrorAction SilentlyContinue | Where-Object {
        $rel = $_.FullName.Substring($Dir.Length).TrimStart('\', '/')
        $name = $_.Name
        $isLicenseName = $name -match '(?i)(^|[.\-_])(license|licence|copying|notice|unlicense)([.\-_]|$)' -or
            $name -match '(?i)^(ofl|ufl)([.\-_]|$)' -or
            $name -match '(?i)^(license|licence|copying|notice|unlicense)([.\-_]|$)'
        $isFontLicense = ($rel -match '(?i)(^|[\\/])fonts?([\\/])') -and ($name -match '(?i)\.(txt|md)$')
        $isLicenseName -or $isFontLicense
    } | Where-Object { $_.Length -gt 0 -and $_.Length -lt 131072 } | Sort-Object FullName
}

function Get-RepoSlug {
    param([string]$Repository)
    if (-not $Repository) { return $null }
    if ($Repository -match '^https?://github\.com/([A-Za-z0-9_.-]+)/([A-Za-z0-9_.-]+)(?:\.git)?(?:[/#?]|$)') {
        $owner = $Matches[1]
        $repo = $Matches[2]
        # Reject dot segments so the URL cannot be normalised to another host path.
        if ($owner -in @('.', '..') -or $repo -in @('.', '..')) { return $null }
        return "$owner/$repo"
    }
    return $null
}

function Get-UpstreamLicenseFiles {
    param([string]$Repository)
    $slug = Get-RepoSlug $Repository
    if (-not $slug) { return @() }
    $maxLicenseChars = 131072
    $names = @(
        'LICENSE', 'LICENSE.txt', 'LICENSE.md',
        'LICENSE-MIT', 'LICENSE-APACHE', 'LICENSE.APACHE', 'LICENSE.MIT',
        'license', 'license.md', 'license.txt',
        'COPYING', 'COPYING.txt', 'copying',
        'UNLICENSE', 'NOTICE'
    )
    # Raw file URLs avoid the unauthenticated GitHub API rate limit.
    foreach ($branch in @('main', 'master', 'trunk')) {
        $out = @()
        foreach ($name in $names) {
            $url = "https://raw.githubusercontent.com/$slug/$branch/$name"
            try {
                $resp = Invoke-WebRequest -Uri $url -UseBasicParsing -TimeoutSec 15
                if ($resp.StatusCode -ne 200) { continue }
                if ($resp.RawContentLength -gt $maxLicenseChars) { continue }
                $text = $resp.Content
                if ($text -is [byte[]]) { $text = [System.Text.Encoding]::UTF8.GetString($text) }
                if ([string]::IsNullOrWhiteSpace([string]$text)) { continue }
                if ([string]$text.Length -gt $maxLicenseChars) { continue }
                $out += [pscustomobject]@{ Name = $name; Text = [string]$text; Source = "upstream $branch" }
            } catch {}
        }
        if ($out.Count -gt 0) { return $out }
    }
    return @()
}

function Get-CrateLicenseEntries {
    param($Package)
    $entries = @()
    $dir = Split-Path -Parent $Package.manifest_path
    $files = @(Get-LicenseFiles $dir)
    if ($files.Count -gt 0) {
        foreach ($f in $files) {
            $rel = $f.FullName.Substring($dir.Length).TrimStart('\', '/')
            $text = Get-Content $f.FullName -Raw -Encoding UTF8
            $entries += [pscustomobject]@{ Name = $rel; Text = [string]$text; Source = 'crate package' }
        }
        return $entries
    }
    foreach ($u in @(Get-UpstreamLicenseFiles $Package.repository)) {
        $entries += [pscustomobject]@{ Name = [string]$u.Name; Text = [string]$u.Text; Source = [string]$u.Source }
    }
    return $entries
}

Push-Location $root
try {
    Write-Host 'Resolving Windows crate graph with cargo metadata...'
    $raw = & cargo metadata --format-version 1 --filter-platform x86_64-pc-windows-msvc 2>$null
    if ($LASTEXITCODE -ne 0) { throw 'cargo metadata failed.' }
    $meta = ($raw -join "`n") | ConvertFrom-Json

    $packages = @($meta.packages | Sort-Object name, version)
    $texts = @{}          # normalized-text hash -> @{ Id; Text }
    $order = New-Object System.Collections.Generic.List[string]
    $indexLines = New-Object System.Collections.Generic.List[string]

    $i = 0
    foreach ($p in $packages) {
        $i++
        Write-Host ("[{0}/{1}] {2} {3}" -f $i, $packages.Count, $p.name, $p.version)
        $entries = @(Get-CrateLicenseEntries $p)
        $refs = New-Object System.Collections.Generic.List[string]
        foreach ($e in $entries) {
            $norm = ($e.Text -replace "`r`n", "`n").Trim()
            if ([string]::IsNullOrWhiteSpace($norm)) { continue }
            $bytes = [System.Text.Encoding]::UTF8.GetBytes($norm)
            $sha = [System.Security.Cryptography.SHA256]::Create()
            try { $hash = [BitConverter]::ToString($sha.ComputeHash($bytes)).Replace('-', '') } finally { $sha.Dispose() }
            if (-not $texts.ContainsKey($hash)) {
                $id = 'L{0:D3}' -f ($texts.Count + 1)
                $texts[$hash] = [pscustomobject]@{ Id = $id; Text = $norm }
                $order.Add($id)
            }
            $id = $texts[$hash].Id
            $label = $e.Name
            if ($e.Source -ne 'crate package') { $label = "$label, $($e.Source)" }
            if (-not ($refs -contains "[$id] $label")) { $refs.Add("[$id] $label") }
        }
        $license = if ($p.license) { $p.license } else { 'see repository' }
        $repo = if ($p.repository) { $p.repository } else { '(none)' }
        $indexLines.Add(("{0} {1} | {2} | {3}" -f $p.name, $p.version, $license, $repo))
        if ($refs.Count -gt 0) {
            $indexLines.Add(("    " + ($refs -join '; ')))
        } else {
            $indexLines.Add('    (no license text bundled or found upstream)')
        }
    }

    $sb = New-Object System.Text.StringBuilder
    $nl = "`n"
    [void]$sb.Append("Win11 Tray Monitor - Third-Party License Notices$nl")
    [void]$sb.Append("=================================================$nl$nl")
    [void]$sb.Append("Win11 Tray Monitor is released under the MIT License (see LICENSE).$nl")
    [void]$sb.Append("It is built with the open-source crates listed below (resolved for the$nl")
    [void]$sb.Append("x86_64-pc-windows-msvc target). Each crate remains under its own license.$nl")
    [void]$sb.Append("License texts are reproduced in the LICENSE TEXTS section at the end and$nl")
    [void]$sb.Append("are referenced from each crate entry as [L###].$nl$nl")
    [void]$sb.Append("The bundled PawnIO driver installer and PawnIO.Modules binaries have their$nl")
    [void]$sb.Append("own licenses; see redist\COPYING.PawnIO.txt for the driver (GPL-2.0-or-later$nl")
    [void]$sb.Append("with IOCTL exception, source: https://github.com/namazso/PawnIO) and$nl")
    [void]$sb.Append("redist\COPYING.PawnIO.Modules.txt for the modules (LGPL-2.1).$nl$nl")
    [void]$sb.Append("Generated with scripts\generate-third-party-licenses.ps1.$nl$nl")
    [void]$sb.Append("-------------------------------------------------------------------------------$nl")
    [void]$sb.Append("CRATE INDEX$nl")
    [void]$sb.Append("-------------------------------------------------------------------------------$nl$nl")
    foreach ($line in $indexLines) { [void]$sb.Append($line); [void]$sb.Append($nl) }

    [void]$sb.Append("$nl-------------------------------------------------------------------------------$nl")
    [void]$sb.Append("LICENSE TEXTS$nl")
    [void]$sb.Append("-------------------------------------------------------------------------------$nl")
    foreach ($id in $order) {
        $entry = $texts.Values | Where-Object { $_.Id -eq $id } | Select-Object -First 1
        [void]$sb.Append("$nl----- [$($entry.Id)] -----$nl")
        [void]$sb.Append($entry.Text.TrimEnd())
        [void]$sb.Append("$nl")
    }

    $enc = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($Output, $sb.ToString(), $enc)
    Write-Host "Wrote $Output ($([math]::Round((Get-Item $Output).Length / 1KB)) KB, $($packages.Count) crates, $($order.Count) unique license texts)."
} finally {
    Pop-Location
}
