@echo off
setlocal EnableExtensions

rem Deskpin - 1-click console-mode manual test runner (and automated -SmokeTest)
rem Usage:
rem   run-deskpin-test.bat            (interactive console mode using portable data\ folder)
rem   run-deskpin-test.bat -SmokeTest (automated Lifeline handshake + 1s watchdog relaunch check)

cd /d "%~dp0"
set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"

if /I "%~1"=="-SmokeTest" goto :smoketest

if not exist "target\release\deskpin-service.exe" (
    echo Building release binaries first...
    cargo build --locked --release --workspace
    if errorlevel 1 exit /b 1
)
if not exist "target\release\deskpin-ui.exe" (
    echo Building release binaries first...
    cargo build --locked --release --workspace
    if errorlevel 1 exit /b 1
)

echo Starting Deskpin in portable console mode (Ctrl+C to stop)...
"target\release\deskpin-service.exe" console
exit /b %ERRORLEVEL%

:smoketest
powershell -NoProfile -ExecutionPolicy Bypass -Command ^
  "$ErrorActionPreference = 'Stop';" ^
  "$svcSrc = Resolve-Path 'target\release\deskpin-service.exe';" ^
  "$uiSrc  = Resolve-Path 'target\release\deskpin-ui.exe';" ^
  "$stage = Join-Path ([System.IO.Path]::GetTempPath()) ('deskpin-smoke-' + [guid]::NewGuid().ToString('N'));" ^
  "New-Item -ItemType Directory -Force -Path (Join-Path $stage 'data') | Out-Null;" ^
  "Copy-Item -Force $svcSrc (Join-Path $stage 'deskpin-service.exe');" ^
  "Copy-Item -Force $uiSrc  (Join-Path $stage 'deskpin-ui.exe');" ^
  "$cfg = @('version = 1','','[universal]','icon_size = 56','theme = \"dark\"','accent = \"amber\"','glass = true','glass_frost = \"medium\"','click_mode = \"double\"','hide_desktop_icons = false','','[[bentos]]','id = \"bento-0\"','title = \"Games\"','x = 96','y = 96','width = 720','height = 480','use_universal = true');" ^
  "[System.IO.File]::WriteAllText((Join-Path $stage 'data\deskpin.toml'), ($cfg -join \"`r`n\") + \"`r`n\", [System.Text.UTF8Encoding]::new($false));" ^
  "$outLog = Join-Path $stage 'svc.out.log';" ^
  "$errLog = Join-Path $stage 'svc.err.log';" ^
  "$env:DESKPIN_INSTANCE_TAG = 'smoke-' + [guid]::NewGuid().ToString('N').Substring(0, 8);" ^
  "$svc = Start-Process -FilePath (Join-Path $stage 'deskpin-service.exe') -ArgumentList @('console') -WorkingDirectory $stage -RedirectStandardOutput $outLog -RedirectStandardError $errLog -PassThru;" ^
  "$uiPid1 = $null; $uiPid2 = $null;" ^
  "try {" ^
  "  $deadline = (Get-Date).AddSeconds(25);" ^
  "  while ((Get-Date) -lt $deadline) {" ^
  "    if ($svc.HasExited) { throw ('deskpin-service exited prematurely with code ' + $svc.ExitCode) };" ^
  "    if (Test-Path $outLog) {" ^
  "      $txt = Get-Content -Raw $outLog -ErrorAction SilentlyContinue;" ^
  "      if ($txt -match 'Lifeline pipe handshake complete with deskpin-ui PID (\d+)') { $uiPid1 = [int]$Matches[1]; break }" ^
  "    };" ^
  "    Start-Sleep -Milliseconds 250;" ^
  "  };" ^
  "  if (-not $uiPid1) { throw 'Timed out waiting for Lifeline pipe handshake' };" ^
  "  Write-Host ('Handshake #1 succeeded with deskpin-ui PID ' + $uiPid1);" ^
  "  Start-Sleep -Seconds 2;" ^
  "  $p1 = Get-Process -Id $uiPid1 -ErrorAction SilentlyContinue;" ^
  "  if (-not $p1) { throw ('deskpin-ui PID ' + $uiPid1 + ' died unexpectedly') };" ^
  "  Write-Host ('Simulating force-kill on deskpin-ui PID ' + $uiPid1 + ' to test 1-second watchdog...');" ^
  "  Stop-Process -Id $uiPid1 -Force;" ^
  "  $deadline2 = (Get-Date).AddSeconds(15);" ^
  "  while ((Get-Date) -lt $deadline2) {" ^
  "    if ($svc.HasExited) { throw 'deskpin-service exited during watchdog test' };" ^
  "    $matches = [regex]::Matches((Get-Content -Raw $outLog -ErrorAction SilentlyContinue), 'Lifeline pipe handshake complete with deskpin-ui PID (\d+)');" ^
  "    if ($matches.Count -ge 2) { $uiPid2 = [int]$matches[$matches.Count - 1].Groups[1].Value; break };" ^
  "    Start-Sleep -Milliseconds 250;" ^
  "  };" ^
  "  if (-not $uiPid2 -or $uiPid2 -eq $uiPid1) { throw 'Watchdog did not relaunch deskpin-ui and complete handshake #2' };" ^
  "  Write-Host ('Watchdog relaunched deskpin-ui as PID ' + $uiPid2 + ' and completed handshake #2!');" ^
  "  Start-Sleep -Seconds 1;" ^
  "  if (-not (Get-Process -Id $uiPid2 -ErrorAction SilentlyContinue)) { throw 'Relaunched deskpin-ui did not stay alive' };" ^
  "  Write-Host 'Deskpin Lifeline smoke test PASSED.';" ^
  "} finally {" ^
  "  if ($uiPid2) { Stop-Process -Id $uiPid2 -Force -ErrorAction SilentlyContinue };" ^
  "  if ($uiPid1) { Stop-Process -Id $uiPid1 -Force -ErrorAction SilentlyContinue };" ^
  "  if (-not $svc.HasExited) { Stop-Process -Id $svc.Id -Force -ErrorAction SilentlyContinue };" ^
  "  Start-Sleep -Milliseconds 400;" ^
  "  Remove-Item -Recurse -Force $stage -ErrorAction SilentlyContinue;" ^
  "}"
exit /b %ERRORLEVEL%
