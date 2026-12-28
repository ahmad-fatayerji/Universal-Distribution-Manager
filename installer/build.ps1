<#
.SYNOPSIS
Builds the release files: portable zip, update bundle, setup program (when NSIS
is installed) and checksums.

.PARAMETER BinDir
Package executables that are already built there instead of building.

.PARAMETER RequireSetup
Fail instead of warn when the setup program cannot be built.

.NOTES
Set UDM_RELEASE_PUBLIC_KEY before building, or the built app cannot update itself.
#>
[CmdletBinding()]
param(
    [string]$BinDir,
    [string]$OutDir = (Join-Path $PSScriptRoot 'out'),
    [switch]$RequireSetup
)

$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent

function Invoke-Checked([string]$Program, [string[]]$Arguments) {
    & $Program @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Program failed with exit code $LASTEXITCODE" }
}

$manifest = Get-Content (Join-Path $root 'Cargo.toml') -Raw
if ($manifest -notmatch '(?ms)^\[workspace\.package\].*?^version\s*=\s*"([^"]+)"') {
    throw 'no version in Cargo.toml'
}
$version = $Matches[1]

if (-not $BinDir) {
    if (-not $env:UDM_RELEASE_PUBLIC_KEY) {
        Write-Warning 'UDM_RELEASE_PUBLIC_KEY is not set: this build will not update itself.'
    }
    Push-Location $root
    try {
        Invoke-Checked cargo @('build', '--release', '--locked', '-p', 'udm-app', '-p', 'udm-cli', '-p', 'udm-updater')
    }
    finally { Pop-Location }
    $target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root 'target' }
    $BinDir = Join-Path $target 'release'
}

New-Item -ItemType Directory -Force $OutDir | Out-Null
$OutDir = (Resolve-Path $OutDir).Path
$stage = Join-Path $OutDir 'stage'
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory $stage | Out-Null
foreach ($name in 'udm.exe', 'udm-cli.exe', 'udm-updater.exe') {
    Copy-Item (Join-Path $BinDir $name) $stage
}

$prefix = Join-Path $OutDir "udm-$version"
$zip = "$prefix-windows-x64-portable.zip"
$bundle = "$prefix-windows-x64.udmapp"
$setup = "$prefix-setup.exe"
foreach ($file in $zip, $bundle, $setup) {
    if (Test-Path $file) { Remove-Item -Force $file }
}

Compress-Archive -Path (Join-Path $stage '*') -DestinationPath $zip -CompressionLevel Optimal
Invoke-Checked (Join-Path $BinDir 'udm-release-sign.exe') @('pack', $stage, $bundle)

$outputs = @($zip, $bundle)
$makensis = (Get-Command makensis -ErrorAction SilentlyContinue).Source
if (-not $makensis) {
    $installed = Join-Path ${env:ProgramFiles(x86)} 'NSIS\makensis.exe'
    if (Test-Path $installed) { $makensis = $installed }
}
if ($makensis) {
    Invoke-Checked $makensis @(
        "/DVERSION=$version", "/DSTAGE=$stage", "/DOUTFILE=$setup", (Join-Path $PSScriptRoot 'udm.nsi'))
    $outputs += $setup
}
elseif ($RequireSetup) {
    throw 'NSIS is not installed, so the setup program cannot be built'
}
else {
    Write-Warning 'NSIS is not installed: no setup program was built.'
}

$sums = foreach ($file in $outputs) {
    '{0}  {1}' -f (Get-FileHash $file -Algorithm SHA256).Hash.ToLowerInvariant(), (Split-Path $file -Leaf)
}
$sums | Set-Content (Join-Path $OutDir 'SHA256SUMS') -Encoding ascii
Remove-Item -Recurse -Force $stage
Write-Output "Version $version written to $OutDir"
