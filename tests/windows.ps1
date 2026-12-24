# Goes through a whole life on a real Windows machine: download, install, open,
# questions, mouse driver, doctor, update, remove. Meant for a throwaway machine,
# because it installs a mouse driver. Pictures and the report go in -Out.
param([Parameter(Mandatory)][string]$Exe, [string]$Out = "windows-results", [string]$Older = "")
$ErrorActionPreference = "Stop"
New-Item -ItemType Directory -Force $Out | Out-Null
$Out = (Resolve-Path $Out).Path
$script:bad = 0
function Say($t) { Write-Host $t; Add-Content "$Out/log.txt" $t }
function Check($name, $ok, $more = "") { if (-not $ok) { $script:bad++ }; Say ("{0}  {1} {2}" -f $(if ($ok) { "PASS" } else { "FAIL" }), $name, $more) }
function WaitFor($seconds, [scriptblock]$what) {
  $end = (Get-Date).AddSeconds($seconds)
  while ((Get-Date) -lt $end) { try { if (& $what) { return $true } } catch {}; Start-Sleep -Milliseconds 300 }
  $false
}

Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type @"
using System; using System.Text; using System.Runtime.InteropServices;
public static class W {
  [StructLayout(LayoutKind.Sequential)] public struct P { public int X, Y; }
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowW(string c, string t);
  [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref P p);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, int x, int y, int d, IntPtr e);
  [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern void keybd_event(byte k, byte s, uint f, IntPtr e);
}
"@
[W]::SetProcessDPIAware() | Out-Null
function Window { [W]::FindWindowW("Window Class", "CurvePaw") }
function Box { [W]::FindWindowW("#32770", "CurvePaw") }
$script:n = 0
function Shot($name) {
  $script:n++
  $b = [System.Windows.Forms.SystemInformation]::VirtualScreen
  $i = New-Object System.Drawing.Bitmap $b.Width, $b.Height
  $g = [System.Drawing.Graphics]::FromImage($i); $g.CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size)
  $i.Save(("{0}/{1:d2}-{2}.png" -f $Out, $script:n, $name)); $g.Dispose(); $i.Dispose()
}
# New machines open a Start menu and a Linux prompt by themselves, over everything.
function Front {
  Stop-Process -Name wsl, wslhost, StartMenuExperienceHost -Force -ErrorAction SilentlyContinue
  Start-Sleep 1
  # Windows only lets a script move a window forward while Alt is down.
  [W]::keybd_event(0x12, 0, 0, [IntPtr]::Zero); [W]::SetForegroundWindow((Window)) | Out-Null; [W]::keybd_event(0x12, 0, 2, [IntPtr]::Zero)
  Start-Sleep 1
  [W]::GetForegroundWindow() -eq (Window)
}
function ClickAt($x, $y) {
  $h = Window; $p = New-Object W+P; $p.X = $x; $p.Y = $y
  [W]::ClientToScreen($h, [ref]$p) | Out-Null
  [W]::SetCursorPos($p.X, $p.Y) | Out-Null; Start-Sleep -Milliseconds 250
  [W]::mouse_event(2, 0, 0, 0, [IntPtr]::Zero); Start-Sleep -Milliseconds 80; [W]::mouse_event(4, 0, 0, 0, [IntPtr]::Zero)
  Start-Sleep -Milliseconds $pause
}
function Doctor($name, [switch]$quiet) {
  $p = Start-Process $installed -ArgumentList "--doctor", "--report", "`"$Out/$name.txt`"" -PassThru
  if (-not $p.WaitForExit(40000)) { Check "doctor answers ($name)" $false; $p.Kill(); return "" }
  $t = Get-Content -Raw "$Out/$name.txt"; if (-not $quiet) { Say "--- doctor: $name`n$t---" }; $t
}

# Opens a file directly, so a server's own "are you sure" box can't hold it up.
function Open($exe, $seconds = 30) {
  $i = New-Object Diagnostics.ProcessStartInfo $exe; $i.UseShellExecute = $false
  $p = [Diagnostics.Process]::Start($i); $p.WaitForExit($seconds * 1000)
}
function Diagnose {
  Get-Process CurvePaw, WerFault, installer -ErrorAction SilentlyContinue | ForEach-Object { Say "  process $($_.Id) $($_.Path) '$($_.MainWindowTitle)'" }
  if (Test-Path "$env:APPDATA\CurvePaw\crash.log") { Say (Get-Content -Raw "$env:APPDATA\CurvePaw\crash.log") }
  Get-WinEvent -FilterHashtable @{ LogName = "Application"; Level = 2; StartTime = (Get-Date).AddMinutes(-10) } -ErrorAction SilentlyContinue |
    Where-Object Message -match "CurvePaw" | Select-Object -First 3 | ForEach-Object { Say "  $($_.Message)" }
}
trap { Say "STOPPED: $_`n$($_.ScriptStackTrace)"; Diagnose; Shot "stopped"; exit 99 }

