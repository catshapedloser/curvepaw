# GitHub's machines have no graphics card. Mesa draws with the processor instead,
# so the window can open there. Real PCs don't need this.
$ErrorActionPreference = "Stop"
$v = "26.3.1"
$f = "$env:TEMP\mesa.7z"
Invoke-WebRequest "https://github.com/pal1000/mesa-dist-win/releases/download/$v/mesa3d-$v-release-msvc.7z" -OutFile $f
if ((Get-FileHash $f).Hash -ne "64e84cf13d67dd354640bf443ed0445e6a83afd06a5729f0750b3744d633b3f1") { throw "Mesa isn't the expected file" }
7z x $f "-o$env:TEMP\mesa" -y | Out-Null
Copy-Item "$env:TEMP\mesa\x64\libgallium_wgl.dll" $env:SystemRoot\System32
Copy-Item "$env:TEMP\mesa\x64\opengl32.dll" $env:SystemRoot\System32\mesadrv.dll
$k = "HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\OpenGLDrivers\MSOGL"
New-Item -Force $k | Out-Null
Set-ItemProperty $k DLL mesadrv.dll
foreach ($p in @{ DriverVersion = 1; Flags = 1; Version = 2 }.GetEnumerator()) { Set-ItemProperty $k $p.Key $p.Value -Type DWord }
# Mesa would pick Direct3D, which crashes without a card. Its own drawing works.
$draw = if ($env:PROCESSOR_ARCHITECTURE -eq "ARM64") { "softpipe" } else { "llvmpipe" }
"GALLIUM_DRIVER=$draw" | Add-Content $env:GITHUB_ENV

# New machines can still be showing Windows' first questions over everything.
"WWAHost", "UserOOBEBroker", "CloudExperienceHostBroker" | ForEach-Object { Stop-Process -Name $_ -Force -ErrorAction SilentlyContinue }
