# The self-update test (ShellConfig::updates) with two signed test versions of examples/hello, on a PC or in CI. It
# installs, updates and uninstalls an app of its own identifier; nothing else is touched. About two minutes.
#
#   no server     the app runs, php.log says that the check failed
#   signature     a signature of another file: not installed
#   old as new    the old installer offered under a higher version: not installed
#   locked        a file in php\ is held open: the installer changes nothing, the old version starts again
#   halfway       the installer breaks off after the first new files: the old version is put back and starts again
#   update        the page asks for the install: the new version is there and its window is open, the data is kept
#
#   powershell update-test.ps1 -Old <0.1.1 setup.exe> -New <0.1.2 setup.exe>     each with its .sig next to it
#
# The builds: identifier org.noirapi.hello.updatetest, productName "Noirapi Hello Update", versions 0.1.1 and 0.1.2,
# APP_BUILD_UPDATES=http://127.0.0.1:8177/latest.json, APP_BUILD_UPDATE_PUBKEY and UPDATE_KEY of a throwaway key.
param(
    [Parameter(Mandatory)] [string] $Old,
    [Parameter(Mandatory)] [string] $New
)
$ErrorActionPreference = 'Stop'
$base = "$env:LOCALAPPDATA\org.noirapi.hello.updatetest"
$install = "$env:LOCALAPPDATA\Noirapi Hello Update"
$exe = "$install\hello.exe"
$log = "$base\logs\php.log"
$seen = "$base\update-test.txt"
$served = Join-Path $env:TEMP 'noirapi-update-test-served'
$failed = $false

function Check([bool] $ok, [string] $what) {
    if ($ok) { "PASS $what" } else { "FAIL $what"; $script:failed = $true }
}
function Get-App { @(Get-Process hello -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe }) }
function Stop-App {
    Get-App | Stop-Process -Force -ErrorAction SilentlyContinue
    foreach ($i in 1..40) { if (-not (Get-App)) { break }; Start-Sleep -Milliseconds 100 }
}
function Wait-For([scriptblock] $what, [int] $seconds) {
    foreach ($i in 1..($seconds * 5)) {
        if (& $what) { return $true }
        Start-Sleep -Milliseconds 200
    }
    return $false
}
function In-Log([string] $text) {
    (Test-Path $log) -and [bool](Select-String -Path $log -SimpleMatch $text -ErrorAction SilentlyContinue)
}
# not Start-Process -Wait: that waits for the app too, which the installer starts at its end
function Install([string] $setup, [string[]] $with) {
    $run = Start-Process $setup -ArgumentList $with -PassThru
    if (-not $run.WaitForExit(60000)) { Stop-Process -Id $run.Id -Force; throw "$setup $with did not end" }
}
function Files { (Get-ChildItem $install -Recurse -File | Where-Object Name -ne 'uninstall.exe' | Get-FileHash | ForEach-Object { "$($_.Hash) $($_.Path)" }) -join "`n" }
function Offer([string] $version, [string] $installer, [string] $signature) {
    Copy-Item $installer "$served\setup.exe" -Force
    @{ version = $version; notes = 'A test'; platforms = @{ 'windows-x86_64' = @{
        url = 'http://127.0.0.1:8177/setup.exe'; signature = [System.IO.File]::ReadAllText((Resolve-Path -LiteralPath $signature)) } } } |
        ConvertTo-Json -Depth 5 | Out-File "$served\latest.json" -Encoding ascii
}
# starts the app and waits for a line in php.log, which begins anew with each start
function Refused([string] $line, [string] $what) {
    Stop-App
    Remove-Item $log -ErrorAction SilentlyContinue
    $app = Start-Process $exe -PassThru
    Check (Wait-For { In-Log $line } 40) $what
    Check (-not $app.HasExited) "$($what.Split(':')[0]): the app goes on"
    Select-String -Path $log -SimpleMatch 'update:' | ForEach-Object { "     $($_.Line)" }
}

# files over HTTP on 127.0.0.1 (HttpListener would need rights for that address)
$server = {
    param($folder)
    $listener = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback, 8177)
    $listener.Start()
    while ($true) {
        $client = $listener.AcceptTcpClient()
        try {
            $stream = $client.GetStream()
            $reader = [System.IO.StreamReader]::new($stream)
            $name = [System.IO.Path]::GetFileName($reader.ReadLine().Split(' ')[1])
            while ($reader.ReadLine()) { }
            $body = [System.IO.File]::ReadAllBytes((Join-Path $folder $name))
            $head = [System.Text.Encoding]::ASCII.GetBytes("HTTP/1.1 200 OK`r`nContent-Length: $($body.Length)`r`nConnection: close`r`n`r`n")
            $stream.Write($head, 0, $head.Length)
            $stream.Write($body, 0, $body.Length)
            $stream.Flush()
        } catch { } finally { $client.Close() }
    }
}