# An ARM machine imitates this app's processor and draws slowly.
$arm = (Get-CimInstance Win32_Processor | Select-Object -First 1).Architecture -eq 12
$pause = if ($arm) { 4000 } else { 900 }

$os = Get-CimInstance Win32_OperatingSystem
Say "$($os.Caption) $($os.Version).$((Get-ItemProperty "HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion").UBR) $env:PROCESSOR_ARCHITECTURE, admin: $(([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole('Administrators'))"
$installed = "$env:LOCALAPPDATA\Programs\CurvePaw\CurvePaw.exe"
$start = "$([Environment]::GetFolderPath('Programs'))\CurvePaw.lnk"
$doctorLink = "$([Environment]::GetFolderPath('Programs'))\CurvePaw Doctor.lnk"
$desktop = "$([Environment]::GetFolderPath('Desktop'))\CurvePaw.lnk"
$entry = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\CurvePaw"
$data = "$env:APPDATA\CurvePaw"

# One open, the way someone opens a download.
$dl = New-Item -ItemType Directory -Force "$env:TEMP\a download & more"
Copy-Item $Exe "$dl\CurvePaw.exe"
Set-Content "$dl\CurvePaw.exe" -Stream Zone.Identifier "[ZoneTransfer]`r`nZoneId=3"
Check "the download finishes by itself" (Open "$dl\CurvePaw.exe")
Check "its window opens" (WaitFor 30 { (Window) -ne [IntPtr]::Zero })
Start-Sleep 3
Shot "first-open"
Check "installed the same file" ((Test-Path $installed) -and (Get-FileHash $installed).Hash -eq (Get-FileHash $Exe).Hash)
$run = @(Get-Process CurvePaw -ErrorAction SilentlyContinue)
Check "runs from its own folder, once" ($run.Count -eq 1 -and $run[0].Path -eq $installed) "$($run.Count): $($run.Path -join ', ')"
if (-not $arm) { Check "window opens in front" ([W]::GetForegroundWindow() -eq (Window)) }
if ($script:bad) { Diagnose }
$sh = New-Object -ComObject WScript.Shell
foreach ($l in $start, $desktop, $doctorLink) { Check "shortcut $(Split-Path $l -Leaf)" ((Test-Path $l) -and $sh.CreateShortcut($l).TargetPath -eq $installed) $l }
$id = (New-Object -ComObject Shell.Application).NameSpace((Split-Path $start)).ParseName((Split-Path $start -Leaf)).ExtendedProperty("System.AppUserModel.ID")
Check "taskbar id on the shortcut" ($id -eq "CurvePaw.CurvePaw") $id
Check "listed in Windows' app list" ((Get-ItemProperty $entry).DisplayName -eq "CurvePaw") (Get-ItemProperty $entry).DisplayVersion
Check "no download mark on the installed copy" (-not (Get-Item $installed -Stream Zone.Identifier -ErrorAction SilentlyContinue))

# The same file again: one copy, and it comes to the front.
Remove-Item $desktop
Open "$dl\CurvePaw.exe" | Out-Null; Start-Sleep 3
Check "opening it again keeps one copy" (@(Get-Process CurvePaw).Count -eq 1)
Check "a deleted desktop shortcut stays deleted" (-not (Test-Path $desktop))

Doctor "doctor-before" | Out-Null

