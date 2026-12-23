# The single-instance test (Windows CI): starts examples/hello (ShellConfig::single_instance) again and again, and
# checks what a person would see:
#
#   again       a second start ends by itself, PHP is not started twice, and the minimised window is back
#   closing     a start right after the window was closed, while a request still holds the first copy for some seconds,
#               opens the app: it is not lost to the copy that is ending
#
#   powershell single-instance-test.ps1 -Exe target\debug\hello.exe
param(
    [Parameter(Mandatory)] [string] $Exe,
    [string] $AppId = 'org.noirapi.hello'
)
$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class Win {
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr window, int how);
    [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr window);
}
'@

$log = "$env:LOCALAPPDATA\$AppId\logs\php.log"
$failed = $false
function Check([bool] $ok, [string] $what) {
    if ($ok) { "PASS $what" } else { "FAIL $what"; $script:failed = $true }
}
function Count-Log([string] $text) {
    if (-not (Test-Path $log)) { return 0 }
    return @(Select-String -Path $log -SimpleMatch $text -ErrorAction SilentlyContinue).Count
}
function Wait-Log([string] $text, [int] $seconds, [int] $before = 0) {
    foreach ($i in 1..($seconds * 4)) {
        if ((Count-Log $text) -gt $before) { return $true }
        Start-Sleep -Milliseconds 250
    }
    return $false
}

Remove-Item $log -ErrorAction SilentlyContinue
# the page asks for a 20 s request at once (index.php): PHP, and so the copy, takes its time to end
$env:NOIRAPI_SELFTEST = 'slow-end'
$first = Start-Process $Exe -PassThru
$third = $null
try {
    if (-not (Wait-Log ' GET / ' 90)) { throw 'the app did not open its first page' }
    # on the first page, no longer on the loading page
    Start-Sleep 2
    $first.Refresh()
    [void][Win]::ShowWindow($first.MainWindowHandle, 6)
    Start-Sleep 1
    Check ([Win]::IsIconic($first.MainWindowHandle)) 'again: the window is minimised first'
    $second = Start-Process $Exe -PassThru
    Check ($second.WaitForExit(10000)) 'again: the second start ends by itself'
    if (-not $second.HasExited) { Stop-Process -Id $second.Id -Force }
    Check (Wait-Log 'single instance: started again' 5) 'again: the first copy is told'
    Start-Sleep 1
    Check (-not [Win]::IsIconic($first.MainWindowHandle)) 'again: its window is back'
    Check (-not $first.HasExited -and (Count-Log 'startup: PHP up') -eq 1) 'again: one copy, one PHP'

    $clock = [System.Diagnostics.Stopwatch]::StartNew()
    [void]$first.CloseMainWindow()
    foreach ($i in 1..40) {
        if (Count-Log 'exit: the main window closed') { break }
        Start-Sleep -Milliseconds 50
    }
    $early = -not $first.HasExited
    $third = Start-Process $Exe -PassThru
    Check $early 'closing: the first copy is still ending at the new start'
    # php.log begins anew with each start: the first copy's lines are gone once the new one's PHP is up
    $opened = $false
    foreach ($i in 1..80) {
        if ((Count-Log 'startup: PHP up') -eq 1 -and (Count-Log 'exit: ') -eq 0 -and (Count-Log ' GET /slow ') -eq 0 -and (Count-Log ' GET / ') -ge 2) {
            $opened = $true
            break
        }
        Start-Sleep -Milliseconds 250
    }
    Check $opened 'closing: the new start opens the app'
    Check $first.HasExited "closing: the first copy had ended by then ($([int]$clock.Elapsed.TotalMilliseconds) ms after its close)"
    Start-Sleep 2
    Check (-not $third.HasExited) 'closing: it stays open'
} finally {
    Remove-Item Env:NOIRAPI_SELFTEST -ErrorAction SilentlyContinue
    foreach ($app in $first, $third) { if ($app -and -not $app.HasExited) { Stop-Process -Id $app.Id -Force } }
    '== php.log'
    if (Test-Path $log) { Get-Content $log -Encoding UTF8 | Select-String 'single|startup|exit|GET' }
}
if ($failed) { throw 'the single-instance test has failures' }
