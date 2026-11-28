# Changelog

## 0.1.0 (2026-11-28)

The first release. Windows x64.

- **PHP inside the shell.** `noirapi.dll` (`crates/noirapi-php`, next to the exe) holds a small SAPI over the
  official thread-safe PHP 8.5 (`php\php8ts.dll`); the shell starts PHP once and runs requests on a few threads
  (`ShellConfig::threads`, default 4). `-d` settings only, no php.ini; `getenv()` answers the app's config name, data
  folder and per-install secret without putting them in the environment or `$_SERVER`.
- **The app scheme.** The window reaches PHP at `http://app.localhost/` (a Tauri custom URI scheme): no TCP port.
- **Sealed installs.** `build/scripts/build.sh` writes the SHA-256 of `app.phar`, `noirapi.dll` and everything in
  `php\` to `build/integrity`; the app compiles it in (`ShellConfig::sealed`). Every launch checks those files, holds
  them open so they cannot be swapped, and refuses unlisted files in `php\` and unlisted DLLs next to the exe, before
  any of PHP is loaded.
- **Files.** `X-Noirapi-File` (noirapi's `Response::sendFile()` with `send_file: {header: X-Noirapi-File}`): the shell
  sends the file, with `Range` and `ETag`, only from the app's `data\` and `temp\`.
- **The window.** On screen only once the loading page has drawn its spinner (cloaked until then); the page colour
  and the user's colour mode from the first frame; documents in app windows; downloads shown in Explorer; outside
  links in the PC's browser; files dragged from Explorer reach the page; no right-click menu or swipe navigation.
- **Builds on Linux.** Docker images for the toolchain (Rust, cargo-xwin, Tauri CLI, NSIS), the official PHP for
  Windows and staging; every container capped. The publisher and copyright are the app's, set in its `desktop.conf`
  or the environment at build time.
