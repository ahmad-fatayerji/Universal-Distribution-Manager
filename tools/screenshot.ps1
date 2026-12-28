param([string]$Exe,[string]$Out,[string]$ArgLine='',[int]$WaitMs=3500,[switch]$Keep)
# Launches a GUI program, captures only its own window with PrintWindow, then stops the process it started.
Add-Type -AssemblyName System.Drawing
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class W {
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out R r);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr dc, uint f);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  public struct R { public int L,T,Rt,B; }
}
"@
[void][W]::SetProcessDPIAware()
$p = if ($ArgLine) { Start-Process -FilePath $Exe -ArgumentList $ArgLine -PassThru } else { Start-Process -FilePath $Exe -PassThru }
try {
  $deadline=(Get-Date).AddSeconds(15)
  while(-not $p.HasExited -and $p.MainWindowHandle -eq 0 -and (Get-Date) -lt $deadline){ Start-Sleep -Milliseconds 100; $p.Refresh() }
  if($p.HasExited){ "exited early with code $($p.ExitCode)"; return }
  Start-Sleep -Milliseconds $WaitMs
  $r=New-Object W+R; [void][W]::GetWindowRect($p.MainWindowHandle,[ref]$r)
  $w=$r.Rt-$r.L; $h=$r.B-$r.T
  $b=New-Object System.Drawing.Bitmap $w,$h; $g=[System.Drawing.Graphics]::FromImage($b); $dc=$g.GetHdc()
  $ok=[W]::PrintWindow($p.MainWindowHandle,$dc,2); $g.ReleaseHdc($dc); $b.Save($Out); $g.Dispose(); $b.Dispose()
  "captured ${w}x${h} ok=$ok title='$($p.MainWindowTitle)' mem=$([int]($p.WorkingSet64/1MB))MB"
} finally { if(-not $Keep -and -not $p.HasExited){ Stop-Process -Id $p.Id -Force } }
