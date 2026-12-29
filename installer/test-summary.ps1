<#
.SYNOPSIS
Puts the failed tests of a `cargo test` log, with what they said, into the
summary of a workflow run.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Log,
    [string]$Summary = $env:GITHUB_STEP_SUMMARY
)

$ErrorActionPreference = 'Stop'
# The page of a summary is limited, and a failed property test can say a lot.
$limit = 400

$failed = @()
$targets = @()
$said = @()
$inside = $false
foreach ($line in Get-Content $Log -Encoding utf8) {
    if ($line -match '^test (.+) \.\.\. FAILED') { $failed += $Matches[1] }
    elseif ($line -match '^\s+`(-p [^`]+)`|to rerun pass `([^`]+)`') { $targets += "$($Matches[1])$($Matches[2])" }
    elseif ($line -match '^error(\[E\d+\])?:') { $said += $line }
    # What a failed test printed stands between these two.
    if ($line -match '^---- .+ ----$') { $inside = $true }
    elseif ($line -match '^failures:$') { $inside = $false }
    if ($inside) { $said += $line }
}

$text = @('## Tests failed', '')
if ($failed) { $text += $failed | ForEach-Object { "- ``$_``" } }
else { $text += 'No test reported a failure: it did not build, or a test program ended by itself.' }
if ($targets) { $text += '', 'Run again with: ' + (($targets | Sort-Object -Unique | ForEach-Object { "``cargo test $_``" }) -join ', ') }
if ($said) {
    $text += '', '```', ($said | Select-Object -First $limit), '```'
    if ($said.Count -gt $limit) { $text += "$($said.Count - $limit) more lines are in the log." }
}
$text | Out-File $Summary -Append -Encoding utf8
foreach ($name in $failed | Select-Object -First 10) { Write-Host "::error title=Test failed::$($name.Replace('%', '%25'))" }
