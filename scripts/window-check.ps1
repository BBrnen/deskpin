# Deskpin live Win32 window-style, zero-caption-on-click, ownerless anti-hang stress, Win+D survival & close/minimize-guard check.
# Copies deskpin-ui.exe into an isolated temp folder (with hide_desktop_icons = false so CI never
# touches the host desktop), launches it, verifies:
#  1. WS_POPUP | WS_EX_TOOLWINDOW, zero frame/caption/border bits, no taskbar, non-topmost
#  2. Zero cross-process GW_OWNER (never owned by explorer.exe -> no cross-process input-queue deadlock)
#  3. Clicking/activating the Bento NEVER paints a classic caption bar (clientRect == windowRect,
#     ClientToScreen(0,0) == (winRect.L, winRect.T), and style frame bits remain 0)
#  4. Win+D (Show Desktop) keeps the Bento visible, non-iconic, with intact screen rect (then restores desktop)
#  5. 20-iteration responsiveness stress test (click/activate + focus switch to another process + Win+D):
#     0 SendMessageTimeoutW(WM_NULL) timeouts, 0 IsHungAppWindow flags, max ping < 250 ms, same PID alive
#  6. WM_CLOSE, SC_CLOSE, SC_MINIMIZE, and Alt+F4 cannot close or minimize the Bento
param(
    [Parameter(Mandatory)][string]$Exe,
    [string]$Title = 'Deskpin'
)
$ErrorActionPreference = 'Stop'

Add-Type @'
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Runtime.InteropServices;
public static class DeskpinWinCheck {
    public delegate bool EnumProc(IntPtr h, IntPtr l);
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
    [StructLayout(LayoutKind.Sequential)] public struct KEYBDINPUT { public ushort wVk, wScan; public uint dwFlags, time; public IntPtr extra; }
    [StructLayout(LayoutKind.Sequential, Size = 40)] public struct INPUT { public uint type; public KEYBDINPUT ki; }
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc f, IntPtr l);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
    [DllImport("user32.dll")] public static extern bool IsHungAppWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern IntPtr GetWindow(IntPtr h, uint cmd);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr h, System.Text.StringBuilder s, int n);
    [DllImport("user32.dll")] public static extern bool IsWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref POINT p);
    [DllImport("user32.dll", EntryPoint = "GetWindowLongPtrW")] public static extern IntPtr GetWindowLongPtr(IntPtr h, int i);
    [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] public static extern IntPtr SendMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] public static extern IntPtr SendMessageTimeoutW(IntPtr h, uint m, IntPtr w, IntPtr l, uint flags, uint timeoutMs, out IntPtr result);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern uint SendInput(uint n, INPUT[] i, int size);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr CreateWindowExW(uint exStyle, string cls, string title, uint style, int x, int y, int w, int h, IntPtr parent, IntPtr menu, IntPtr inst, IntPtr param);
    [DllImport("user32.dll")] public static extern bool DestroyWindow(IntPtr h);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern uint RegisterWindowMessageW(string msg);

    public static List<IntPtr> Of(uint pid, string title) {
        var found = new List<IntPtr>();
        EnumWindows((h, l) => {
            uint p; GetWindowThreadProcessId(h, out p);
            RECT r;
            var t = new System.Text.StringBuilder(256);
            GetWindowTextW(h, t, 256);
            if (p == pid && IsWindowVisible(h) && GetWindowRect(h, out r)
                && (r.R - r.L) >= 64 && (r.B - r.T) >= 64
                && (title.Length == 0 || t.ToString() == title)) {
                found.Add(h);
            }
            return true;
        }, IntPtr.Zero);
        return found;
    }

    public static IntPtr CreateProbeWindow() {
        return CreateWindowExW(0, "STATIC", "DeskpinFocusProbe", 0x90000000u, 20, 20, 120, 60, IntPtr.Zero, IntPtr.Zero, IntPtr.Zero, IntPtr.Zero);
    }

    public static double PingNullMs(IntPtr h, uint timeoutMs, out bool ok) {
        var sw = Stopwatch.StartNew();
        IntPtr res;
        // WM_NULL = 0, SMTO_ABORTIFHUNG = 0x0002
        IntPtr ret = SendMessageTimeoutW(h, 0, IntPtr.Zero, IntPtr.Zero, 0x0002, timeoutMs, out res);
        sw.Stop();
        ok = (ret != IntPtr.Zero);
        return sw.Elapsed.TotalMilliseconds;
    }

    public static double SendTimedMs(IntPtr h, uint msg, IntPtr w, IntPtr l, uint timeoutMs, out bool ok) {
        var sw = Stopwatch.StartNew();
        IntPtr res;
        IntPtr ret = SendMessageTimeoutW(h, msg, w, l, 0x0002, timeoutMs, out res);
        sw.Stop();
        ok = (ret != IntPtr.Zero);
        return sw.Elapsed.TotalMilliseconds;
    }

    public static void KeyChord(ushort modVk, ushort keyVk) {
        var i = new INPUT[4];
        i[0].type = 1; i[0].ki.wVk = modVk;
        i[1].type = 1; i[1].ki.wVk = keyVk;
        i[2].type = 1; i[2].ki.wVk = keyVk; i[2].ki.dwFlags = 2;
        i[3].type = 1; i[3].ki.wVk = modVk; i[3].ki.dwFlags = 2;
        SendInput(4, i, Marshal.SizeOf(typeof(INPUT)));
    }

    public static void AltF4() { KeyChord(0x12, 0x73); } // VK_MENU + VK_F4
    public static void WinD()  { KeyChord(0x5B, 0x44); } // VK_LWIN + 'D'
}
'@

