# The notification test (Windows CI): starts examples/hello with a page that asks for a notification every 3 s
# (index.php, NOIRAPI_SELFTEST=notify) and checks, as a person would see it:
#
#   in front    nothing is shown while the app's window is in front
#   minimised   Windows has the notification, with its texts as PHP gave them
#   behind      the same while another window covers the app
#   kept        the same when the page keeps its place (noirapi:open): the window comes back, the page stays
#   click       in all, a click on it puts the window on top again, on the page the notification named (on top, not
#               with the keyboard: Windows leaves the focus on the notification, docs/windows-notes.md)
#
# Under "do not disturb" (a new Windows account starts in it, so GitHub's machines do) a notification goes to the list
# without being seen. The script then says so and leaves the clicks out; -ClearQuiet turns that mode off first (CI only:
# it does not turn it on again).
#
# Windows shows an app's notifications only when it knows its identifier. The installer writes it into the Start menu
# shortcut; for the build tested here the script registers it for its run (HKCU), and takes it out again.
#
#   powershell notify-test.ps1 -Exe target\debug\hello.exe -Out smoke      (Windows PowerShell: pwsh has no WinRT)
param(
    [Parameter(Mandatory)] [string] $Exe,
    [Parameter(Mandatory)] [string] $Out,
    [string] $AppId = 'org.noirapi.hello',
    [switch] $ClearQuiet
)
$ErrorActionPreference = 'Stop'

Add-Type -AssemblyName System.Windows.Forms, System.Drawing, UIAutomationClient, UIAutomationTypes
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class Win {
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr window, int how);
    [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr window);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindowEx(IntPtr parent, IntPtr after, string type, string title);
    [StructLayout(LayoutKind.Sequential)] public struct Point { public int X, Y; }
    [StructLayout(LayoutKind.Sequential)] public struct Rect { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr window, out Rect rect);
    [DllImport("user32.dll")] public static extern IntPtr WindowFromPoint(Point point);
    [DllImport("user32.dll")] public static extern IntPtr GetAncestor(IntPtr window, uint what);
    // whether the middle of the window is seen: not minimised (Windows keeps those off the screen), nothing over it
    public static bool OnTop(IntPtr window) {
        Rect r;
        if (IsIconic(window) || !GetWindowRect(window, out r)) { return false; }
        var middle = new Point { X = (r.Left + r.Right) / 2, Y = (r.Top + r.Bottom) / 2 };
        return GetAncestor(WindowFromPoint(middle), 2) == window;
    }
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr window, out uint process);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("shell32.dll")] static extern int SHQueryUserNotificationState(out int state);
    // "do not disturb" has no documented call: a state of Windows' own (0: off)
    [DllImport("ntdll.dll")] static extern int NtQueryWnfStateData(ref ulong name, IntPtr type, IntPtr scope, out uint stamp, out int value, ref uint size);
    [DllImport("ntdll.dll")] static extern int NtUpdateWnfStateData(ref ulong name, ref int value, uint size, IntPtr type, IntPtr scope, uint stamp, uint check);
    static ulong quiet = 0x0D83063EA3BF1C75;
    public static int NotificationState() { int state; SHQueryUserNotificationState(out state); return state; }
    public static int Quiet() { uint stamp, size = 4; int value; return NtQueryWnfStateData(ref quiet, IntPtr.Zero, IntPtr.Zero, out stamp, out value, ref size) == 0 ? value : -1; }
    public static int ClearQuiet() { int off = 0; return NtUpdateWnfStateData(ref quiet, ref off, 4, IntPtr.Zero, IntPtr.Zero, 0, 0); }
    [DllImport("user32.dll")] public static extern void mouse_event(uint flags, uint x, uint y, uint data, UIntPtr extra);
}
'@
[void][Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime]

$log = "$env:LOCALAPPDATA\$AppId\logs\php.log"
$key = "HKCU:\Software\Classes\AppUserModelId\$AppId"
$failed = $false
function Check([bool] $ok, [string] $what) {
    if ($ok) { "PASS $what" } else { "FAIL $what"; $script:failed = $true }
}
# how many lines of php.log have $text, and whether one more than $before comes within $seconds
function Count-Log([string] $text) {
    if (-not (Test-Path $log)) { return 0 }
    return @(Select-String -Path $log -SimpleMatch $text -ErrorAction SilentlyContinue).Count
}
function Wait-Log([string] $text, [int] $seconds = 15, [int] $before = 0) {
    foreach ($i in 1..($seconds * 4)) {
        if ((Count-Log $text) -gt $before) { return $true }
        Start-Sleep -Milliseconds 250
    }
    return $false
}
function Save-Screen([string] $name) {
    $bounds = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $shot = [System.Drawing.Bitmap]::new($bounds.Width, $bounds.Height)
    [System.Drawing.Graphics]::FromImage($shot).CopyFromScreen($bounds.Location, [System.Drawing.Point]::Empty, $bounds.Size)
    $shot.Save((Join-Path (Resolve-Path $Out) $name))
}
# the notification on screen: the element that holds its title. Its window is the shell's, and neither EnumWindows nor
# UI Automation's root lists it; FindWindowEx does.
function Find-Toast {
    $title = [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::NameProperty, 'Sync <finished> & done')
    $window = [IntPtr]::Zero
    while (($window = [Win]::FindWindowEx([IntPtr]::Zero, $window, 'Windows.UI.Core.CoreWindow', [NullString]::Value)) -ne [IntPtr]::Zero) {
        try {
            $found = [System.Windows.Automation.AutomationElement]::FromHandle($window).FindFirst('Descendants', $title)
            if ($found -and -not $found.Current.IsOffscreen) { return $found }
        } catch { continue }
    }
}

