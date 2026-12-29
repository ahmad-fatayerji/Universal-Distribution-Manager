<#
.SYNOPSIS
Installs the built setup program for real, installs over it, removes it, and
looks at what is there after each step. Then unpacks and tries the portable zip.

.DESCRIPTION
This changes the account it runs in: programs, Start menu, desktop, registry and
UDM's data folders. It is for a computer that is thrown away afterwards, such as
a runner of a workflow, and refuses to run anywhere else, and where UDM or its
data already exist.

It cannot tell whether the windows of UDM and of its setup look right, nor
whether all this works without administrator rights: a runner has them.

.PARAMETER Dir
The folder with the built files.

.PARAMETER ThisComputerIsThrownAway
Run outside a workflow all the same, for example in Windows Sandbox.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Dir,
    [Parameter(Mandatory)][string]$Version,
    [switch]$ThisComputerIsThrownAway
)

$ErrorActionPreference = 'Stop'

if ($env:GITHUB_ACTIONS -ne 'true' -and -not $ThisComputerIsThrownAway) {
    throw 'This installs and removes UDM in this account. It runs in a workflow only, or with -ThisComputerIsThrownAway.'
}

$Dir = (Resolve-Path $Dir).Path
$setup = Join-Path $Dir "udm-$Version-setup.exe"
$zip = Join-Path $Dir "udm-$Version-windows-x64-portable.zip"

$program = Join-Path $env:LOCALAPPDATA 'Programs\UDM'
$updates = "$program.update"
$app = Join-Path $program 'udm.exe'
$roaming = Join-Path $env:APPDATA 'UDM'
$local = Join-Path $env:LOCALAPPDATA 'UDM'
$menu = Join-Path ([Environment]::GetFolderPath('Programs')) 'UDM.lnk'
$desktop = Join-Path ([Environment]::GetFolderPath('Desktop')) 'UDM.lnk'
$software = 'Registry::HKEY_CURRENT_USER\Software'
$entry = "$software\Microsoft\Windows\CurrentVersion\Uninstall\UDM"
$run = "$software\Microsoft\Windows\CurrentVersion\Run"
$fileTypes = @{ '.udmpatch' = 'UDM.Patch'; '.udmlist' = 'UDM.FileList'; '.udmaddon' = 'UDM.Addon' }

function Assert([bool]$Condition, [string]$What) {
    if (-not $Condition) { throw "Not as it should be: $What" }
}

function Step([string]$What) { Write-Host "--- $What" }

# The value of a key, and nothing when the key or the value is not there.
function Get-Value([string]$Key, [string]$Name) {
    if (-not (Test-Path -LiteralPath $Key)) { return $null }
    (Get-Item -LiteralPath $Key).GetValue($Name)
}

# The exit code of a program, which is given a limit so that a window that
# nobody sees cannot hold the run for ever.
function Invoke-Program([string]$Path, [string[]]$Arguments, [string]$Output, [int]$Seconds = 180) {
    $options = @{ FilePath = $Path; PassThru = $true }
    if ($Arguments) { $options.ArgumentList = $Arguments }
    if ($Output) { $options.RedirectStandardOutput = $Output }
    $process = Start-Process @options
    # Without this Windows PowerShell forgets the exit code.
    $null = $process.Handle
    if (-not $process.WaitForExit($Seconds * 1000)) {
        Stop-Process -Id $process.Id -Force
        throw "$Path $Arguments did not end within $Seconds seconds"
    }
    $process.ExitCode
}

function Get-Target([string]$Link) {
    (New-Object -ComObject WScript.Shell).CreateShortcut($Link).TargetPath
}

