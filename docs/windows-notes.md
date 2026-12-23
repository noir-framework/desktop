# Notes from Windows

What building and checking the shell on Windows 11 (WebView2, PHP 8.5.13 thread-safe x64) turned up, measured on
2026-11-28. Each is the reason for something in the code.

## WebView2's first frame

- After a page has *loaded*, WebView2 still shows a blank surface for ~250 ms before its first frame (#121212 in dark
  mode, white in light mode). A window shown at page load shows that blank: the "white flash".
- A hidden window renders nothing, so showing it on a "loaded" event only moves the blank.
- A window *cloaked* with `DwmSetWindowAttribute(DWMWA_CLOAK)` is shown but not drawn by Windows. Chromium, though,
  treats a cloaked window as covered and draws nothing in it either, unless its native-occlusion check is off:
  `--disable-features=…,CalculateNativeWinOcclusion` (`webview::BROWSER_ARGS`, which keeps wry's default disabled
  features; every window of an app must have the same arguments).
- Two `requestAnimationFrame`s mean a frame was produced, not that it reached the screen: 1 start in 3 still showed
  ~100 ms of blank. Two frames plus 100 ms showed the spinner first in 5 starts of 5.
- With the loading page on another origin (Tauri's own) than the app's first page (`app.localhost`) nothing holds it on
  screen until that page has painted. Measured on 2026-12-23 from the screen itself, WebView2 159, dark mode: with the
  default loading page the page colour showed in between, with an app's own loading page (a background, a blurred
  outline) white for 30-70 ms in 12 starts of 12. That page was not on screen yet either when it said it had painted
  (#121212 for 100-180 ms). Neither the colour given to WebView2 before it is created (`background_color` on the
  builder) nor 400 ms more before the first page helped. With the loading page on the app's own origin
  (`webview::loading_page`) the white was gone in 30 starts of 30 (24 dark, 6 light); the blank before the loading page
  still showed for 30-100 ms in 5 of the 24 dark ones (#121212, close to the page colour).
- `PrintWindow` renders the window anew and lags behind the screen; `CopyFromScreen` of a few rows once a frame shows
  what a person sees.

## PHP in a phar, on threads

- Opening a signed 29.6 MB `app.phar` cost ~31 ms per request, as under `php -S`: PHP checks the signature by hashing
  the whole file each time it opens the archive, and a thread-safe PHP opens it for every request (`phar.cache_list`
  does not help: its cache flag is per thread). Without the signature the same open takes ~1.2 ms (PHP 8.5, 3006
  files; the number of files hardly matters: 3000 tiny ones open in 1.5 ms). So `app.phar` is built without one.
- Two installs running at once shared OPcache's memory (named per user and PHP build): the second loads its own
  `php8ts.dll` at another address and PHP stops ("Opcode handlers are unusable due to ASLR", exit -2). Each install
  now has its own `opcache.cache_id`.
- OPcache's file cache names each file after the script's full path inside the archive
  (`temp\opcache\<id>\<id>\phar\C\Users\…\app.phar\vendor\…php.bin`): past 260 characters. PHP and the shell (Rust)
  handle that; PowerShell 5, Explorer and NSIS's `RmDir /r` do not. `rd /s /q "\\?\<folder>"` removes it (the
  uninstaller's hook does that after Tauri's own removal of the app data; by hand the same command).
- OPcache skipped every file in the phar until `opcache.file_update_protection=0`: files in a phar have no time, so
  they always look "just written".
- `php8ts.dll` cannot be delay-loaded: PHP's headers import data (`sapi_globals_offset`), not only functions. Hence a
  DLL of its own (`noirapi.dll`) that the exe loads after its file check.
- Windows looks for a DLL's imports in the DLL's own folder first. The shell loads `php\php8ts.dll` by its full path
  before `noirapi.dll`, so that import is already the right module, and refuses unlisted DLLs next to the exe.
- The first start after installing can take seconds longer: Windows Defender scans the new files when they are first
  read (9 s for 18 files, ~83 MB; 75 ms afterwards).

## Notifications

Measured on 2026-12-23, Windows 11 23H2 (`.github/scripts/notify-test.ps1`):

