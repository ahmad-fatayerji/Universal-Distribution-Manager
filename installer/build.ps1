<#
.SYNOPSIS
Builds the release files: portable zip, update bundle, setup program and
checksums. The setup program is udm.exe with the other programs packed behind it,
made by udm-setup-pack; nothing else needs to be installed.

.PARAMETER BinDir
Package executables that are already built there, with udm-setup-pack.exe and
udm-release-sign.exe, instead of building.

.PARAMETER ForTests
Accept programs that are not for release: a build for tests installs only into
the folder named by UDM_SETUP_PLACES.

.NOTES
Set UDM_RELEASE_PUBLIC_KEY before building, or the built app cannot update itself.
#>
[CmdletBinding()]
param(
    [string]$BinDir,
    [string]$OutDir = (Join-Path $PSScriptRoot 'out'),
    [switch]$ForTests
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
    # The C runtime goes into the programs: a new Windows does not have it, and
    # there is no other installer any more that could bring it.
    $flags = $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = "$flags -C target-feature=+crt-static".Trim()
    Push-Location $root
    try {
        $packages = 'udm-app', 'udm-cli', 'udm-updater', 'udm-setup'
        Invoke-Checked cargo (@('build', '--release', '--locked') + ($packages | ForEach-Object { '-p', $_ }))
    }
    finally {
        Pop-Location
        $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = $flags
    }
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
    if ($ForTests) { continue }
    $text = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes((Join-Path $stage $name)))
    if ($text.Contains('UDM_SETUP_PLACES')) { throw "$name is a build for tests" }
    if ($text -match 'VCRUNTIME\d+\.dll') { throw "$name needs the Visual C++ runtime, which not every Windows has" }
    # Without it an installation never updates itself, and shows no error.
    $key = $env:UDM_RELEASE_PUBLIC_KEY
    if ($key -and $name -ne 'udm-cli.exe' -and -not $text.Contains($key)) { throw "$name was built without the release key" }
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

Invoke-Checked (Join-Path $BinDir 'udm-setup-pack.exe') @(
    (Join-Path $stage 'udm.exe'), $setup, (Join-Path $stage 'udm-cli.exe'), (Join-Path $stage 'udm-updater.exe'))
$outputs = @($zip, $bundle, $setup)

$sums = foreach ($file in $outputs) {
    '{0}  {1}' -f (Get-FileHash $file -Algorithm SHA256).Hash.ToLowerInvariant(), (Split-Path $file -Leaf)
}
$sums | Set-Content (Join-Path $OutDir 'SHA256SUMS') -Encoding ascii
Remove-Item -Recurse -Force $stage
Write-Output "Version $version written to $OutDir"
