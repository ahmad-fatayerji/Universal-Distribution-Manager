<#
.SYNOPSIS
Writes the notes of a release from the commit subjects since the last one, with
a few words for the people who try an early version first.

.PARAMETER Since
The tag of the release before this one; empty for the first.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Version,
    [string]$Since,
    [Parameter(Mandatory)][string]$Commit,
    [Parameter(Mandatory)][string]$Out,
    [string]$Repository = $env:GITHUB_REPOSITORY,
    [string]$Root = (Split-Path $PSScriptRoot -Parent)
)

$ErrorActionPreference = 'Stop'
# What git writes. Windows expects something older of a program.
[Console]::OutputEncoding = [Text.Encoding]::UTF8

function Get-Changes {
    if (-not $Since) { return 'The first release.' }
    $subjects = & git -C $Root -c i18n.logOutputEncoding=utf-8 log --no-merges --reverse --format=%s "refs/tags/$Since..$Commit"
    if ($LASTEXITCODE -ne 0) { throw "git could not list the commits since $Since" }

    $groups = [ordered]@{ 'New' = @(); 'Fixed' = @(); 'Faster' = @(); 'Other changes' = @() }
    $titles = @{ feat = 'New'; fix = 'Fixed'; perf = 'Faster' }
    # Nothing that somebody who uses UDM would notice.
    $hidden = 'build', 'chore', 'ci', 'docs', 'refactor', 'style', 'test'
    foreach ($subject in $subjects) {
        $type = $null
        $text = $subject
        if ($subject -match '^(\w+)(\([^)]*\))?!?:\s*(.+)$') { $type, $text = $Matches[1], $Matches[3] }
        if ($type -and $hidden -contains $type) { continue }
        $title = if ($type -and $titles.ContainsKey($type)) { $titles[$type] } else { 'Other changes' }
        # A commit subject must not notify anybody or start a tag in the page.
        $text = $text.Replace('<', '&lt;').Replace('@', '@<!-- -->')
        $groups[$title] += "- $text"
    }

    $lines = foreach ($title in $groups.Keys) {
        if ($groups[$title].Count) { "## $title"; ''; $groups[$title]; '' }
    }
    if ($lines) { $lines } else { "Small changes since $Since." }
}

$lines = @()
if ($Version.Contains('-')) {
    $lines = @(
        'This is an early version of UDM, for trying out. Something in it may not work yet.'
        ''
        "Download **udm-$Version-setup.exe** below and open it. Windows will say that it does not know the publisher: choose **More info**, then **Run anyway**."
        ''
        'Everybody who tries it together should have the same version.'
        ''
        "If something goes wrong, please tell us at https://github.com/$Repository/issues."
        ''
        '---'
        ''
    )
}
$lines += Get-Changes
$lines | Set-Content $Out -Encoding utf8
