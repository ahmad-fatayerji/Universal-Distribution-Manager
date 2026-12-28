<#
.SYNOPSIS
Makes the GitHub release of a tag from the signed files.

.DESCRIPTION
An early version is published at once as a pre-release, which GitHub never counts
as the latest one: setting its tag was the decision. A finished version stays a
draft for the owner. A draft that an earlier attempt left behind is made again; a
published release is never touched.

.PARAMETER Trial
Publish nothing: put what the page would say into the summary of the run.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Version,
    [Parameter(Mandatory)][string]$Dir,
    [Parameter(Mandatory)][string]$Commit,
    [string]$Repository = $env:GITHUB_REPOSITORY,
    [string]$Root = (Split-Path $PSScriptRoot -Parent),
    [switch]$Trial
)

$ErrorActionPreference = 'Stop'
$tag = "v$Version"
$early = $Version.Contains('-')

function Invoke-Checked([string]$Program, [string[]]$Arguments) {
    & $Program @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Program $($Arguments[0]) $($Arguments[1]) failed with exit code $LASTEXITCODE" }
}

$json = Invoke-Checked gh @('release', 'list', '--repo', $Repository, '--limit', '200', '--json', 'tagName,isDraft') |
    Out-String
# Windows PowerShell hands a JSON list on as one object.
$releases = @($json | ConvertFrom-Json | ForEach-Object { $_ })
$published = @($releases | Where-Object { -not $_.isDraft } | ForEach-Object { $_.tagName })

if (-not $Trial -and $published -ccontains $tag) {
    # There was none when this run began, so an earlier attempt of it got here.
    Write-Host "::notice title=Published already::Release $tag is published and was left as it is."
    return
}

# The notes tell what is new since the newest version that this one contains. For
# a finished version only finished ones count.
$contained = Invoke-Checked git @('-C', $Root, '-c', 'versionsort.suffix=-beta.', 'tag', '--list', 'v*',
    '--merged', $Commit, '--sort=-version:refname')
$before = $contained | Where-Object {
    $_ -cne $tag -and $published -ccontains $_ -and ($early -or -not $_.Contains('-'))
} | Select-Object -First 1
$notes = Join-Path ([IO.Path]::GetTempPath()) "udm-notes-$PID.md"
& (Join-Path $PSScriptRoot 'release-notes.ps1') -Version $Version -Since $before -Commit $Commit `
    -Out $notes -Repository $Repository -Root $Root

$files = @(Get-ChildItem $Dir -File | ForEach-Object FullName)
$title = "UDM $Version"
$kind = @('--draft')
if ($early) {
    $title = "UDM $Version (early version)"
    $kind = @('--prerelease', '--latest=false')
}
if ($Trial) {
    @("# $title", '') + (Get-Content $notes -Encoding utf8) | Out-File $env:GITHUB_STEP_SUMMARY -Append -Encoding utf8
    return
}

foreach ($draft in $releases | Where-Object { $_.isDraft -and $_.tagName -ceq $tag }) {
    Invoke-Checked gh @('release', 'delete', $tag, '--repo', $Repository, '--yes')
}
# With gh, a release and its files appear together: it is a draft until all of
# them are uploaded.
Invoke-Checked gh (@('release', 'create', $tag) + $files + @(
        '--repo', $Repository, '--verify-tag', '--title', $title, '--notes-file', $notes) + $kind)
