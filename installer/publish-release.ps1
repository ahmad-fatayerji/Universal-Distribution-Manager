<#
.SYNOPSIS
Makes the GitHub release of a tag from the signed files.

.DESCRIPTION
An early version is published at once as a pre-release, which GitHub never
counts as the latest one: setting its tag was the decision. A finished version
stays a draft for the owner. A draft that an earlier run left behind is made
again; a published release is never touched.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Version,
    [Parameter(Mandatory)][string]$Dir,
    [Parameter(Mandatory)][string]$Commit,
    [string]$Repository = $env:GITHUB_REPOSITORY,
    [string]$Root = (Split-Path $PSScriptRoot -Parent)
)

$ErrorActionPreference = 'Stop'
$tag = "v$Version"
$early = $Version.Contains('-')

function Invoke-Checked([string]$Program, [string[]]$Arguments) {
    & $Program @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Program $($Arguments[0]) $($Arguments[1]) failed with exit code $LASTEXITCODE" }
}

$json = Invoke-Checked gh @('release', 'list', '--repo', $Repository, '--limit', '200', '--json', 'tagName,isDraft,isPrerelease') |
    Out-String
# Newest first. Windows PowerShell hands a JSON list on as one object.
$releases = @($json | ConvertFrom-Json | ForEach-Object { $_ })

$there = $releases | Where-Object { $_.tagName -ceq $tag }
if ($there) {
    if (-not $there.isDraft) { throw "Release $tag is published already." }
    Invoke-Checked gh @('release', 'delete', $tag, '--repo', $Repository, '--yes')
}

# The notes of a finished version cover everything since the finished one before
# it, those of an early version what is new since the release before it.
$before = $releases | Where-Object {
    -not $_.isDraft -and $_.tagName -clike 'v*' -and $_.tagName -cne $tag -and ($early -or -not $_.isPrerelease)
} | Select-Object -First 1
$notes = Join-Path ([IO.Path]::GetTempPath()) "udm-notes-$PID.md"
& (Join-Path $PSScriptRoot 'release-notes.ps1') -Version $Version -Since $before.tagName -Commit $Commit `
    -Out $notes -Repository $Repository -Root $Root

$files = @(Get-ChildItem $Dir -File | ForEach-Object FullName)
$title = "UDM $Version"
$kind = @('--draft')
if ($early) {
    $title = "UDM $Version (early version)"
    $kind = @('--prerelease', '--latest=false')
}
Invoke-Checked gh (@('release', 'create', $tag) + $files + @(
        '--repo', $Repository, '--verify-tag', '--title', $title, '--notes-file', $notes) + $kind)
