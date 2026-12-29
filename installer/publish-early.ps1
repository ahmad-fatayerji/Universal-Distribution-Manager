<#
.SYNOPSIS
Tells installations that follow early versions about an early version that has
been published.

.DESCRIPTION
GitHub never counts a pre-release as the latest release, so those installations
cannot find one the way they find a finished version. They read the description
in the release with the fixed tag `early`. This puts the signed description of
the given version there, taken from its own release, where its files stay. A newer
one that is there already is left alone, and doing it twice changes nothing.

While the description is replaced there is none for a moment, which to an
installation is a failed connection.

.NOTES
Needs gh, signed in or with a GH_TOKEN that may write releases. It can also be
run on a PC when the workflow could not finish it.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Version,
    [string]$Repository = $env:GITHUB_REPOSITORY
)

$ErrorActionPreference = 'Stop'
$tag = 'early'
$name = 'udm-beta.release'

function Invoke-Gh([string[]]$Arguments) {
    & gh @Arguments --repo $Repository
    if ($LASTEXITCODE -ne 0) { throw "gh $($Arguments[0]) $($Arguments[1]) $($Arguments[2]) failed with exit code $LASTEXITCODE" }
}

# What a description says. Its first line is the signature, which installations
# check: nobody who can change a release here needs to be kept from this.
function Read-Description([string]$Release) {
    $folder = New-Item -ItemType Directory -Force (Join-Path $work $Release)
    Invoke-Gh @('release', 'download', $Release, '--pattern', $name, '--dir', $folder.FullName)
    $text = Get-Content (Join-Path $folder.FullName $name) -Raw -Encoding utf8
    $text.Substring($text.IndexOf("`n") + 1) | ConvertFrom-Json
}

# Comparable: the finished version comes after all of its early ones.
function Get-Order([string]$Version) {
    if ($Version -notmatch '^(\d+\.\d+\.\d+)(?:-beta\.(\d+))?$') { throw "$Version is not a version of UDM" }
    $early = if ($Matches[2]) { $Matches[2] } else { [int]::MaxValue }
    [version]"$($Matches[1]).$early"
}

$work = Join-Path ([IO.Path]::GetTempPath()) "udm-early-$([guid]::NewGuid())"
New-Item -ItemType Directory $work | Out-Null

$new = Read-Description "v$Version"
if ($new.version -cne $Version -or $new.channel -cne 'beta') {
    throw "The description in release v$Version is of version $($new.version) ($($new.channel))."
}

$releases = Invoke-Gh @('release', 'list', '--limit', '200', '--json', 'tagName') | Out-String | ConvertFrom-Json
if (@($releases | ForEach-Object { $_.tagName }) -cnotcontains $tag) {
    # Its tag points at the default branch, which means nothing: the file matters.
    Invoke-Gh @('release', 'create', $tag, '--prerelease', '--latest=false',
        '--title', 'For UDM itself: which early version is the newest',
        '--notes', 'UDM looks here for early versions of itself. There is nothing to download: take the newest early version from the list of releases.')
}

$assets = (Invoke-Gh @('release', 'view', $tag, '--json', 'assets') | Out-String | ConvertFrom-Json).assets
if ($assets | Where-Object { $_.name -ceq $name -and $_.state -eq 'uploaded' }) {
    $there = (Read-Description $tag).version
    if ((Get-Order $there) -gt (Get-Order $Version)) {
        Write-Host "::notice title=Early version not replaced::$there is offered already, which is newer than $Version."
        return
    }
}
Invoke-Gh @('release', 'upload', $tag, (Join-Path $work "v$Version/$name"), '--clobber')
Write-Host "Installations that follow early versions are now offered $Version."
