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
- Between the loading page (Tauri's own origin) and the app's first page (`app.localhost`) there is no paint holding:
  one frame of the window's page colour.

## PHP in a phar, on threads

- Opening and verifying a signed 29.6 MB `app.phar` costs ~31 ms per request, as under `php -S`. `phar.cache_list`
  does not help in a thread-safe build (its cache flag is per thread).
- OPcache skipped every file in the phar until `opcache.file_update_protection=0`: files in a phar have no time, so
  they always look "just written".
- `php8ts.dll` cannot be delay-loaded: PHP's headers import data (`sapi_globals_offset`), not only functions. Hence a
  DLL of its own (`noirapi.dll`) that the exe loads after its file check.
- Windows looks for a DLL's imports in the DLL's own folder first. The shell loads `php\php8ts.dll` by its full path
  before `noirapi.dll`, so that import is already the right module, and refuses unlisted DLLs next to the exe.
- The first start after installing can take seconds longer: Windows Defender scans the new files when they are first
  read (9 s for 18 files, ~83 MB; 75 ms afterwards).

## Cross-building from Linux

- `clang-cl` with PHP's headers needs `ENABLE_INTSAFE_SIGNED_FUNCTIONS`, and cargo-xwin's lower-case Windows SDK
  headers need shims for PHP's mixed-case includes (`Ws2tcpip.h`, `Winsock2.h`, `IPHlpApi.h`): `crates/noirapi-php/build.rs`.

## Driving the app from scripts

- `taskkill` without `/F`, or `WM_CLOSE` to every top-level window, also reaches Tao's hidden event window and leaves
  a process with no window. Close the visible window through UI Automation (the close button's way), or end the
  process by its PID with `/F`. A person closing the window is not affected.
- WebView2's DevTools: `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9333` (it replaces the
  arguments the shell sets, so add `--disable-features=…` from `webview::BROWSER_ARGS` when checking the first frame).
- To capture what a window shows, `PrintWindow(hwnd, dc, PW_RENDERFULLCONTENT)` includes WebView2's content; a screen
  copy would capture whatever window is on top.
