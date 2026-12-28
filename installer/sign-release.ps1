<#
.SYNOPSIS
Checks the release key and signs the description of the built files.

.DESCRIPTION
The private key comes from UDM_RELEASE_PRIVATE_KEY, or from the file named by
UDM_RELEASE_PRIVATE_KEY_FILE; the public keys that this build trusts from
UDM_RELEASE_PUBLIC_KEY. The files in -Dir must be the ones SHA256SUMS lists.
A version with a pre-release part is signed as an early one, so that neither
kind can pass for the other. After signing, SHA256SUMS is written again over
every file.

.PARAMETER CheckOnly
Only check that the private key fits the public key; nothing is signed.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Signer,
    [string]$Dir,
    [string]$Version,
    [switch]$CheckOnly
)

$ErrorActionPreference = 'Stop'

if (-not $env:UDM_RELEASE_PRIVATE_KEY -and -not $env:UDM_RELEASE_PRIVATE_KEY_FILE) {
    throw 'There is no private key: the repository secret UDM_RELEASE_PRIVATE_KEY is not set.'
}

& $Signer check
if ($LASTEXITCODE -ne 0) {
    throw 'The secret UDM_RELEASE_PRIVATE_KEY does not fit the variable UDM_RELEASE_PUBLIC_KEY of this build. Correct what is wrong, then run all jobs again: the public key is inside the programs.'
}
if ($CheckOnly) {
    Write-Host 'The private key fits the public key.'
    return
}
if (-not $Dir -or -not $Version) { throw 'signing needs -Dir and -Version' }
$Dir = (Resolve-Path $Dir).Path
$sumsFile = Join-Path $Dir 'SHA256SUMS'

function Get-Hex([string]$Path) { (Get-FileHash $Path -Algorithm SHA256).Hash.ToLowerInvariant() }

# What is signed is what was built and tried.
$listed = @{}
foreach ($line in Get-Content $sumsFile) {
    $hash, $name = $line -split '  ', 2
    $listed[$name] = $hash
}
$present = @(Get-ChildItem $Dir -File | Where-Object Name -ne 'SHA256SUMS')
if ($present.Count -ne $listed.Count) { throw 'SHA256SUMS does not list exactly the files that are there.' }
foreach ($file in $present) {
    if ($listed[$file.Name] -ne (Get-Hex $file.FullName)) { throw "$($file.Name) is not what SHA256SUMS lists." }
    if (-not $file.Name.StartsWith("udm-$Version-")) { throw "$($file.Name) is not of version $Version." }
}

$channel = if ($Version.Contains('-')) { 'beta' } else { 'stable' }
& $Signer sign (Join-Path $Dir "udm-$Version-windows-x64.udmapp") --version $Version --channel $channel --out $Dir
if ($LASTEXITCODE -ne 0) { throw 'Signing failed.' }
# Read back as an installation reads it.
$said = & $Signer verify (Join-Path $Dir "udm-$channel.release")
if ($LASTEXITCODE -ne 0) { throw 'The signature does not hold.' }
if ($said -cne "$channel $Version") { throw "The signed description says '$said', not '$channel $Version'." }

Get-ChildItem $Dir -File | Where-Object Name -ne 'SHA256SUMS' | Sort-Object Name |
    ForEach-Object { '{0}  {1}' -f (Get-Hex $_.FullName), $_.Name } |
    Set-Content $sumsFile -Encoding ascii
Write-Host "Signed version $Version ($channel)."
