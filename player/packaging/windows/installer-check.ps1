# CI only (desktop.yml, Windows): the installer for real on a throwaway runner. Installs silently, checks the files,
# shortcuts, Apps & Features entry and tapedeck:// handler; times a first launch and a warm launch of the installed
# app (TAPEDECK_PERF lines, self-measured); sets up the server the way the app does and leaves it running; uninstalls
# silently and checks that the app, its shortcuts, the Scheduled Task and the runtime are gone while the user's
# tokens and music folder stay.
#
#   installer-check.ps1 -SetupExe <Tapedeck-Setup-*.exe> -Out <folder for logs and screenshots>
#
# Run from the repo's player\ folder (it runs `cargo test` there).
param(
  [Parameter(Mandatory)][string]$SetupExe,
  [Parameter(Mandatory)][string]$Out
)
$ErrorActionPreference = 'Stop'
if ($env:CI -ne 'true') { throw 'installer-check.ps1 installs for the real user: CI only' }
New-Item -ItemType Directory -Force -Path $Out | Out-Null

$app = Join-Path $env:LOCALAPPDATA 'Programs\Tapedeck'
$exe = Join-Path $app 'tapedeck-player.exe'
$support = Join-Path $env:LOCALAPPDATA 'Tapedeck'
$startLnk = Join-Path ([Environment]::GetFolderPath('Programs')) 'Tapedeck.lnk'
$desktopLnk = Join-Path ([Environment]::GetFolderPath('DesktopDirectory')) 'Tapedeck.lnk'
$uninstallKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{CAB939F6-30EE-4A73-9F7F-AA549F269A08}_is1'
$linkKey = 'HKCU:\Software\Classes\tapedeck\shell\open\command'

function Check([bool]$ok, [string]$what) {
  if (-not $ok) { throw "installer check failed: $what" }
  Write-Host "ok: $what"
}

# Runs the installed app with TAPEDECK_PERF until it captures its window (TAPEDECK_SHOT quits after the capture).
# A crash, a hang, no capture or no first-frame line fails the check. TAPEDECK_PERF runs the app quietly, which
# skips deeplink::start (the single-instance check and the tapedeck:// registration), so these times leave that
# out; the url_registration_timing test times the registration.
function Time-Launch([string]$name) {
  $err = Join-Path $Out "$name.stderr.txt"
  $shot = Join-Path $Out "$name.png"
  $env:TAPEDECK_PERF = '1'
  $env:TAPEDECK_SHOT = $shot
  $env:TAPEDECK_SHOT_AFTER = '4'
  try {
    $p = Start-Process -FilePath $exe -WorkingDirectory $app -PassThru -RedirectStandardError $err -RedirectStandardOutput (Join-Path $Out "$name.stdout.txt")
    $null = $p.Handle # keeps the exit code readable after the process ends
    $quit = $p.WaitForExit(120000)
    if (-not $quit) { $p.Kill() }
  } finally {
    Remove-Item Env:TAPEDECK_PERF, Env:TAPEDECK_SHOT, Env:TAPEDECK_SHOT_AFTER -ErrorAction SilentlyContinue
  }
  Get-Content $err -ErrorAction SilentlyContinue | Where-Object { $_ -match '^(perf|setup):' } | ForEach-Object { Write-Host "$name launch: $_" }
  Check $quit "$name launch quit after its capture (120 s limit)"
  Check ($p.ExitCode -eq 0) "$name launch exited with $($p.ExitCode)"
  Check (Test-Path $shot) "$name launch captured its window"
  Check ((Get-Content $err -Raw -ErrorAction SilentlyContinue) -match 'perf: first frame') "$name launch printed its first-frame time"
}

# Removes the app's support folder (runtime, task file), first stopping a Python the app started from it.
function Clear-Support {
  Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.Path -and $_.Path.StartsWith($support, 'OrdinalIgnoreCase') } | Stop-Process -Force
  for ($i = 0; $i -lt 20 -and (Test-Path $support); $i++) {
    Remove-Item -Recurse -Force $support -ErrorAction SilentlyContinue
    if (Test-Path $support) { Start-Sleep -Milliseconds 500 }
  }
  Check (-not (Test-Path $support)) "cleared $support"
}