$WS_CAPTION = 0x00C00000; $WS_DLGFRAME = 0x00400000; $WS_BORDER = 0x00800000
$WS_SYSMENU = 0x00080000; $WS_THICKFRAME = 0x00040000; $WS_POPUP = 0x80000000
$FRAME_MASK = $WS_CAPTION -bor $WS_DLGFRAME -bor $WS_BORDER -bor $WS_SYSMENU -bor $WS_THICKFRAME
$WS_EX_TOOLWINDOW = 0x80; $WS_EX_TOPMOST = 0x8; $WS_EX_APPWINDOW = 0x40000
$failures = [System.Collections.Generic.List[string]]::new()

function Problems([IntPtr]$h) {
    $p = @()
    $style = [int64]([DeskpinWinCheck]::GetWindowLongPtr($h, -16)) -band 0xFFFFFFFF
    $ex = [int64]([DeskpinWinCheck]::GetWindowLongPtr($h, -20)) -band 0xFFFFFFFF
    if ($style -band $FRAME_MASK) { $p += ('has frame/caption bits (style 0x{0:X8})' -f $style) }
    if (-not ($style -band $WS_POPUP)) { $p += ('missing WS_POPUP (style 0x{0:X8})' -f $style) }
    if (-not ($ex -band $WS_EX_TOOLWINDOW)) { $p += ('missing WS_EX_TOOLWINDOW (ex 0x{0:X8})' -f $ex) }
    if ($ex -band $WS_EX_APPWINDOW) { $p += ('has WS_EX_APPWINDOW (ex 0x{0:X8})' -f $ex) }
    if ($ex -band $WS_EX_TOPMOST) { $p += ('must not be topmost (ex 0x{0:X8})' -f $ex) }
    return ,$p
}

function VerifyZeroCaption([IntPtr]$h, [string]$phase) {
    $wr = New-Object DeskpinWinCheck+RECT
    $cr = New-Object DeskpinWinCheck+RECT
    $pt = New-Object DeskpinWinCheck+POINT
    $pt.X = 0; $pt.Y = 0
    [void][DeskpinWinCheck]::GetWindowRect($h, [ref]$wr)
    [void][DeskpinWinCheck]::GetClientRect($h, [ref]$cr)
    [void][DeskpinWinCheck]::ClientToScreen($h, [ref]$pt)
    $winW = $wr.R - $wr.L; $winH = $wr.B - $wr.T
    $cliW = $cr.R - $cr.L; $cliH = $cr.B - $cr.T
    $style = [int64]([DeskpinWinCheck]::GetWindowLongPtr($h, -16)) -band 0xFFFFFFFF
    $ok = ($cliW -eq $winW) -and ($cliH -eq $winH) -and ($pt.Y -eq $wr.T) -and ($pt.X -eq $wr.L) -and (($style -band $FRAME_MASK) -eq 0)
    if ($ok) {
        Write-Host ("{0}: zero caption verified (client {1}x{2} == window {3}x{4}, origin ({5},{6}), style 0x{7:X8})" -f $phase, $cliW, $cliH, $winW, $winH, $pt.X, $pt.Y, $style)
    } else {
        $failures.Add(("{0}: caption/non-client area leaked! client={1}x{2} window={3}x{4} clientOrigin=({5},{6}) winOrigin=({7},{8}) style=0x{9:X8}" -f $phase, $cliW, $cliH, $winW, $winH, $pt.X, $pt.Y, $wr.L, $wr.T, $style))
    }
}