function Test-Installed {
    foreach ($name in 'udm.exe', 'udm-cli.exe', 'udm-updater.exe') {
        Assert (Test-Path -LiteralPath (Join-Path $program $name)) "$name is installed"
    }
    Assert (@(Get-ChildItem -LiteralPath $program -Force).Count -eq 3) 'nothing else is in the program folder'
    # udm.exe too: without what the setup file carries behind it.
    foreach ($name in 'udm.exe', 'udm-cli.exe', 'udm-updater.exe') {
        $installed = (Get-FileHash -LiteralPath (Join-Path $program $name)).Hash
        Assert ($installed -eq (Get-FileHash -LiteralPath (Join-Path $portable $name)).Hash) "$name is the built one"
    }
    Assert ((Get-Value $entry 'DisplayName') -eq 'UDM') 'UDM is in the list of apps'
    Assert ((Get-Value $entry 'DisplayVersion') -ceq $Version) "the list of apps says version $Version"
    Assert ((Get-Value $entry 'InstallLocation') -eq $program) 'the list of apps names the folder'
    Assert ((Get-Value $entry 'UninstallString') -eq "`"$app`" --uninstall") 'the list of apps can uninstall'
    Assert ((Get-Value $entry 'NoModify') -eq 1) 'there is nothing to modify'
    Assert ((Get-Target $menu) -eq $app) 'the Start menu opens UDM'
    foreach ($extension in $fileTypes.Keys) {
        $class = $fileTypes[$extension]
        Assert ((Get-Value "$software\Classes\$extension" '') -eq $class) "$extension belongs to UDM"
        $command = Get-Value "$software\Classes\$class\shell\open\command" ''
        Assert ($command -eq "`"$app`" `"%1`"") "$extension opens in UDM"
    }
    $said = Join-Path $work 'version.txt'
    Assert ((Invoke-Program (Join-Path $program 'udm-cli.exe') @('--version') $said) -eq 0) 'udm-cli runs'
    Assert ((Get-Content $said -Raw).Trim() -ceq "udm-cli $Version") "udm-cli says version $Version"
}

# What UDM is for, done by the installed program: a patch from one folder to
# another one is made and applied. Everything stays in the working folder.
function Test-Patching {
    $old = Join-Path $work 'patching\old'
    $new = Join-Path $work 'patching\new'
    $patch = Join-Path $work 'patching\new.udmpatch'
    foreach ($folder in $old, $new) { New-Item -ItemType Directory $folder | Out-Null }
    $bytes = New-Object byte[] 500000
    (New-Object Random 1).NextBytes($bytes)
    [IO.File]::WriteAllBytes((Join-Path $old 'level.pak'), $bytes)
    Set-Content -LiteralPath (Join-Path $old 'gone.txt') -Value 'old' -Encoding ascii
    $bytes[1000] = $bytes[1000] -bxor 1
    [IO.File]::WriteAllBytes((Join-Path $new 'level.pak'), $bytes)
    Set-Content -LiteralPath (Join-Path $new 'added.txt') -Value 'new' -Encoding ascii

    $common = '--ephemeral-identity', '--data', (Join-Path $work 'patching\data'), 'patch'
    foreach ($arguments in @('create', '--old', $old, '--new', $new, '--output', $patch), @('apply', $patch, '--to', $old, '--yes')) {
        & (Join-Path $program 'udm-cli.exe') @common @arguments | Out-Host
        Assert ($LASTEXITCODE -eq 0) "udm-cli patch $($arguments[0]) ends with 0, not $LASTEXITCODE"
    }
    Assert ((Get-Item -LiteralPath $patch).Length -lt 250000) 'the patch is much smaller than the folder'
    # Files only: UDM leaves a folder of its own beside them.
    $found = @(Get-ChildItem -LiteralPath $old -File -Force | ForEach-Object Name | Sort-Object)
    Assert (($found -join ' ') -eq 'added.txt level.pak') "the folder holds the files of the new version, not $found"
    foreach ($name in $found) {
        $wanted = (Get-FileHash -LiteralPath (Join-Path $new $name)).Hash
        Assert ((Get-FileHash -LiteralPath (Join-Path $old $name)).Hash -eq $wanted) "$name is that of the new version"
    }
}

# What is not UDM's, and so must be there unchanged at the end.
function New-Neighbours {
    foreach ($path in $neighbours) {
        New-Item -ItemType Directory -Force (Split-Path $path) | Out-Null
        Set-Content -LiteralPath $path -Value "not UDM's" -Encoding ascii
    }
    New-Item -Force "$software\Classes\.udm-neighbour" | Out-Null
    Set-Item -LiteralPath "$software\Classes\.udm-neighbour" -Value 'Neighbour.File'
    if (-not (Test-Path -LiteralPath $run)) { New-Item -Force $run | Out-Null }
    New-ItemProperty -LiteralPath $run -Name 'UdmNeighbour' -Value 'neighbour.exe' -Force | Out-Null
}