- After a click on a notification its window (`ShellExperienceHost`) keeps the focus, for seconds. The app's process
  gets the click through the notification's `Activated` event, but no right to take the focus: `SetForegroundWindow`
  returned 0, and so did it with a simulated Alt key, `AttachThreadInput` (refused), `SwitchToThisWindow` and minimising
  and restoring the window. Windows gives that right to a COM activator (`INotificationActivationCallback`, its class
  registered for the app's identifier), which the shell does not have; with one, a click after the app has closed could
  also start it.
- Order among windows needs no such right: always-on-top, set and taken off again, puts the window over the others
  (`notify::clicked`), also when it was not minimised but covered.
- Under "do not disturb", which a new Windows account starts in (GitHub's machines), a notification goes to the list
  without being shown; `Show` reports nothing.
- The notification's window is in neither `EnumWindows` nor UI Automation's root; `FindWindowEx` finds it (class
  `Windows.UI.Core.CoreWindow`).

## Cross-building from Linux

- `clang-cl` with PHP's headers needs `ENABLE_INTSAFE_SIGNED_FUNCTIONS`, and cargo-xwin's lower-case Windows SDK
  headers need shims for PHP's mixed-case includes (`Ws2tcpip.h`, `Winsock2.h`, `IPHlpApi.h`): `crates/noirapi-php/build.rs`.

## Driving the app from scripts

- `taskkill` without `/F`, or `WM_CLOSE` to every top-level window, also reaches Tao's hidden event window and leaves
  a process with no window. Close the visible window through UI Automation (the close button's way), or end the
  process by its PID with `/F`. A person closing the window is not affected.
- WebView2's DevTools, in a **debug build** only: `NOIRAPI_DEVTOOLS_PORT=9333`, or
  `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9333` (it replaces the arguments the shell sets, so
  add `--disable-features=…` from `webview::BROWSER_ARGS` when checking the first frame). A release build, an
  installed app, removes every `WEBVIEW2_*` variable before WebView2 starts, will not start under WebView2's
  `AdditionalBrowserArguments`, `BrowserExecutableFolder` or `UserDataFolder` policy, and ends when a debugging
  port opens anyway (`noirapi-shell`'s `guard.rs`).
  From WSL that port cannot be reached (Windows' loopback is not WSL's), so the DevTools client runs on Windows: a
  PowerShell script with `System.Net.WebSockets.ClientWebSocket` (there is no Python or Node on the Windows side).
  An installed app with the same data folder must be closed first: a second copy cannot start beside it with other
  WebView2 arguments.
- Explorer's `/select,<path>` must reach it as `/select,"<path>"`. Rust's `Command::arg` quotes the whole argument when
  the path has a space (`"/select,C:\…\report 1.pdf"`), and Explorer then ignores `/select` and opens Documents:
  `CommandExt::raw_arg` (`webview::show_download`).
- A download's folder can be changed in Tauri's `DownloadEvent::Requested`: its `destination` comes filled with
  WebView2's choice (Downloads plus the name from `Content-Disposition`), so the shell keeps the name and swaps the
  folder (`ShellConfig::download_folder`, Documents for an app whose downloads are its own documents), with Windows' " (2)" when it is taken.
  `Page.addScriptToEvaluateOnNewDocument` over that port tries a page script without a build.

## Requests that go around the scheme

- A new window handed to WebView2 (`NewWindowResponse::Create`, built with the opener's `window_features`) loads the
  link itself, and that navigation goes to the network, not to the new window's scheme handler: two GETs reached
  nginx (one with the opener as referrer) and the window showed nginx's 404, while PHP's answer to a third request
  went nowhere. The same PDF loaded by an ordinary navigation is served by the scheme, viewer included (no range
  request leaves it). Document windows are therefore opened by the shell (`Deny`, then built on the main thread).
- A page's speculation-rules prefetch (`<script type="speculationrules">`, prefetch on hover) goes to the network, not
  to the scheme handler (WebView2 157). Chromium resolves every `*.localhost` to this PC, so a prefetch of
  `http://app.localhost/` reached the web server listening on port 80 of the development PC (DevTools: `type=Prefetch`, remote
  `127.0.0.1:80`). Its 200 for `/` was kept and shown when the link was clicked: "Welcome to nginx!" in the app window,
  no request in PHP's log. Its 404s for other paths were thrown away, and those clicks went through the scheme as usual.
- `--host-resolver-rules` does not help: `MAP app.localhost ~NOTFOUND`, and even a mapping to another port, reached the
  network service's command line and changed nothing (`*.localhost` is resolved before the rules).
  `--disable-blink-features=SpeculationRules` did not stop the prefetch either.
- What works: the page script `webview::NO_PREFETCH_SCRIPT` removes speculation-rules scripts from a `MutationObserver`.
  The parser runs that callback before it runs the `</script>` it has just read, so the app's rules never apply (no
  prefetch on hover; the click is an ordinary navigation, served by PHP). Rules a script inserts later with
  `eagerness: "immediate"` were also taken out before any prefetch started.
- To capture what a window shows, `PrintWindow(hwnd, dc, PW_RENDERFULLCONTENT)` includes WebView2's content; a screen
  copy would capture whatever window is on top.
- **https from PHP's curl failed (2026-11-29).** php.net's Windows build ships no CA bundle and its libcurl does not
  read Windows' certificate store, so every curl call to an https server failed: error 60, "SSL certificate OpenSSL
  verify result: unable to get local issuer certificate (20)" (or "self-signed certificate in certificate chain (19)",
  depending on the chain the server sends). An app's OAuth token request got nothing back in production. Tests never
  saw it: they ran against an http development server. PHP's own streams (`file_get_contents('https://…')`) did work:
  PHP's openssl checks against Windows' store when `openssl.cafile` is empty. The shell now ships `php\cacert.pem`
  (`build/ca/`) and sets only `curl.cainfo` to it on Windows, so streams keep Windows' store and the roots a company
  added there. Checked through the shell's embedded PHP (`probe.exe`): with the bundle, 6/6 curl calls to an https
  host returned 200, in parallel too; without it, 6/6 failed with error 60. An app that must trust a root only
  Windows' store has (a company's TLS inspection) can add `CURLSSLOPT_NATIVE_CA` to its curl calls, or point
  `curl.cainfo` elsewhere with `ShellConfig::setting`.