# The earlier round-trip test leaves its runtime and task file; start from a computer that never ran Tapedeck.
Clear-Support

# 1. Silent per-user install, with the optional desktop shortcut.
$t = [Diagnostics.Stopwatch]::StartNew()
$p = Start-Process -FilePath $SetupExe -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/TASKS=desktopicon', "/LOG=$(Join-Path $Out 'setup.log')" -Wait -PassThru
Check ($p.ExitCode -eq 0) "setup exited with $($p.ExitCode)"
Write-Host ("startup: installer ran in {0:N1} s" -f $t.Elapsed.TotalSeconds)
Check (Test-Path $exe) "app at $exe"
Check (Test-Path (Join-Path $app 'resources\runtime-x86_64.tar.gz')) 'server runtime in resources\'
Check (Test-Path (Join-Path $app 'resources\runtime-x86_64.json')) 'runtime stamp in resources\'
Check (Test-Path (Join-Path $app 'unins000.exe')) 'uninstaller'
$shell = New-Object -ComObject WScript.Shell
Check ((Test-Path $startLnk) -and $shell.CreateShortcut($startLnk).TargetPath -eq $exe) "Start menu shortcut $startLnk opens the app"
Check ((Test-Path $desktopLnk) -and $shell.CreateShortcut($desktopLnk).TargetPath -eq $exe) "desktop shortcut $desktopLnk opens the app"
Check ((Get-ItemProperty $uninstallKey -ErrorAction SilentlyContinue).DisplayName -eq 'Tapedeck') 'Apps & Features entry (per user)'
Check ((Get-ItemProperty $linkKey).'(default)' -eq "`"$exe`" --url `"%1`"") 'tapedeck:// opens the installed app'
# The self-updater (update.rs installed() and writable()) accepts the installed folder.
$env:TAPEDECK_INSTALLED_APP = $app
cargo test --release -p tapedeck-desktop the_installed_app_can_update_itself -- --ignored --nocapture
if ($LASTEXITCODE -ne 0) { throw "the_installed_app_can_update_itself failed ($LASTEXITCODE)" }

# 2. First launch on a computer without a server: the welcome screen (it starts unpacking the runtime behind it).
Time-Launch 'first'
Clear-Support

# 3. The server set up from the installed app's runtime as setup does, left running; then a warm launch.
$env:TAPEDECK_SERVICE_TEST_RES = Join-Path $app 'resources'
cargo test --release -p tapedeck-desktop real_service_left_running -- --ignored --nocapture
if ($LASTEXITCODE -ne 0) { throw "real_service_left_running failed ($LASTEXITCODE)" }
Check ($null -ne (Get-ScheduledTask -TaskName 'Tapedeck Server' -ErrorAction SilentlyContinue)) 'server task registered before uninstalling'
Time-Launch 'warm'

# 4. "Remove Tapedeck Server" while the app runs: the app holds player.lock inside the folder being removed. A
# normal start (not quiet) takes the single-instance lock; --remove-server from a second process meets that lock as
# the menu item does. A normal start also writes the app's version in Settings > Apps (an update doesn't run Setup).
$version = (Get-ItemProperty $uninstallKey).DisplayVersion
Set-ItemProperty $uninstallKey -Name DisplayVersion -Value '0.0.1'
$running = Start-Process -FilePath $exe -WorkingDirectory $app -PassThru
$null = $running.Handle
$ipc = Join-Path $support 'player.ipc'
$deadline = (Get-Date).AddSeconds(60)
while (-not (Test-Path $ipc) -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 250 }
Check (Test-Path $ipc) 'the running app holds its single-instance files'
while ((Get-ItemProperty $uninstallKey).DisplayVersion -ne $version -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 250 }
Check ((Get-ItemProperty $uninstallKey).DisplayVersion -eq $version) "Settings > Apps shows the running app's version $version"
$r = Start-Process -FilePath $exe -ArgumentList '--remove-server', '--quiet' -Wait -PassThru -RedirectStandardError (Join-Path $Out 'remove-while-running.stderr.txt') -RedirectStandardOutput (Join-Path $Out 'remove-while-running.stdout.txt')
Get-Content (Join-Path $Out 'remove-while-running.stdout.txt'), (Join-Path $Out 'remove-while-running.stderr.txt') -ErrorAction SilentlyContinue | ForEach-Object { Write-Host "remove while running: $_" }
Check ($r.ExitCode -eq 0) "--remove-server while the app runs exited with $($r.ExitCode)"
Check ($null -eq (Get-ScheduledTask -TaskName 'Tapedeck Server' -ErrorAction SilentlyContinue)) 'server task removed while the app runs'
Check (-not (Test-Path (Join-Path $support 'runtime'))) 'server runtime removed while the app runs'
Stop-Process -Id $running.Id -Force -ErrorAction SilentlyContinue
$null = $running.WaitForExit(15000)
Clear-Support

# 5. The server set up again, then the installer run again over the existing install while it serves.
cargo test --release -p tapedeck-desktop real_service_left_running -- --ignored --nocapture
if ($LASTEXITCODE -ne 0) { throw "real_service_left_running (again) failed ($LASTEXITCODE)" }
$p = Start-Process -FilePath $SetupExe -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "/LOG=$(Join-Path $Out 'setup-again.log')" -Wait -PassThru
Check ($p.ExitCode -eq 0) "second install exited with $($p.ExitCode)"
Check (Test-Path $exe) 'app still installed after the second install'
Check ($null -ne (Get-ScheduledTask -TaskName 'Tapedeck Server' -ErrorAction SilentlyContinue)) 'server task kept by the second install'
$port = (Get-Content (Join-Path $support 'port')).Trim()
$health = Invoke-WebRequest -UseBasicParsing "http://127.0.0.1:$port/api/health" -TimeoutSec 10
Check ($health.StatusCode -eq 200) "server still answers on port $port after the second install"

$tokens = Join-Path $env:USERPROFILE '.config\tapedeck\env'
$music = Join-Path $env:USERPROFILE 'Music\Tapedeck'
$library = Join-Path $env:USERPROFILE '.local\share\tapedeck'
Check (Test-Path $tokens) "sign-in tokens at $tokens before uninstalling"
Check (Test-Path $music) "music folder at $music before uninstalling"
Check (Test-Path $library) "library database folder at $library before uninstalling"

# 6. Silent uninstall. The uninstaller hands over to a copy of itself; wait for the app folder to go.
$p = Start-Process -FilePath (Join-Path $app 'unins000.exe') -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "/LOG=$(Join-Path $Out 'uninstall.log')" -Wait -PassThru
Check ($p.ExitCode -eq 0) "uninstaller exited with $($p.ExitCode)"
$deadline = (Get-Date).AddSeconds(90)
while ((Test-Path $app) -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 500 }
Check (-not (Test-Path $app)) "app folder $app removed"
Check (-not (Test-Path $startLnk)) 'Start menu shortcut removed'
Check (-not (Test-Path $desktopLnk)) 'desktop shortcut removed'
Check (-not (Test-Path $uninstallKey)) 'Apps & Features entry removed'
Check (-not (Test-Path 'HKCU:\Software\Classes\tapedeck')) 'tapedeck:// handler removed'
Check ($null -eq (Get-ScheduledTask -TaskName 'Tapedeck Server' -ErrorAction SilentlyContinue)) 'server task removed'
Check (-not (Test-Path (Join-Path $support 'runtime'))) 'server runtime removed'
Check (Test-Path $tokens) 'sign-in tokens kept'
Check (Test-Path $music) 'music folder kept'
Check (Test-Path $library) 'library database folder kept'
