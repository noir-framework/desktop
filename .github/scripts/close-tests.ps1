# The close tests (Windows CI): starts examples/hello's debug build several times, each time in another situation,
# closes its window as a person or a deploy script would, and checks that the process ends and PHP stopped:
#
#   idle            a plain close, right after the start
#   busy            a request still running (PHP gets STOP_TIMEOUT, then the process ends)
#   starting        closed one second after the start, while the window is still hidden or cloaked
#   document        a document window (target=_blank) open, and the main window closed: the document goes with it
#   document-deploy a document window open, and CloseMainWindow (a deploy script): .NET picks the document window,
#                   the topmost, so a second call is needed; each must close a window
#   document-closed a document window opened and closed again, then the main window closed
#   idle-long       idle for 3 minutes first
#
# When the process outlives its window, its windows and thread stacks (cdb, non-invasive) go into the report.
#
#   pwsh close-tests.ps1 -Exe target/debug/hello.exe -Base $env:LOCALAPPDATA\org.noirapi.hello -Out smoke
param(
    [Parameter(Mandatory)] [string] $Exe,
    # the app's data folder (%LOCALAPPDATA%\<identifier>)
    [Parameter(Mandatory)] [string] $Base,
    [Parameter(Mandatory)] [string] $Out,
    [int] $Port = 9333
)
$ErrorActionPreference = 'Stop'

Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;

public static class Win {
    delegate bool EnumProc(IntPtr window, IntPtr data);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc proc, IntPtr data);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr window, out uint process);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr window, StringBuilder text, int size);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr window, StringBuilder text, int size);
    [DllImport("user32.dll")] static extern IntPtr GetWindow(IntPtr window, uint relation);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr window, uint message, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] static extern IntPtr SendMessageTimeout(IntPtr window, uint message, IntPtr w, IntPtr l, uint flags, uint timeout, out IntPtr result);
    [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr window, int attribute, out int value, int size);

    static string Text(IntPtr window, bool title) {
        var text = new StringBuilder(256);
        if (title) { GetWindowText(window, text, 256); } else { GetClassName(window, text, 256); }
        return text.ToString();
    }

    static List<IntPtr> All(uint process) {
        var found = new List<IntPtr>();
        EnumWindows((window, data) => {
            uint owner;
            GetWindowThreadProcessId(window, out owner);
            if (owner == process) { found.Add(window); }
            return true;
        }, IntPtr.Zero);
        return found;
    }

    // every top-level window of the process: class, title, visible, cloaked (DWMWA_CLOAKED), owner, and whether its
    // thread answers a message within 2 s
    public static List<string> Of(uint process) {
        var lines = new List<string>();
        foreach (var window in All(process)) {
            int cloaked;
            DwmGetWindowAttribute(window, 14, out cloaked, 4);
            IntPtr result;
            bool answers = SendMessageTimeout(window, 0, IntPtr.Zero, IntPtr.Zero, 2, 2000, out result) != IntPtr.Zero;
            lines.Add(String.Format("0x{0:x} class={1} title=\"{2}\" visible={3} cloaked={4} owner=0x{5:x} answers={6}",
                window.ToInt64(), Text(window, false), Text(window, true), IsWindowVisible(window), cloaked,
                GetWindow(window, 4).ToInt64(), answers));
        }
        return lines;
    }

    public static IntPtr Find(uint process, string title) {
        foreach (var window in All(process)) {
            if (Text(window, true) == title) { return window; }
        }
        return IntPtr.Zero;
    }
}
'@

$cdp = Join-Path $PSScriptRoot 'cdp-eval.mjs'
$selftest = "$Base\selftest.log"
$phpLog = "$Base\logs\php.log"
$report = "$Out\close-tests.txt"
$cdb = Get-ChildItem 'C:\Program Files (x86)\Windows Kits\10\Debuggers' -Recurse -Filter cdb.exe -ErrorAction SilentlyContinue |
    Where-Object FullName -Match '\\x64\\' | Select-Object -First 1 -ExpandProperty FullName