function Test-Neighbours {
    foreach ($path in $neighbours) {
        Assert (Test-Path -LiteralPath $path) "$path is still there"
        Assert ((Get-Content -LiteralPath $path -Raw).Trim() -eq "not UDM's") "$path is unchanged"
    }
    Assert ((Get-Value "$software\Classes\.udm-neighbour" '') -eq 'Neighbour.File') 'another file type is left alone'
    Assert ((Get-Value $run 'UdmNeighbour') -eq 'neighbour.exe') 'another start-up entry is left alone'
}

function New-Data {
    foreach ($root in $roaming, $local) {
        New-Item -ItemType Directory -Force (Join-Path $root 'logs') | Out-Null
        Set-Content -LiteralPath (Join-Path $root 'udm.db') -Value 'data' -Encoding ascii
        Set-Content -LiteralPath (Join-Path $root 'logs\udm.log') -Value 'data' -Encoding ascii
    }
}

# Uninstalling goes on in a copy of the program after the first one has ended,
# so its end is told by what is gone, and by that copy ending too.
function Uninstall([string[]]$More) {
    Assert ((Invoke-Program $app (@('--uninstall', '/S') + $More)) -eq 0) 'uninstalling starts'
    $until = (Get-Date).AddSeconds(120)
    while ((Test-Path -LiteralPath $entry) -or (Test-Path -LiteralPath $program) -or
        (Get-Process -Name udm -ErrorAction SilentlyContinue)) {
        Assert ((Get-Date) -lt $until) 'uninstalling ends within two minutes'
        Start-Sleep -Milliseconds 500
    }
}

