@echo off
setlocal EnableExtensions

rem Deskpin - Local Windows CI (6 checks) + versioned manual-testing build packager.
rem Pass --no-pause when running from an automated terminal.

cd /d "%~dp0"
set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"

set "DO_PAUSE=1"
if /I "%~1"=="--no-pause" set "DO_PAUSE=0"

echo ============================================================
echo  Deskpin - Local Windows CI (6 checks)
echo ============================================================
echo.

echo [1/6] Checking formatting (cargo fmt)...
cargo fmt --all --check
if errorlevel 1 goto :fail

echo.
echo [2/6] Running Clippy (all targets, -D warnings)...
cargo clippy --locked --workspace --all-targets -- -D warnings
if errorlevel 1 goto :fail

echo.
echo [3/6] Running all workspace tests...
cargo test --locked --workspace
if errorlevel 1 goto :fail

echo.
echo [4/6] Building release executables...
cargo build --locked --release --workspace
if errorlevel 1 goto :fail

echo.
echo [5/6] Live Win32 Bento window-style and close/minimize-guard check...
powershell -NoProfile -ExecutionPolicy Bypass -File "scripts\window-check.ps1" -Exe "target\release\deskpin-ui.exe" -Title "Deskpin"
if errorlevel 1 goto :fail

echo.
echo [6/6] Live Lifeline pipe handshake and 1-second watchdog smoke test...
call "run-deskpin-test.bat" -SmokeTest
if errorlevel 1 goto :fail

echo.
echo Packaging 2 matching release exes into a fresh versioned folder inside "for manual windows testing\"...
powershell -NoProfile -ExecutionPolicy Bypass -Command ^
  "$ErrorActionPreference = 'Stop';" ^
  "$ts = Get-Date -Format 'yyyy-MM-dd_HHmm';" ^
  "$branch = 'local'; $sha = 'local'; $subject = 'local workspace build';" ^
  "if (Test-Path '.git') {" ^
  "  try {" ^
  "    $b = ((& git rev-parse --abbrev-ref HEAD 2>$null) | Out-String).Trim() -replace '[^A-Za-z0-9._-]', '-';" ^
  "    if ($b) { $branch = $b };" ^
  "    $s = ((& git rev-parse --short HEAD 2>$null) | Out-String).Trim();" ^
  "    if ($s) { $sha = $s };" ^
  "    $m = ((& git log -1 --pretty=%%s 2>$null) | Out-String).Trim();" ^
  "    if ($m) { $subject = $m };" ^
  "  } catch {}" ^
  "};" ^
  "$root = Join-Path $PWD 'for manual windows testing';" ^
  "New-Item -ItemType Directory -Force -Path $root | Out-Null;" ^
  "$base = '{0}_{1}_{2}' -f $ts, $branch, $sha;" ^
  "$dest = Join-Path $root $base;" ^
  "$n = 2; while (Test-Path -LiteralPath $dest) { $dest = Join-Path $root ('{0}-{1}' -f $base, $n); $n++ };" ^
  "New-Item -ItemType Directory -Force -Path $dest | Out-Null;" ^
  "$exes = @('deskpin-service.exe','deskpin-ui.exe');" ^
  "foreach ($e in $exes) { Copy-Item -Force (Join-Path 'target\release' $e) (Join-Path $dest $e) };" ^
  "$pipe = ((Select-String -Path 'crates\common\src\pipe.rs' -Pattern 'pub const VERSION:\s*u32\s*=\s*(\d+);').Matches[0].Groups[1].Value);" ^
  "$info = @(" ^
  "  'Deskpin - Release Build Snapshot'," ^
  "  ('Built:      ' + (Get-Date -Format 'yyyy-MM-dd HH:mm:ss zzz'))," ^
  "  ('Branch:     ' + $branch)," ^
  "  ('Commit:     ' + $sha + ' ' + $subject)," ^
  "  ('Local pipe: v' + $pipe)," ^
  "  '';" ^
  ");" ^
  "foreach ($e in $exes) {" ^
  "  $f = Get-Item (Join-Path $dest $e);" ^
  "  $h = (Get-FileHash -Algorithm SHA256 $f.FullName).Hash.Substring(0,16);" ^
  "  $info += ('{0,-24} {1,10:N0} B  sha256:{2}...' -f $e, $f.Length, $h);" ^
  "};" ^
  "[System.IO.File]::WriteAllText((Join-Path $dest 'BUILD-INFO.txt'), ($info -join [Environment]::NewLine) + [Environment]::NewLine, [System.Text.UTF8Encoding]::new($false));" ^
  "Write-Host ('Saved 2 matching release exes to: ' + $dest);"
if errorlevel 1 goto :fail

echo.
echo ============================================================
echo  ALL 6 CHECKS PASSED - DESKPIN BUILD PACKAGED!
echo ============================================================
if "%DO_PAUSE%"=="1" pause
exit /b 0

:fail
echo.
echo ============================================================
echo  LOCAL CI FAILED (exit code %ERRORLEVEL%)
echo ============================================================
if "%DO_PAUSE%"=="1" pause
exit /b 1