$symbols = "srv*$env:RUNNER_TEMP\symbols*https://msdl.microsoft.com/download/symbols;$(Split-Path (Resolve-Path $Exe))"
$failed = [Collections.Generic.List[string]]::new()
$main = 'Noirapi Hello'
$document = 'Selftest document'
New-Item -ItemType Directory -Force $Out | Out-Null
Set-Content $report ''

function Say([string] $text) {
    Write-Host $text
    Add-Content $report $text
}

function Show-Windows($app) {
    foreach ($line in [Win]::Of([uint32]$app.Id)) { Say "    $line" }
}

# the app on its self-test page in phase 3 (no checks of its own), with DevTools on $Port
function Start-App([bool] $wait = $true) {
    Remove-Item $selftest -ErrorAction SilentlyContinue
    $env:NOIRAPI_SELFTEST = '3'
    $env:NOIRAPI_DEVTOOLS_PORT = "$Port"
    $app = Start-Process $Exe -PassThru
    if (-not $wait) { return $app }
    foreach ($i in 1..90) {
        if ((Test-Path $selftest) -and (Select-String -Path $selftest -Pattern '^DONE 3' -Quiet -ErrorAction SilentlyContinue)) { return $app }
        if ($app.HasExited) { throw "the app ended by itself (exit code $($app.ExitCode))" }
        Start-Sleep 1
    }
    throw 'the page did not load within 90 s'
}

# closes the main window: 'CloseMainWindow' as .NET (and a deploy script) does it, to the window .NET picks; 'main'
# WM_CLOSE to the window with the app's title. True when the process ended within $seconds.
function Close-App($app, [string] $how, [int] $seconds = 10) {
    $app.Refresh()
    Say ("  close ({0}): .NET's main window 0x{1:x} '{2}', responding: {3}" -f $how, $app.MainWindowHandle.ToInt64(),
        $app.MainWindowTitle, $app.Responding)
    $clock = [Diagnostics.Stopwatch]::StartNew()
    if ($how -eq 'CloseMainWindow') {
        Say "  CloseMainWindow(): $($app.CloseMainWindow())"
    } else {
        $window = [Win]::Find([uint32]$app.Id, $main)
        Say ("  WM_CLOSE to 0x{0:x}: {1}" -f $window.ToInt64(), [Win]::PostMessage($window, 0x10, [IntPtr]::Zero, [IntPtr]::Zero))
    }
    if ($app.WaitForExit($seconds * 1000)) {
        Say ("  ended after {0:n1} s, exit code {1}" -f $clock.Elapsed.TotalSeconds, $app.ExitCode)
        return $true
    }
    Say "  still running after $seconds s, $((Get-Process -Id $app.Id).Threads.Count) threads; its windows:"
    Show-Windows $app

    return $false
}

function Save-Stacks($app, [string] $name) {
    if (-not $cdb) { Say '  (no cdb on this runner: no thread stacks)'; return }
    $file = "$Out\close-$name-stacks.txt"
    $debugger = Start-Process $cdb -NoNewWindow -PassThru -RedirectStandardOutput $file `
        -ArgumentList "-pv -p $($app.Id) -y `"$symbols`" -c `"~*k 40; qd`""
    if (-not $debugger.WaitForExit(300000)) { $debugger.Kill() }
    Say "  thread stacks: $(Split-Path $file -Leaf); the shell's frames:"
    Get-Content $file | Select-String -Pattern '^\s*\.?\s*\d+\s+Id:|hello!' | Select-Object -First 120 |
        ForEach-Object { Say "    $($_.Line.Trim())" }
}

function Wait-Window($app, [string] $title, [int] $seconds = 20) {
    foreach ($i in 1..$seconds) {
        if ([Win]::Find([uint32]$app.Id, $title) -ne [IntPtr]::Zero) { return $true }
        Start-Sleep 1
    }
    return $false
}