function Test-Removed {
    foreach ($path in $program, $updates, $menu, $desktop, $entry) {
        Assert (-not (Test-Path -LiteralPath $path)) "$path is gone"
    }
    Assert ($null -eq (Get-Value $run 'UDM')) 'UDM no longer starts at sign-in'
    foreach ($extension in $fileTypes.Keys) {
        Assert (-not (Test-Path -LiteralPath "$software\Classes\$extension")) "$extension is gone"
        Assert (-not (Test-Path -LiteralPath "$software\Classes\$($fileTypes[$extension])")) `
            "$($fileTypes[$extension]) is gone"
    }
}

foreach ($path in $program, $updates, $roaming, $local, $menu, $desktop, $entry) {
    if (Test-Path -LiteralPath $path) { throw "$path exists already: UDM is or was used in this account." }
}

$work = Join-Path ([IO.Path]::GetTempPath()) "udm-install-test-$PID"
$portable = Join-Path $work 'portable'
New-Item -ItemType Directory $portable | Out-Null
$neighbours = @(
    (Join-Path $env:LOCALAPPDATA 'Programs\udm-neighbour\keep.txt'),
    (Join-Path $env:APPDATA 'udm-neighbour\keep.txt'),
    (Join-Path $env:LOCALAPPDATA 'udm-neighbour\keep.txt'),
    (Join-Path (Split-Path $menu) 'udm-neighbour.txt'),
    (Join-Path (Split-Path $desktop) 'udm-neighbour.txt')
)

Step 'The portable zip unpacks and runs'
Expand-Archive -LiteralPath $zip -DestinationPath $portable
$names = @(Get-ChildItem -LiteralPath $portable -Force | ForEach-Object Name | Sort-Object)
Assert (($names -join ' ') -eq 'udm-cli.exe udm-updater.exe udm.exe') "the zip holds the three programs, not $names"
$said = Join-Path $work 'portable.txt'
Assert ((Invoke-Program (Join-Path $portable 'udm-cli.exe') @('--version') $said) -eq 0) 'the portable udm-cli runs'
Assert ((Get-Content $said -Raw).Trim() -ceq "udm-cli $Version") "the portable udm-cli says version $Version"
# A copy that was not installed has nothing to remove, and says so.
$exit = Invoke-Program (Join-Path $portable 'udm.exe') @('--uninstall', '/S')
Assert ($exit -eq 5) "a portable copy refuses to uninstall with 5, not $exit"

New-Neighbours

Step 'A damaged setup file is refused and changes nothing'
$damaged = Join-Path $work 'damaged-setup.exe'
$bytes = [IO.File]::ReadAllBytes($setup)
$bytes[$bytes.Length - 100] = $bytes[$bytes.Length - 100] -bxor 1
[IO.File]::WriteAllBytes($damaged, $bytes)
$exit = Invoke-Program $damaged @('/S')
Assert ($exit -eq 4) "a damaged setup file ends with 4, not $exit"
foreach ($path in $program, $updates, $menu, $entry) {
    Assert (-not (Test-Path -LiteralPath $path)) "a damaged setup file leaves no $path"
}

Step 'A first installation'
$exit = Invoke-Program $setup @('/S')
Assert ($exit -eq 0) "setup ends with 0, not $exit"
Test-Installed
Assert (-not (Test-Path -LiteralPath $desktop)) 'no desktop shortcut unless chosen'
Assert ($null -eq (Get-Value $run 'UDM')) 'no start at sign-in unless chosen'

Step 'Installing again keeps what was chosen'
$shortcut = (New-Object -ComObject WScript.Shell).CreateShortcut($desktop)
$shortcut.TargetPath = $app
$shortcut.Save()
New-ItemProperty -LiteralPath $run -Name 'UDM' -Value "`"$app`" --background" -Force | Out-Null
$exit = Invoke-Program $setup @('/S')
Assert ($exit -eq 0) "setup over an installation ends with 0, not $exit"
Test-Installed
Assert ((Get-Target $desktop) -eq $app) 'the desktop shortcut stays'
Assert ((Get-Value $run 'UDM') -eq "`"$app`" --background") 'the start at sign-in stays'

Step 'The installed programs do their work'
Test-Patching

Step 'The installed app loads and reads its command line'
$said = Join-Path $work 'help.txt'
$exit = Invoke-Program $app @('--help') $said
Assert ($exit -eq 0) "udm.exe --help ends with 0, not $exit"
Assert ((Get-Content $said -Raw) -match '--demo') 'udm.exe --help prints its options'

# Not a condition: a runner may have no usable graphics, so what happens here
# says nothing certain either way. It is only reported.
Step 'Whether the app stays open here'
$demo = Start-Process -FilePath $app -ArgumentList '--demo' -PassThru
$null = $demo.Handle
if ($demo.WaitForExit(30000)) {
    Write-Host "::warning title=The window could not be checked::udm.exe --demo ended by itself with $($demo.ExitCode)."
}
else {
    $demo.Refresh()
    $window = if ($demo.MainWindowHandle -ne 0) { 'with a window' } else { 'without a window that Windows reports' }
    Write-Host "::notice title=The app ran::udm.exe --demo was still running after 30 seconds, $window."
    Stop-Process -Id $demo.Id -Force
    $demo.WaitForExit()
}

Step 'Uninstalling keeps the data'
New-Data
Uninstall @()
Test-Removed
Assert (Test-Path -LiteralPath (Join-Path $roaming 'udm.db')) 'the data stays'
Assert (Test-Path -LiteralPath (Join-Path $local 'logs\udm.log')) 'the local data stays'
Test-Neighbours

Step 'Uninstalling with the data'
$exit = Invoke-Program $setup @('/S')
Assert ($exit -eq 0) "setup after uninstalling ends with 0, not $exit"
Test-Installed
New-Data
Uninstall @('--delete-data')
Test-Removed
Assert (-not (Test-Path -LiteralPath $roaming)) 'the data is gone'
Assert (-not (Test-Path -LiteralPath $local)) 'the local data is gone'
Test-Neighbours

# A program that runs cannot delete itself, so the copy that uninstalled stays in
# the temporary folder until the next uninstall.
$copies = @(Get-ChildItem ([IO.Path]::GetTempPath()) -Directory -Filter 'udm-uninstall-*')
Write-Host "Copies of the uninstaller left in the temporary folder: $($copies.Count)"
Assert ($copies.Count -le 1) 'at most the copy of the last uninstall stays'

Write-Host "Version $Version installs, installs again and uninstalls."