$job = $null
$hold = $null
Remove-Item $served, $base -Recurse -Force -ErrorAction SilentlyContinue
[void](New-Item $served, $base -ItemType Directory -Force)
try {
    Install $Old '/S'
    Check (Test-Path $exe) 'the old version is installed'
    $before = Files

    Refused 'update: the check failed' 'no server: the check fails quietly'

    $job = Start-Job $server -ArgumentList $served
    Offer '0.1.2' $New "$Old.sig"
    Refused 'update: 0.1.2 was not downloaded' 'signature: of another file, refused'
    Offer '0.1.3' $Old "$Old.sig"
    Refused 'update: 0.1.3 was not downloaded' 'old as new: refused'
    Stop-App

    $hold = [System.IO.File]::Open("$install\php\php8ts.dll", 'Open', 'Read', 'Read')
    Install $New '/S', '/UPDATE', '/R'
    $hold.Close()
    Check ((Files) -eq $before) 'locked: every file is as it was'
    Check (-not (Test-Path "$install.old")) 'locked: nothing is left behind'
    Check (Wait-For { Get-App } 10) 'locked: the old version starts again'
    Stop-App

    # a folder in the place of a file the installer writes later: it breaks off with some new files there
    $setup = Start-Process $New -ArgumentList '/S', '/UPDATE', '/R' -PassThru
    $blocked = $false
    while (-not $setup.HasExited) {
        if (-not $blocked -and (Test-Path "$install.old\php\php8ts.dll")) {
            [void](New-Item "$install\php\php8ts.dll\x" -ItemType Directory -Force -ErrorAction SilentlyContinue)
            $blocked = Test-Path "$install\php\php8ts.dll\x"
        }
    }
    Check $blocked 'halfway: the installer was broken off'
    Check ((Files) -eq $before) 'halfway: every file is as it was'
    Check (-not (Test-Path "$install.old")) 'halfway: nothing is left behind'
    Check (Wait-For { In-Log 'startup: PHP up' } 15) 'halfway: the old version starts again'
    Stop-App

    # the page reports to this file, and installs what is ready (examples/hello)
    [void](New-Item "$base\data" -ItemType Directory -Force)
    'kept' | Out-File "$base\data\update-test-kept.txt" -Encoding ascii
    '' | Out-File $seen -Encoding ascii
    Offer '0.1.2' $New "$New.sig"
    Remove-Item $log -ErrorAction SilentlyContinue
    $app = Start-Process $exe -PassThru
    Check (Wait-For { $app.HasExited } 60) 'update: the old version ends'
    $clock = [System.Diagnostics.Stopwatch]::StartNew()
    Check (Wait-For { (Get-Content $seen -Raw) -match '%200\.1\.2%20null' } 60) "update: the new version's page is open"
    "INFO update: $([int]$clock.Elapsed.TotalSeconds) s from the old version's end to the new one's page"
    Check (@(Get-App).Count -eq 1) 'update: one copy runs'
    Check ((Get-App)[0].MainWindowHandle -ne 0) 'update: its window is there'
    Check ((Files) -ne $before) 'update: the files are new'
    Check ((Get-Content $seen -Raw) -match 'post%20403%20202') 'update: a request without the header was refused'
    Check ((Get-Content "$base\data\update-test-kept.txt") -eq 'kept') 'update: the data is kept'
    Check (-not (Test-Path "$install.old")) 'update: nothing is left behind'
} finally {
    '== what the page saw'
    if (Test-Path $seen) { Get-Content $seen }
    '== php.log'
    if (Test-Path $log) { Get-Content $log -Encoding UTF8 | Select-String 'update|startup|integrity|exit' }
    if ($hold) { $hold.Close() }
    if ($job) { Stop-Job $job; Remove-Job $job -Force }
    Stop-App
    if (Test-Path "$install\uninstall.exe") { Start-Process "$install\uninstall.exe" -ArgumentList '/S' -Wait; Start-Sleep 3 }
    Remove-Item $served, $base, $install -Recurse -Force -ErrorAction SilentlyContinue
}
if ($failed) { throw 'the update test has failures' }