function Alive($proc, [IntPtr]$h) {
    $proc.Refresh()
    return (-not $proc.HasExited) -and [DeskpinWinCheck]::IsWindow($h) -and [DeskpinWinCheck]::IsWindowVisible($h)
}

$stage = Join-Path ([System.IO.Path]::GetTempPath()) ("deskpin-wincheck-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force -Path (Join-Path $stage 'data') | Out-Null
Copy-Item -Force (Resolve-Path $Exe) (Join-Path $stage 'deskpin-ui.exe')
$tomlText = @"
version = 1

[universal]
icon_size = 56
theme = "dark"
accent = "amber"
glass = true
glass_frost = "medium"
click_mode = "double"
hide_desktop_icons = false

[[bentos]]
id = "bento-0"
title = "Games"
x = 80
y = 80
width = 720
height = 480
use_universal = true
"@
[System.IO.File]::WriteAllText((Join-Path $stage 'data\deskpin.toml'), $tomlText, [System.Text.UTF8Encoding]::new($false))

$prevTag = $env:DESKPIN_INSTANCE_TAG
$env:DESKPIN_INSTANCE_TAG = "wincheck-" + [guid]::NewGuid().ToString('N').Substring(0, 8)
$proc = Start-Process -FilePath (Join-Path $stage 'deskpin-ui.exe') -WorkingDirectory $stage -PassThru
$env:DESKPIN_INSTANCE_TAG = $prevTag
$winDPressed = $false
$otherWin = [IntPtr]::Zero
try {
    $deadline = (Get-Date).AddSeconds(60)
    $wins = @()
    while ((Get-Date) -lt $deadline -and $wins.Count -eq 0) {
        Start-Sleep -Milliseconds 300
        $wins = @([DeskpinWinCheck]::Of([uint32]$proc.Id, $Title))
    }
    if ($wins.Count -eq 0) { throw "no Deskpin Bento window appeared within 60 s" }
    Write-Host "Deskpin Bento windows found: $($wins.Count)"

    $h = $wins[0]
    $deadline = (Get-Date).AddSeconds(10)
    do {
        $p = Problems $h
        if ($p.Count -eq 0) { break }
        Start-Sleep -Milliseconds 300
    } while ((Get-Date) -lt $deadline)
    if ($p.Count) {
        $p | ForEach-Object { $failures.Add("window ${h}: $_") }
    } else {
        Write-Host "window ${h}: frameless WS_POPUP, WS_EX_TOOLWINDOW, no taskbar, desktop layer (non-topmost)"
    }

    # Test 0: Assert NO cross-process GW_OWNER (never owned by explorer.exe -> no input-queue deadlock!)
    $owner = [DeskpinWinCheck]::GetWindow($h, 4) # GW_OWNER = 4
    if ($owner -eq [IntPtr]::Zero) {
        Write-Host "GW_OWNER check: owner=0 (no cross-process owner)"
    } else {
        [uint32]$ownerPid = 0
        [void][DeskpinWinCheck]::GetWindowThreadProcessId($owner, [ref]$ownerPid)
        if ($ownerPid -eq [uint32]$proc.Id) {
            Write-Host "GW_OWNER check: same-process owner PID $ownerPid"
        } else {
            $failures.Add(("Cross-process GW_OWNER detected! owner=0x{0:X} ownerPid={1} deskpinPid={2}" -f $owner.ToInt64(), $ownerPid, $proc.Id))
        }
    }

    # Test 1: Activate + WM_NCACTIVATE + synthetic click -> assert ZERO classic titlebar bar!
    [void][DeskpinWinCheck]::SetForegroundWindow($h)
    [void][DeskpinWinCheck]::SendMessageW($h, 0x0086, [IntPtr]1, [IntPtr]::Zero) # WM_NCACTIVATE TRUE
    [void][DeskpinWinCheck]::PostMessageW($h, 0x0201, [IntPtr]1, [IntPtr]((120 -shl 16) -bor 120)) # WM_LBUTTONDOWN
    [void][DeskpinWinCheck]::PostMessageW($h, 0x0202, [IntPtr]::Zero, [IntPtr]((120 -shl 16) -bor 120)) # WM_LBUTTONUP
    Start-Sleep -Milliseconds 500
    VerifyZeroCaption $h "Post-click/WM_NCACTIVATE"

    # Test 2: Win+D (Show Desktop) survival -> Bento stays visible, non-iconic, intact rect!
    $rectBefore = New-Object DeskpinWinCheck+RECT
    [void][DeskpinWinCheck]::GetWindowRect($h, [ref]$rectBefore)
    [DeskpinWinCheck]::WinD()
    $winDPressed = $true
    Start-Sleep -Milliseconds 1000
    $visAfter = [DeskpinWinCheck]::IsWindowVisible($h)
    $icoAfter = [DeskpinWinCheck]::IsIconic($h)
    $rectAfter = New-Object DeskpinWinCheck+RECT
    [void][DeskpinWinCheck]::GetWindowRect($h, [ref]$rectAfter)
    $rectIntact = ($rectAfter.L -eq $rectBefore.L) -and ($rectAfter.T -eq $rectBefore.T) -and ($rectAfter.R -eq $rectBefore.R) -and ($rectAfter.B -eq $rectBefore.B)
    if ($visAfter -and (-not $icoAfter) -and $rectIntact) {
        Write-Host ("Win+D Show Desktop: survived (visible=True, iconic=False, rect=({0},{1},{2},{3}))" -f $rectAfter.L, $rectAfter.T, $rectAfter.R, $rectAfter.B)
    } else {
        $failures.Add(("Win+D hid or altered Bento! visible={0} iconic={1} before=({2},{3},{4},{5}) after=({6},{7},{8},{9})" -f $visAfter, $icoAfter, $rectBefore.L, $rectBefore.T, $rectBefore.R, $rectBefore.B, $rectAfter.L, $rectAfter.T, $rectAfter.R, $rectAfter.B))
    }
    # Restore desktop cleanly with second Win+D
    [DeskpinWinCheck]::WinD()
    $winDPressed = $false
    Start-Sleep -Milliseconds 500

    # Test 2b: 20-iteration anti-hang / responsiveness stress test (click/activate + focus switch + Win+D)
    $otherWin = [DeskpinWinCheck]::CreateProbeWindow()
    $initialPid = $proc.Id
    $timeouts = 0
    $hungCount = 0
    $pings = 0
    $maxPingMs = 0.0
    $sumPingMs = 0.0

    function CheckResponsive([IntPtr]$hwnd, [string]$step) {
        $ok = $false
        $ms = [DeskpinWinCheck]::PingNullMs($hwnd, 1000, [ref]$ok)
        $script:pings++
        $script:sumPingMs += $ms
        if ($ms -gt $script:maxPingMs) { $script:maxPingMs = $ms }
        if (-not $ok) {
            $script:timeouts++
            $failures.Add("Stress ${step}: SendMessageTimeoutW(WM_NULL) timed out or failed (${ms} ms)")
        }
        if ([DeskpinWinCheck]::IsHungAppWindow($hwnd)) {
            $script:hungCount++
            $failures.Add("Stress ${step}: IsHungAppWindow returned TRUE")
        }
    }

    for ($iter = 1; $iter -le 20; $iter++) {
        # Step A: click & activate Bento
        [void][DeskpinWinCheck]::SetForegroundWindow($h)
        [void][DeskpinWinCheck]::PostMessageW($h, 0x0201, [IntPtr]1, [IntPtr]((100 -shl 16) -bor 100))
        [void][DeskpinWinCheck]::PostMessageW($h, 0x0202, [IntPtr]::Zero, [IntPtr]((100 -shl 16) -bor 100))
        Start-Sleep -Milliseconds 25
        CheckResponsive $h "iter$iter/click"

        # Step B: switch focus to another process's window
        if ($otherWin -ne [IntPtr]::Zero) {
            [void][DeskpinWinCheck]::SetForegroundWindow($otherWin)
        }
        Start-Sleep -Milliseconds 25
        CheckResponsive $h "iter$iter/focus-switch"

        # Step C: Win+D Show Desktop -> verify responsive + visible + non-iconic
        [DeskpinWinCheck]::WinD()
        $winDPressed = $true
        Start-Sleep -Milliseconds 60
        CheckResponsive $h "iter$iter/win-d-down"
        if (-not [DeskpinWinCheck]::IsWindowVisible($h) -or [DeskpinWinCheck]::IsIconic($h)) {
            $failures.Add("Stress iter${iter}/win-d-down: Bento hidden or minimized during Win+D")
        }

        # Step D: Win+D restore desktop -> verify responsive
        [DeskpinWinCheck]::WinD()
        $winDPressed = $false
        Start-Sleep -Milliseconds 60
        CheckResponsive $h "iter$iter/win-d-up"
    }

    $avgPingMs = if ($pings -gt 0) { $sumPingMs / $pings } else { 0.0 }
    if (-not (Alive $proc $h) -or $proc.Id -ne $initialPid) {
        $failures.Add("Responsiveness stress: process died or changed PID (expected $initialPid)")
    } elseif ($maxPingMs -ge 250.0) {
        $failures.Add(("Responsiveness stress: max WM_NULL ping {0:F2} ms >= 250 ms limit" -f $maxPingMs))
    } else {
        Write-Host ("Responsiveness stress (20 iters, {0} WM_NULL pings): timeouts={1}, hung={2}, avg={3:F2} ms, max={4:F2} ms, PID={5} alive" -f $pings, $timeouts, $hungCount, $avgPingMs, $maxPingMs, $proc.Id)
    }

    # Test 2c: Simulated policy-change / Explorer restart burst (WM_SETTINGCHANGE + TaskbarCreated)
    $tbMsg = [DeskpinWinCheck]::RegisterWindowMessageW("TaskbarCreated")
    $burstMaxMs = 0.0
    $burstTimeouts = 0
    $burstHung = 0
    $burstCount = 0
    $policyPtr = [System.Runtime.InteropServices.Marshal]::StringToHGlobalUni("Policy")
    try {
        for ($b = 1; $b -le 10; $b++) {
            # Policy broadcast (WM_SETTINGCHANGE wParam=0 lParam="Policy")
            $ok = $false
            $ms = [DeskpinWinCheck]::SendTimedMs($h, 0x001A, [IntPtr]::Zero, $policyPtr, 1000, [ref]$ok)
            $burstCount++; if ($ms -gt $burstMaxMs) { $burstMaxMs = $ms }
            if (-not $ok) { $burstTimeouts++; $failures.Add("Explorer-restart burst #${b} WM_SETTINGCHANGE(Policy) timed out (${ms} ms)") }

            # Wallpaper broadcast (WM_SETTINGCHANGE wParam=SPI_SETDESKWALLPAPER=0x14)
            $ok = $false
            $ms = [DeskpinWinCheck]::SendTimedMs($h, 0x001A, [IntPtr]0x0014, [IntPtr]::Zero, 1000, [ref]$ok)
            $burstCount++; if ($ms -gt $burstMaxMs) { $burstMaxMs = $ms }
            if (-not $ok) { $burstTimeouts++; $failures.Add("Explorer-restart burst #${b} WM_SETTINGCHANGE(Wallpaper) timed out (${ms} ms)") }

            # Explorer restart broadcast (TaskbarCreated)
            if ($tbMsg -ne 0) {
                $ok = $false
                $ms = [DeskpinWinCheck]::SendTimedMs($h, $tbMsg, [IntPtr]::Zero, [IntPtr]::Zero, 1000, [ref]$ok)
                $burstCount++; if ($ms -gt $burstMaxMs) { $burstMaxMs = $ms }
                if (-not $ok) { $burstTimeouts++; $failures.Add("Explorer-restart burst #${b} TaskbarCreated timed out (${ms} ms)") }
            }

            if ([DeskpinWinCheck]::IsHungAppWindow($h)) {
                $burstHung++
                $failures.Add("Explorer-restart burst #${b}: IsHungAppWindow returned TRUE")
            }
        }
    } finally {
        [System.Runtime.InteropServices.Marshal]::FreeHGlobal($policyPtr)
    }
    $okPost = $false
    $postMs = [DeskpinWinCheck]::PingNullMs($h, 1000, [ref]$okPost)
    if (-not $okPost -or [DeskpinWinCheck]::IsHungAppWindow($h) -or -not (Alive $proc $h) -or $proc.Id -ne $initialPid) {
        $failures.Add("Explorer-restart burst: post-burst health check failed (ok=$okPost, ping=${postMs} ms)")
    } elseif ($burstMaxMs -ge 250.0) {
        $failures.Add(("Explorer-restart burst: max dispatch latency {0:F2} ms >= 250 ms limit" -f $burstMaxMs))
    } else {
        Write-Host ("Explorer-restart burst (10x Policy + Wallpaper + TaskbarCreated, {0} sends): timeouts={1}, hung={2}, max={3:F2} ms, post-WM_NULL={4:F2} ms" -f $burstCount, $burstTimeouts, $burstHung, $burstMaxMs, $postMs)
    }
    $pAfter = Problems $h
    if ($pAfter.Count) {
        $pAfter | ForEach-Object { $failures.Add("Post-burst style regression: $_") }
    }
    VerifyZeroCaption $h "Post-stress"

    # Test 3: WM_CLOSE
    [void][DeskpinWinCheck]::PostMessageW($h, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero)
    Start-Sleep -Milliseconds 1200
    if (Alive $proc $h) { Write-Host "WM_CLOSE: blocked (still open)" } else { $failures.Add("WM_CLOSE closed the Bento") }

    # Test 4: SC_CLOSE
    if (Alive $proc $h) {
        [void][DeskpinWinCheck]::PostMessageW($h, 0x0112, [IntPtr]0xF060, [IntPtr]::Zero)
        Start-Sleep -Milliseconds 1200
        if (Alive $proc $h) { Write-Host "SC_CLOSE: blocked (still open)" } else { $failures.Add("SC_CLOSE closed the Bento") }
    }

    # Test 5: SC_MINIMIZE
    if (Alive $proc $h) {
        [void][DeskpinWinCheck]::PostMessageW($h, 0x0112, [IntPtr]0xF020, [IntPtr]::Zero)
        Start-Sleep -Milliseconds 1200
        if ((Alive $proc $h) -and (-not [DeskpinWinCheck]::IsIconic($h))) {
            Write-Host "SC_MINIMIZE: blocked (still visible)"
        } else {
            $failures.Add("SC_MINIMIZE minimized or hid the Bento")
        }
    }

    # Test 6: Alt+F4
    if (Alive $proc $h) {
        [void][DeskpinWinCheck]::SetForegroundWindow($h)
        Start-Sleep -Milliseconds 400
        if ([DeskpinWinCheck]::GetForegroundWindow() -ne $h) {
            Write-Host "Note: Bento stayed desktop-pinned behind foreground window; real Alt+F4 skipped (WM_CLOSE + SC_CLOSE verified above)"
        } else {
            [DeskpinWinCheck]::AltF4()
            Start-Sleep -Milliseconds 1200
            if (Alive $proc $h) { Write-Host "Alt+F4: blocked (still open)" } else { $failures.Add("Alt+F4 closed the Bento") }
        }
    }
} finally {
    if ($otherWin -ne [IntPtr]::Zero) {
        [void][DeskpinWinCheck]::DestroyWindow($otherWin)
    }
    if ($winDPressed) {
        [DeskpinWinCheck]::WinD()
        Start-Sleep -Milliseconds 300
    }
    if (-not $proc.HasExited) { Stop-Process -Id $proc.Id -Force }
    Start-Sleep -Milliseconds 300
    Remove-Item -Recurse -Force $stage -ErrorAction SilentlyContinue
}

if ($failures.Count) {
    $failures | ForEach-Object { Write-Host "ERROR: $_" }
    exit 1
}
Write-Host "Deskpin window check passed"