function Open-Document($app) {
    $clicked = node $cdp $Port '/' "document.body.insertAdjacentHTML('beforeend', '<a id=doc target=_blank href=/selftest/document>a document</a>'); document.getElementById('doc').click(); 'clicked'"
    Say "  document link: $clicked"
    if (-not (Wait-Window $app $document)) { throw 'no document window within 20 s' }
    Start-Sleep 2
    Say '  a document window is open; the windows:'
    Show-Windows $app
}

# one situation: $act gets the running app and returns whether it ended as it should
function Test-Close([string] $name, [scriptblock] $act, [string] $expect, [bool] $wait = $true) {
    Say ''
    Say "== $name"
    $app = $null
    try {
        $app = Start-App $wait
        $ended = & $act $app
        if (-not $ended) {
            Save-Stacks $app $name
            $failed.Add("${name}: the process outlived its window")
        } elseif ($expect -and -not (Select-String -Path $phpLog -Pattern $expect -SimpleMatch -Quiet)) {
            $failed.Add("${name}: php.log has no '$expect'")
        }
    } catch {
        Say "  error: $_"
        $failed.Add("${name}: $_")
    } finally {
        if ($app -and -not $app.HasExited) { Stop-Process -Id $app.Id -Force -ErrorAction SilentlyContinue }
        if (Test-Path $phpLog) {
            Say '  php.log, the last lines:'
            Get-Content $phpLog -Tail 8 | ForEach-Object { Say "    $_" }
        }
        Start-Sleep 3
        $left = @(Get-Process msedgewebview2 -ErrorAction SilentlyContinue)
        if ($left.Count) {
            Say "  WebView2 processes left after the app: $($left.Count) (ended)"
            $left | Stop-Process -Force -ErrorAction SilentlyContinue
            Start-Sleep 2
        }
    }
}

Test-Close 'idle' { param($app) Close-App $app 'CloseMainWindow' } 'exit: done'

Test-Close 'busy' {
    param($app)
    Say "  started a long request: $(node $cdp $Port '/' "fetch('/selftest/sleep?s=40'); 'started'")"
    Start-Sleep 2
    Close-App $app 'CloseMainWindow'
} 'exit: PHP did not stop in time'

Test-Close 'starting' {
    param($app)
    Start-Sleep 1
    Say '  the windows one second after the start:'
    Show-Windows $app
    if (Close-App $app 'CloseMainWindow') { return $true }
    Say '  CloseMainWindow did not end it: WM_CLOSE to the main window'
    Close-App $app 'main'
} '' $false

Test-Close 'document' {
    param($app)
    Open-Document $app
    Close-App $app 'main'
} 'exit: the main window closed'

Test-Close 'document-deploy' {
    param($app)
    Open-Document $app
    if (Close-App $app 'CloseMainWindow' 5) { return $true }
    Say '  the first CloseMainWindow closed the document window; once more'
    Close-App $app 'CloseMainWindow'
} 'exit: done'

Test-Close 'document-closed' {
    param($app)
    Open-Document $app
    $window = [Win]::Find([uint32]$app.Id, $document)
    Say ("  WM_CLOSE to the document window 0x{0:x}: {1}" -f $window.ToInt64(), [Win]::PostMessage($window, 0x10, [IntPtr]::Zero, [IntPtr]::Zero))
    Start-Sleep 3
    Say '  the windows after the document window closed:'
    Show-Windows $app
    Close-App $app 'CloseMainWindow'
} 'exit: done'

Test-Close 'idle-long' {
    param($app)
    Start-Sleep 180
    Close-App $app 'CloseMainWindow'
} 'exit: done'

Say ''
if ($failed.Count) {
    Say "== $($failed.Count) failed:"
    $failed | ForEach-Object { Say "  $_" }
    exit 1
}
Say '== all closes ended the process'