# waits for a notification on screen, clicks it, and looks where that took the app
function Test-Click([string] $case, [string] $request = ' GET /clicked?from=notification ', [string] $says = 'the window is on the page it named') {
    $toast = $null
    foreach ($i in 1..40) {
        $toast = Find-Toast
        if ($toast) { break }
        Start-Sleep -Milliseconds 250
    }
    Save-Screen "notification-$case.png"
    if (-not $toast -and $quiet) {
        "INFO ${case}: not on screen, Windows keeps notifications quiet; the click not checked"
        return
    }
    Check ([bool] $toast) "${case}: it is on screen"
    if (-not $toast) { return }
    Check (-not [Win]::OnTop($app.MainWindowHandle)) "${case}: the app is not seen before the click"
    $clicks = Count-Log 'notification: clicked'
    $pages = Count-Log $request
    $box = $toast.Current.BoundingRectangle
    [void][Win]::SetCursorPos([int]($box.X + $box.Width / 2), [int]($box.Y + $box.Height / 2))
    Start-Sleep -Milliseconds 300
    [Win]::mouse_event(2, 0, 0, 0, [UIntPtr]::Zero)
    [Win]::mouse_event(4, 0, 0, 0, [UIntPtr]::Zero)
    Check (Wait-Log 'notification: clicked' 5 $clicks) "${case}: the click is reported to the app"
    Check (Wait-Log $request 5 $pages) "${case}: $says"
    Start-Sleep 1
    Check ([Win]::OnTop($app.MainWindowHandle)) "${case}: the window is on top"
    $front = [uint32]0
    [void][Win]::GetWindowThreadProcessId([Win]::GetForegroundWindow(), [ref] $front)
    "INFO ${case}: the keyboard is with $((Get-Process -Id $front).ProcessName)"
    Save-Screen "notification-$case-clicked.png"
}

New-Item -ItemType Directory -Force $Out | Out-Null
# 5: Windows takes notifications; 6: the first hour of a new account
$quiet = [Win]::NotificationState() -eq 6 -or [Win]::Quiet() -gt 0
"INFO Windows' notification state $([Win]::NotificationState()), do not disturb $([Win]::Quiet())"
if ($ClearQuiet) { "INFO do not disturb turned off: $([Win]::ClearQuiet()), now $([Win]::Quiet())" }
Remove-Item $log -ErrorAction SilentlyContinue
New-Item -Force $key | Out-Null
Set-ItemProperty $key DisplayName 'Noirapi Hello (test)'
$history = [Windows.UI.Notifications.ToastNotificationManager]::History
$env:NOIRAPI_SELFTEST = 'notify'
$app = Start-Process $Exe -PassThru
$cover = $null
try {
    if (-not (Wait-Log ' GET /notify ' 90)) { throw 'the test page did not ask for a notification' }
    $app.Refresh()
    if ([Win]::GetForegroundWindow() -eq $app.MainWindowHandle) {
        Check (Wait-Log 'notification: not shown, the app is in front') 'in front: nothing is shown'
    } else {
        'INFO the window did not come to the front: "in front" not checked'
    }

    [void][Win]::ShowWindow($app.MainWindowHandle, 6)
    Check (Wait-Log 'notification: given to Windows') 'minimised: given to Windows'
    $given = @($history.GetHistory($AppId))
    Check ($given.Count -gt 0) "minimised: Windows holds it ($($given.Count))"
    if ($given.Count) {
        $texts = @($given[0].Content.GetElementsByTagName('text') | ForEach-Object { $_.InnerText })
        $expected = "12 new statements`n" + (-join [char[]](0x43E, 0x442, 0x447, 0x451, 0x442))
        Check ($texts[0] -ceq 'Sync <finished> & done' -and $texts[1] -ceq $expected) "minimised: its texts ($($texts -join ' | '))"
    }

    Test-Click 'minimised'

    # another program's window over everything
    $cover = [System.Windows.Forms.Form]@{ Text = 'Another program'; WindowState = 'Maximized'; TopMost = $true }
    $cover.Show()
    $cover.TopMost = $false
    [System.Windows.Forms.Application]::DoEvents()
    try { Test-Click 'behind' } finally { $cover.Close() }

    [void][Win]::ShowWindow($app.MainWindowHandle, 6)
    $pages = Count-Log ' GET /clicked?from=notification '
    Test-Click 'kept' ' GET /kept?path=%2Fclicked%3Ffrom%3Dnotification ' 'the page is asked, with the path'
    Check ((Count-Log ' GET /clicked?from=notification ') -eq $pages) 'kept: the window stayed on its page'
} finally {
    if (-not $app.HasExited) { [void]$app.CloseMainWindow(); if (-not $app.WaitForExit(10000)) { Stop-Process -Id $app.Id -Force } }
    Remove-Item Env:NOIRAPI_SELFTEST -ErrorAction SilentlyContinue
    try { $history.Clear($AppId) } catch { "INFO the notifications were not cleared: $_" }
    Remove-Item -Recurse $key -ErrorAction SilentlyContinue
    '== php.log'
    if (Test-Path $log) { Get-Content $log -Encoding UTF8 | Select-String 'notification|clicked|exit' }
}
if ($failed) { throw 'the notification test has failures' }