# The one-page setup. The long way first: every question, then back again.
Check "window can come to the front" (WaitFor 20 { Front })
Shot "one-page"
ClickAt 236 518
foreach ($i in 1..5) { if ($arm) { Front | Out-Null }; ClickAt 175 518 }
Shot "last-question"
# A slow machine can lose this click to another window, so it gets a second try.
function Saved { try { (Get-Content -Raw "$data\profile.json" | ConvertFrom-Json).setup_done } catch { $false } }
$finish = 180
# Windows 11 finishes the long way, which also asks for the taskbar pin. Server
# takes the short way, the one button most people press.
if ($os.ProductType -ne 1) { foreach ($i in 1..6) { ClickAt 84 518 }; Shot "one-page-again"; $finish = 80 }
Check "nothing is saved before the last button" (-not (Saved))
foreach ($i in 1..2) { if (-not (Saved)) { Front | Out-Null; ClickAt $finish 518; WaitFor 20 { Saved } | Out-Null } }
Shot "finish"
# Windows 11 asks about the taskbar in the bottom right corner. Say Yes. Server never asks.
if ($os.ProductType -eq 1) {
  Start-Sleep 8; Shot "pin"
  $s = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
  [W]::SetCursorPos($s.Width - 283, $s.Height - 93) | Out-Null; Start-Sleep -Milliseconds 400
  [W]::mouse_event(2, 0, 0, 0, [IntPtr]::Zero); Start-Sleep -Milliseconds 80; [W]::mouse_event(4, 0, 0, 0, [IntPtr]::Zero)
  Check "pinned to the taskbar" (WaitFor 20 { Get-ChildItem "$env:APPDATA\Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar" -Filter "*CurvePaw*" })
  Front | Out-Null; Start-Sleep 3; Shot "pinned"
}
Check "questions are saved" (WaitFor 45 { Saved })
Check "starts with Windows" ((Get-ItemProperty "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run").CurvePaw -eq "`"$installed`" --minimized")

if (-not $arm) {
  $svc = "HKLM:\SYSTEM\CurrentControlSet\Services\rawaccel"
  Check "the driver installs from that one button" (WaitFor 90 { Test-Path $svc })
  Start-Sleep 4
  Shot "driver-in"
  $f = (Get-ItemProperty "HKLM:\SYSTEM\CurrentControlSet\Control\Class\{4d36e96f-e325-11ce-bfc1-08002be10318}").UpperFilters
  Check "the driver is on the mouse list" ($f -contains "rawaccel") ($f -join ", ")
  Check "its installer closed by itself" (-not (Get-Process installer -ErrorAction SilentlyContinue))
  $t = Doctor "doctor-needs-restart"
  Check "doctor asks for the restart" ($t -match "Restart your PC to finish")
  # This machine can't restart, so the driver is started by hand instead.
  Say ((sc.exe start rawaccel) -join "`n")
  $live = WaitFor 60 { Start-Sleep 4; (Doctor "doctor-live" -quiet) -match "Your curve is in the driver" }
  Check "the curve reaches the real driver by itself" $live
  Shot "live"
}

# A stand-in for Call of Duty: its program name, a full screen, a hidden pointer,
# and its settings file. Nothing in the window's title gives it away.
$cod = "$env:LOCALAPPDATA\Activision\Call of Duty\players\1234"
New-Item -ItemType Directory -Force $cod | Out-Null
Set-Content "$cod\g.cod26.1.0.l.txt" "MouseHorizontalSensibility@0;1;2 = 6.25 // 0.01 to 100"
$game = "$env:TEMP\cod26-cod.exe"
$source = 'using System.Windows.Forms; class G { [System.STAThread] static void Main() { var f = new Form { Text = "stand-in", FormBorderStyle = FormBorderStyle.None, WindowState = FormWindowState.Maximized, TopMost = true, BackColor = System.Drawing.Color.DarkSlateGray }; f.Shown += (a, b) => { f.Activate(); Cursor.Hide(); }; Application.Run(f); } }'
[IO.File]::WriteAllText("$env:TEMP\game.cs", $source)
& "$env:WINDIR\Microsoft.NET\Framework64\v4.0.30319\csc.exe" /nologo /target:winexe /out:$game /r:System.Windows.Forms.dll /r:System.Drawing.dll "$env:TEMP\game.cs" | Out-Null
function Prefs { (Get-Content -Raw "$data\profile.json" | ConvertFrom-Json).prefs }
Check "starts out on another game" ((Prefs).game -ne "CallOfDuty") (Prefs).game
$g = Start-Process $game -PassThru; Start-Sleep 3
$b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
[W]::SetCursorPos($b.Width / 2, $b.Height / 2) | Out-Null; [W]::mouse_event(2, 0, 0, 0, [IntPtr]::Zero); [W]::mouse_event(4, 0, 0, 0, [IntPtr]::Zero)
Shot "stand-in-game"
Check "finds Call of Duty by itself" (WaitFor 60 { (Prefs).game -eq "CallOfDuty" }) (Prefs).game
$g.Kill()
Check "takes the sensitivity from its settings" (WaitFor 75 { (Prefs).game_sens -eq 6.25 }) (Prefs).game_sens
Check "doesn't watch its screen unless told to" (-not (Prefs).watch_strict)
$t = Doctor "doctor-after-game"
Check "the doctor looks at the mouse's DPI" ($t -match "DPI")
Check "no button stayed held" ($t -notmatch "stayed held" -and -not (Test-Path "$data\clicks.log"))

