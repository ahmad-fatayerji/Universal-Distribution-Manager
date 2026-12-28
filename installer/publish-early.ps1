<#
.SYNOPSIS
Puts an early version where installations that follow early versions look for it:
the release with the fixed tag `early`.

.DESCRIPTION
GitHub never counts a pre-release as the latest release, so those installations
cannot find an early version the way they find a finished one. The `early`
release holds the signed description of the newest early version and its file.

The file is uploaded first, under its own name; then the new description under
another name; then the old description is deleted and the new one renamed, so
that it is missing only between two requests. The file of the version before
stays, for who is just downloading it. An older version never replaces a newer
one. A run that stopped half way is finished by the next.

.NOTES
Only one run of this at a time (a concurrency group). The signer needs
UDM_RELEASE_PUBLIC_KEY to read what is published.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Version,
    [Parameter(Mandatory)][string]$Dir,
    [Parameter(Mandatory)][string]$Signer,
    [string]$Repository = $env:GITHUB_REPOSITORY
)

$ErrorActionPreference = 'Stop'
$tag = 'early'
$name = 'udm-beta.release'
$waiting = "$name.new"
$bundle = "udm-$Version-windows-x64.udmapp"

function Invoke-Checked([string]$Program, [string[]]$Arguments) {
    & $Program @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Program $($Arguments[0]) $($Arguments[1]) failed with exit code $LASTEXITCODE" }
}

function Read-Json([string[]]$Arguments) {
    Invoke-Checked gh $Arguments | Out-String | ConvertFrom-Json | ForEach-Object { $_ }
}

function Get-Assets {
    $release = Read-Json @('api', "repos/$Repository/releases/tags/$tag")
    @(Read-Json @('api', "repos/$Repository/releases/$($release.id)/assets?per_page=100"))
}

function Get-Asset($Assets, [string]$Name) { $Assets | Where-Object { $_.name -ceq $Name } }

function Remove-Asset($Asset) {
    Invoke-Checked gh @('api', '--method', 'DELETE', "repos/$Repository/releases/assets/$($Asset.id)") | Out-Null
}

function Rename-Asset($Asset, [string]$To) {
    Invoke-Checked gh @('api', '--method', 'PATCH', "repos/$Repository/releases/assets/$($Asset.id)", '-f', "name=$To") |
        Out-Null
}

$releases = @(Read-Json @('release', 'list', '--repo', $Repository, '--limit', '200', '--json', 'tagName'))
if (@($releases | ForEach-Object { $_.tagName }) -cnotcontains $tag) {
    # Its tag points at the default branch: what matters are the files.
    Invoke-Checked gh @('release', 'create', $tag, '--repo', $Repository,
        '--prerelease', '--latest=false', '--title', 'Early versions: the files UDM reads',
        '--notes', 'UDM looks here for early versions of itself. To try one, take the setup file from the page of the newest early version instead.')
}

$work = Join-Path ([IO.Path]::GetTempPath()) "udm-early-$PID"
New-Item -ItemType Directory -Force $work | Out-Null

$assets = Get-Assets
$current = Get-Asset $assets $name
$left = Get-Asset $assets $waiting
if (-not $current -and $left) {
    # A run stopped between the two: its description is the published one.
    Rename-Asset $left $name
    $assets = Get-Assets
    $current = Get-Asset $assets $name
}

$published = $null
if ($current) {
    Invoke-Checked gh @('release', 'download', $tag, '--repo', $Repository, '--pattern', $name, '--dir', $work, '--clobber')
    $said = Invoke-Checked $Signer @('verify', (Join-Path $work $name))
    $published = ($said -split ' ')[1]
    $order = Invoke-Checked $Signer @('newer', $Version, $published)
    if ($order -ne 'newer') {
        Write-Host "::notice title=Early version not replaced::$published is published there, and $Version is not newer."
        return
    }
}

Invoke-Checked gh @('release', 'upload', $tag, (Join-Path $Dir $bundle), '--repo', $Repository, '--clobber')
$copy = Join-Path $work $waiting
Copy-Item (Join-Path $Dir $name) $copy -Force
Invoke-Checked gh @('release', 'upload', $tag, $copy, '--repo', $Repository, '--clobber')

$assets = Get-Assets
$new = Get-Asset $assets $waiting
if (-not $new) { throw "$waiting was uploaded and is not there." }
$old = Get-Asset $assets $name
if ($old) { Remove-Asset $old }
Rename-Asset $new $name

$keep = @($bundle)
if ($published) { $keep += "udm-$published-windows-x64.udmapp" }
foreach ($asset in $assets) {
    if ($asset.name -clike '*.udmapp' -and $keep -cnotcontains $asset.name) { Remove-Asset $asset }
}
Write-Host "Installations that follow early versions now find $Version."
