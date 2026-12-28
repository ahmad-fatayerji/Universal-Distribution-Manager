# Starts a GUI program, takes a picture of its own window only, then stops the process it started.
#
#   screenshot.ps1 -Exe udm.exe -Out a.png -ArgLine "--demo --page library"
#
# With -Do the running app is operated first, without moving the pointer or taking the focus. That needs a
# debug build with `--features driver`. Commands are separated by `;`, for example:
#
#   -Do "click label:Patches; wait 300; screenshot D:\shots\menu.png; key escape tab tab"
#
# click|move id:X or label:"Some name" or role:button or X Y (add nth=1, within="id"), key, type, scroll, drag,
# wait, resize, find role:button (lists what can be reached), screenshot. A final picture always goes to -Out.
param([Parameter(Mandatory)][string]$Exe, [Parameter(Mandatory)][string]$Out, [string]$ArgLine = '', [string]$Do = '',
  [int]$WaitMs = 1500, [switch]$Keep, [switch]$Foreground)

# Other people may be using this computer: the app opens without taking focus.
if (-not $Foreground) { $ArgLine = "--background $ArgLine".Trim() }

if ($Do) {
  $start = New-Object System.Diagnostics.ProcessStartInfo $Exe, $ArgLine
  $start.UseShellExecute = $false
  $start.RedirectStandardInput = $true
  $start.RedirectStandardOutput = $true
  $start.StandardOutputEncoding = [System.Text.Encoding]::UTF8
  $start.EnvironmentVariables['GPUI_KIT_DRIVER'] = 'stdin'
  $p = [System.Diagnostics.Process]::Start($start)
  # Names may contain any character, such as the dots in "Share...".
  $keys = New-Object System.IO.StreamWriter $p.StandardInput.BaseStream, (New-Object System.Text.UTF8Encoding $false)
  $keys.AutoFlush = $true
  try {
    $commands = @("wait $WaitMs") + ($Do -split ';' | ForEach-Object { $_.Trim() } | Where-Object { $_ })
    foreach ($command in $commands + @("screenshot `"$($Out.Replace('\', '/'))`"")) {
      $keys.WriteLine($command.Replace('\', '/'))
      $reply = $p.StandardOutput.ReadLineAsync()
      if (-not $reply.Wait($WaitMs + 20000)) { "no answer to '$command': build with --features driver"; return }
      if ($reply.Result -notmatch '"ok":true') { "$command -> $($reply.Result)" }
      elseif ($command -match '^find') {
        ($reply.Result | ConvertFrom-Json).elements | ForEach-Object {
          "{0,-10} {1}  at {2:0},{3:0} size {4:0}x{5:0}{6}{7}" -f $_.role, $_.label, $_.bounds.x, $_.bounds.y,
            $_.bounds.width, $_.bounds.height, $(if ($_.focused) { ' focused' }), $(if (-not $_.visible) { ' (scrolled away)' })
        }
      }
    }
    "saved $Out"
  } finally { if (-not $Keep -and -not $p.HasExited) { $p.Kill() } }
  return
}

Add-Type -AssemblyName System.Drawing
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class W {
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out R r);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr dc, uint f);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("dwmapi.dll")] public static extern int DwmGetWindowAttribute(IntPtr h, int a, out R r, int size);
  public struct R { public int L,T,Rt,B; }
}
"@
[void][W]::SetProcessDPIAware()
$p = if ($ArgLine) { Start-Process -FilePath $Exe -ArgumentList $ArgLine -PassThru } else { Start-Process -FilePath $Exe -PassThru }
try {
  $deadline = (Get-Date).AddSeconds(15)
  while (-not $p.HasExited -and $p.MainWindowHandle -eq 0 -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 100; $p.Refresh() }
  if ($p.HasExited) { "exited early with code $($p.ExitCode)"; return }
  Start-Sleep -Milliseconds $WaitMs
  $h = $p.MainWindowHandle
  $r = New-Object W+R; [void][W]::GetWindowRect($h, [ref]$r)
  # Windows adds an invisible border for resizing; 9 is DWMWA_EXTENDED_FRAME_BOUNDS, the visible part.
  $v = New-Object W+R; if ([W]::DwmGetWindowAttribute($h, 9, [ref]$v, 16) -ne 0) { $v = $r }
  $whole = New-Object System.Drawing.Bitmap ($r.Rt - $r.L), ($r.B - $r.T)
  $g = [System.Drawing.Graphics]::FromImage($whole); $dc = $g.GetHdc()
  $ok = [W]::PrintWindow($h, $dc, 2); $g.ReleaseHdc($dc); $g.Dispose()
  $visible = New-Object System.Drawing.Rectangle ($v.L - $r.L), ($v.T - $r.T), ($v.Rt - $v.L), ($v.B - $v.T)
  $picture = $whole.Clone($visible, $whole.PixelFormat); $picture.Save($Out); $picture.Dispose(); $whole.Dispose()
  "captured $($visible.Width)x$($visible.Height) ok=$ok mem=$([int]($p.WorkingSet64/1MB))MB"
} finally { if (-not $Keep -and -not $p.HasExited) { Stop-Process -Id $p.Id -Force } }