# Closing only hides it.
[W]::PostMessageW((Window), 0x10, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null; Start-Sleep 2
Check "closing the window keeps it learning" ((@(Get-Process CurvePaw).Count -eq 1) -and [W]::IsIconic((Window)))
Start-Process $installed; Start-Sleep 3
Check "opening it brings the window back" ((@(Get-Process CurvePaw).Count -eq 1) -and -not [W]::IsIconic((Window)))

# The doctor's own window, and one repair.
Remove-Item $start
$p = Start-Process $installed -ArgumentList "--doctor" -PassThru
Check "the doctor shows a message" (WaitFor 30 { (Box) -ne [IntPtr]::Zero }); Start-Sleep 1
Shot "doctor-box"
[W]::PostMessageW((Box), 0x111, [IntPtr]6, [IntPtr]::Zero) | Out-Null
Check "the doctor puts the Start menu entry back" (WaitFor 30 { Test-Path $start })
Start-Sleep 5; Shot "doctor-after"
if (-not $p.HasExited) { $p.Kill() }

# Nothing newer is published than the one being tested.
$p = Start-Process $installed -ArgumentList "--update" -PassThru; $p.WaitForExit(60000) | Out-Null
Check "it can read the list of new versions" ($p.ExitCode -eq 0) $p.ExitCode

# An update while it is running: the same file with a changed ending.
Copy-Item $Exe "$dl\New.exe"
$s = [IO.File]::OpenWrite("$dl\New.exe"); $s.Seek(0, "End") | Out-Null; $s.Write([byte[]](1..16), 0, 16); $s.Close()
$was = (Get-Process CurvePaw).Id
Open "$dl\New.exe" | Out-Null
Check "an update replaces the running copy" (WaitFor 30 { $q = @(Get-Process CurvePaw); $q.Count -eq 1 -and $q[0].Id -ne $was -and (Get-FileHash $installed).Hash -eq (Get-FileHash "$dl\New.exe").Hash })
Check "the profile survives an update" ((Get-Content -Raw "$data\profile.json" | ConvertFrom-Json).setup_done)
Start-Sleep 3; Shot "updated"
$mem = [math]::Round((Get-Process CurvePaw).WorkingSet64 / 1MB); Say "memory in use: $mem MB"

# And gone again.
$p = Start-Process $installed -ArgumentList "--uninstall", "--quiet" -PassThru; $p.WaitForExit(40000) | Out-Null
Check "everything is removed" (WaitFor 25 { -not (Test-Path (Split-Path $installed)) -and -not (Test-Path $start) -and -not (Test-Path $doctorLink) -and -not (Test-Path $entry) })
Check "it no longer starts with Windows" ($null -eq (Get-ItemProperty "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run").CurvePaw)
Check "what it learned is kept" (Test-Path "$data\profile.json")

# An older build updates itself to the one published on GitHub, for real.
if ($Older) {
  # Versions up to 0.3.0 don't know Call of Duty, and this can land on one.
  Get-ChildItem "$data\profile*.json" | ForEach-Object { Set-Content $_ ((Get-Content -Raw $_) -replace '"CallOfDuty"', '"Other"') -NoNewline }
  Open (Resolve-Path $Older).Path | Out-Null
  Check "the older one opens" (WaitFor 30 { (Window) -ne [IntPtr]::Zero }); Start-Sleep 3
  $was = (Get-FileHash $installed).Hash; $v = (Get-ItemProperty $entry).DisplayVersion
  $p = Start-Process $installed -ArgumentList "--update" -PassThru; $p.WaitForExit(90000) | Out-Null
  Check "it finds and starts the new version" ($p.ExitCode -eq 2) $p.ExitCode
  Check "it updates itself and opens again" (WaitFor 60 { $q = @(Get-Process CurvePaw); $q.Count -eq 1 -and $q[0].Path -eq $installed -and (Get-FileHash $installed).Hash -ne $was }) "$v to $((Get-ItemProperty $entry).DisplayVersion), $((Get-FileHash $installed).Hash)"
  Check "the profile survives that too" ((Get-Content -Raw "$data\profile.json" | ConvertFrom-Json).setup_done)
  Open $installed 1 | Out-Null
  $p = Start-Process $installed -ArgumentList "--uninstall", "--quiet" -PassThru; $p.WaitForExit(40000) | Out-Null
}
if (Test-Path "$data\crash.log") { Say "--- crash.log`n$(Get-Content -Raw "$data\crash.log")"; Check "no crashes" $false }
Say "$script:bad failed"
exit $script:bad
