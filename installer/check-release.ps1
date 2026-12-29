<#
.SYNOPSIS
Says whether a commit may be built as a release, and which version it is.

.DESCRIPTION
The version is the one in Cargo.toml: x.y.z for a finished version, x.y.z-beta.N
for an early one. With -Tag, the checks of a real release come on top: the tag
names that version, it has not been published already, the commit is on main (an
early version may also be on develop or a release branch), and CI has succeeded
for exactly that commit. A CI run that is still going is waited for. Only reads,
from git and from GitHub.

.NOTES
Needs the whole history with the branches of origin, and a GH_TOKEN that may read
the repository and its workflow runs.
#>
[CmdletBinding()]
param(
    [string]$Tag,
    [Parameter(Mandatory)][string]$Commit,
    [string]$Repository = $env:GITHUB_REPOSITORY,
    [string]$Root = (Split-Path $PSScriptRoot -Parent),
    [int]$WaitMinutes = 75,
    # How long a CI run may take to show up after a push.
    [int]$AppearMinutes = 5,
    [int]$PollSeconds = 30
)

$ErrorActionPreference = 'Stop'

function Invoke-Read([string]$Program, [string[]]$Arguments) {
    & $Program @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Program failed with exit code $LASTEXITCODE" }
}

$manifest = Get-Content (Join-Path $Root 'Cargo.toml') -Raw
if ($manifest -notmatch '(?ms)^\[workspace\.package\].*?^version\s*=\s*"([^"]+)"') {
    throw 'no version in Cargo.toml'
}
$version = $Matches[1]
# The dot matters: by semver "beta10" comes before "beta9", "beta.10" after "beta.9".
if ($version -cnotmatch '^(\d+\.\d+\.\d+)(-beta\.(0|[1-9]\d*))?$') {
    throw "Cargo.toml says version $version. A version is x.y.z, or x.y.z-beta.N for an early one."
}
$finished = $Matches[1]
$early = $version -ne $finished

if ($Tag -and $Tag -cne "v$version") {
    throw "The tag is $Tag, but Cargo.toml says version $version. The tag of this commit must be v$version."
}

$releases = Invoke-Read gh @('release', 'list', '--repo', $Repository, '--limit', '200', '--json', 'tagName') |
    Out-String | ConvertFrom-Json
$published = @($releases | ForEach-Object { $_.tagName })
$used = $null
if ($published -contains "v$version") {
    $used = "Version $version has a release already. Set the next version in Cargo.toml."
}
elseif ($early -and $published -contains "v$finished") {
    $used = "Version $finished has a release already, which is newer than $version. Set a later version in Cargo.toml."
}
if ($used -and $Tag) { throw $used }
if ($used) { Write-Host "::warning title=This version could not be released::$used" }

if ($Tag) {
    $sha = Invoke-Read git @('-C', $Root, 'rev-parse', '--verify', "$Commit^{commit}")
    $branches = @('origin/main')
    if ($early) {
        $branches += 'origin/develop'
        $branches += @(Invoke-Read git @('-C', $Root, 'for-each-ref', '--format=%(refname:short)', 'refs/remotes/origin/release/'))
    }
    $found = $null
    foreach ($branch in $branches) {
        if (-not $branch) { continue }
        & git -C $Root merge-base --is-ancestor $sha $branch
        if ($LASTEXITCODE -eq 0) { $found = $branch; break }
        if ($LASTEXITCODE -ne 1) { throw "git could not tell whether the commit is on $branch" }
    }
    if (-not $found) {
        $wanted = if ($early) { 'develop, a release branch or main' } else { 'main' }
        throw "Commit $sha is not on $wanted. Version $version is released from there only."
    }

    $query = "repos/$Repository/actions/workflows/ci.yml/runs?head_sha=$sha&event=push&per_page=50"
    $start = Get-Date
    while ($true) {
        $answer = Invoke-Read gh @('api', $query) | Out-String | ConvertFrom-Json
        $runs = @($answer.workflow_runs)
        if ($runs | Where-Object { $_.conclusion -eq 'success' }) { break }
        $minutes = ((Get-Date) - $start).TotalMinutes
        $going = @($runs | Where-Object { $_.status -ne 'completed' })
        if ($runs.Count -gt 0 -and $going.Count -eq 0) {
            throw "CI did not succeed for commit $sha. If the commit is good, run CI again and then this release. Otherwise delete the tag, correct it and tag again."
        }
        if ($runs.Count -eq 0 -and $minutes -ge $AppearMinutes) {
            throw "There is no CI run for commit $sha. CI runs for the last commit of a push to main, develop or a release branch: tag that one."
        }
        if ($minutes -ge $WaitMinutes) {
            throw "CI for commit $sha has not finished after $WaitMinutes minutes. Run this release again when it has."
        }
        Write-Host "Waiting for CI on $sha ($([int]$minutes) min)"
        Start-Sleep -Seconds $PollSeconds
    }
    Write-Host "CI succeeded for $sha, which is on $found."
}

Write-Host "Version $version"
if ($env:GITHUB_OUTPUT) {
    "version=$version", "early=$("$early".ToLowerInvariant())" | Out-File $env:GITHUB_OUTPUT -Append -Encoding utf8
}
