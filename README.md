# noirapi-desktop

A Windows desktop shell for [noirapi](https://github.com/noir-framework/framework) apps: the app's PHP, sealed in one
signed `app.phar`, runs **inside the shell's own process** (an embedded PHP 8.5, thread-safe, a few request threads)
and is shown in a WebView2 window through a custom URI scheme, so there is no `php -S`, no TCP port and nothing else on
the PC can reach the app. It plays the part for the desktop that `noirapi/framework` plays for PHP: each app adds its
settings and icons, and nothing else.

- **Sealed**: every launch checks `app.phar`, the shell's `noirapi.dll` and the PHP runtime against SHA-256 hashes
  compiled into the exe, before any of PHP is loaded, and holds those files so nothing can swap them while it runs.
- **No white flash**: the window goes on screen only once the loading page's spinner is drawn.
- **Files**: PHP hands a file to the shell (`X-Noirapi-File`, noirapi's `Response::sendFile()`), which sends it with
  `Range` and `ETag`; documents open in app windows with WebView2's PDF viewer; files dragged from Explorer reach the
  page.
- **Built on Linux**: Docker images cross-compile the Windows installer (Tauri 2, cargo-xwin, NSIS); the publisher is
  the app's, set at build time.

Status: **0.1.0** (2026-11-28), Windows x64 only. See [CHANGELOG.md](CHANGELOG.md).

## How an app uses it

An app's repo, a sibling of this one (e.g. `~/src/myapp`), holds a `desktop/` folder:

```text
desktop/
  desktop.conf                 what to stage and how: APP_ROOT, STAGE_PATHS, CONFIG_NAME, PHP_EXTENSIONS, BIN_NAME,
                               PUBLISHER (and COPYRIGHT), PRE_STAGE / POST_STAGE hooks (see examples/hello/desktop.conf)
  src-tauri/                   the app's Tauri crate: main.rs (a ShellConfig), tauri.conf.json, capabilities/, Cargo.lock
  templates/<config>.neon.tpl  the app's desktop config (optional), prebuilt into the archive
  templates/router.app.php     the app's router rules (optional), e.g. an SPA's history fallback
  frontend/index.html          its own loading page (optional; else build/templates/frontend)
  assets/icon-source.png       the icon; build.sh makes src-tauri/icons/ from it
```

```rust
// desktop/src-tauri/src/main.rs
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    noirapi_shell::run(
        noirapi_shell::ShellConfig::new("myapp.desktop", include_str!("../../build/build-id"))
            .sealed(include_str!("../../build/integrity"))
            .setting("upload_max_filesize=45M")
            .setting("post_max_size=46M")
            .data_dir("storage")
            .warm_up(&["/", "/admin/"]),
        tauri::generate_context!(),
    );
}
```

Its `Cargo.toml` takes `noirapi-shell = { path = "../../../noirapi-desktop/crates/noirapi-shell" }` and the same pinned
`tauri`/`tauri-build` as this workspace. That becomes a git dependency once this repo has a remote.

### What gets installed

```text
<install dir>                     %LOCALAPPDATA%\<productName>\ (a per-user install)
  <bin>.exe                       the app's Tauri crate on noirapi-shell; imports nothing of PHP; holds the hash list
  noirapi.dll                     the shell's native library (crates/noirapi-php): for now the SAPI; checked
  app.phar                        the app, signed and prebuilt; checked
  php\php8ts.dll                  the official thread-safe PHP; checked
  php\license.txt                 PHP's licence; checked
  php\<lib>.dll                   the DLLs the extensions load (libsqlite3, libssl-3-x64, …); checked
  php\ext\php_<name>.dll          desktop.conf's PHP_EXTENSIONS, every one loaded; checked
  uninstall.exe                   written by the installer
```

`bundle.resources` in the app's `tauri.conf.json` makes it:

```json
"resources": {
  "../build/noirapi.dll": "noirapi.dll",
  "../build/php-win/": "php/",
  "../build/app.phar": "app.phar"
}
```

"Checked": its SHA-256 is in `build/integrity`, compiled into the exe (`.sealed(include_str!("../../build/integrity"))`);
a launch stops before PHP is loaded if one is missing or changed, if `php\` holds a file not on the list, or if a DLL
next to the exe is not on the list. A typical app's installer: ~20 files, ~80 MB, all but the two exes checked.

## Commands

```bash
build/scripts/gate.sh                      # the Rust gate (Docker): fmt, clippy Linux + Windows, tests, deny, machete
build/scripts/gate.sh --outdated           # also cargo outdated (when Cargo.toml / Cargo.lock change)
build/scripts/build.sh examples/hello      # the example's installer -> examples/hello/dist/
build/scripts/build.sh ../myapp/desktop    # an app's installer -> ../myapp/desktop/dist/
SKIP_STAGE=1 build/scripts/build.sh <dir>  # only recompile the shell
UNSEALED=1 build/scripts/build.sh <dir>    # an exe that does not check its files (the dev loop's)
TAURI_CONFIG='{"identifier":"com.x.test"}' build/scripts/build.sh <dir>  # a test build with its own data folder
build/scripts/build.sh <dir> --rebuild     # rebuild the Docker images too
PUBLISHER="Acme Ltd" build/scripts/build.sh <dir>  # another publisher for this build (default: desktop.conf's)
build/scripts/dev-deploy.sh ../myapp/desktop  # dev loop on this PC's Windows: new app.phar into the installed app, restart
build/scripts/dev-deploy.sh <dir> --shell  # ... also the exe (unsealed) and php\ (after a shell change); --no-build: deploy as is
```

**The publisher** (the installer, the exe's company and copyright details, the uninstall entry) is the app's, never
the shell's: `PUBLISHER=` in the app's `desktop.conf`, or `PUBLISHER=…` in the environment for one build (it wins);
`COPYRIGHT` likewise, default `Copyright © <year> <publisher>`. A build without a publisher stops. Put no `publisher` in
`tauri.conf.json`: `build.sh` passes both to Tauri (`TAURI_CONFIG`, under a `TAURI_CONFIG` of your own).

An installer's exe checks its files, so the plain `dev-deploy.sh` (a new `app.phar` only) needs an unsealed exe: run
`--shell` once first.

The embedded PHP without a window, for timing a build on Windows from WSL (`crates/noirapi-shell-php/examples/probe.rs`,
cross-built with `cargo xwin build -p noirapi-shell-php --example probe --release --target x86_64-pc-windows-msvc`;
the install dir holds `noirapi.dll`, its `php\` `php8ts.dll`; the probe does not check the files):

```bash
probe.exe <install dir> <data dir> <config> [--threads N] [--script FILE] [--setting k=v]... [--env K=V]... [PATH]...
```

Every container these scripts run is capped at 4 CPUs, 8 GB of memory and 100 MB/s of disk I/O
(`build/scripts/limits.sh`; image builds at 4 CPUs and 8 GB). Staging (the app's Composer install, `noirapi prebuild`,
its `PRE_STAGE` such as an npm build, the phar) runs in one too (`build/docker/stage.Dockerfile`), as the host user. `dev-deploy.sh` closes the running app by PID, never by image name.

## Pieces

| Path | What |
| --- | --- |
| `crates/noirapi-php` | `noirapi.dll`, **the shell's native library, next to the exe**: for now the C SAPI (`csrc/sapi.c`) linked to the official thread-safe `php8ts.dll`, one export (`noirapi_php_open`, the table of its calls with a version); more of the shell's native code will join it, so it is not in `php\`. The exe imports nothing of PHP: after the file check it loads `php\php8ts.dll`, then this DLL, by their full paths |
| `crates/noirapi-shell-php` | the installed files checked against the build's list and held open (`integrity`); PHP inside the shell (`embed`: `Php::start` loads `noirapi.dll`, a pool of request threads, `getenv()` answered by the shell, `logs\php.log`); the files PHP hands over (`files`: `X-Noirapi-File`, `Range`, `ETag`, only under `data\` and `temp\`); what PHP starts with (`settings`); the writable root (`DataDir`). No Tauri: tested on Linux against Debian's `libphp` (through `libnoirapi.so`) |
| `crates/noirapi-shell` | the window: `ShellConfig` (the app's settings) and `run()`: the file check and PHP first, the loading page (the window on screen once it has painted), warm-up, the `app` scheme handler, the PC's time zone, PHP's end with the shell; `webview`: how the app's pages behave (below) |
| `build/templates/router.php` | the shared router, `htdocs/router.php` in every archive: static files with cache headers, the app's `router.app.php` rules, then `index.php` |
| `build/templates/frontend/` | the default loading and error page: a spinner on the window's page colour, `window.showError(message, log)`, and the "painted" request that puts the window on screen |
| `build/templates/windows/hooks.nsh` | installer hooks: clear an older version's `php\` before installing, and on uninstall |
| `build/docker/tauri.Dockerfile` | Rust 1.99.1, cargo-xwin, Tauri CLI 2.12.6, NSIS 3.11, the PHP 8.5.13 Windows devel pack (headers, `php8ts.lib`: `PHP_DEVEL_DIR`), Debian's `libphp8.4-embed` for the Linux tests, and the gate's tools (rustfmt, clippy, cargo-deny, cargo-machete, cargo-outdated, WebKitGTK, php-cli) |
| `build/docker/php.Dockerfile` | the official PHP 8.5.13 **thread-safe** x64 build (sha256-checked); `php-pick.sh` copies `php8ts.dll` and an app's `PHP_EXTENSIONS` with the DLLs each one loads; the shell loads every extension found there |
| `build/scripts/stage-app.sh` | stages an app (`desktop.conf`), production `vendor/`, the router, the config, `noirapi prebuild`, `app.phar`, `build-id` |
| `build/scripts/build-phar.php` | the signed (SHA-256) archive whose stub is the router |
| `build/scripts/build.sh` | images, PHP, staging, loading page, icons, `build/noirapi.dll`, the integrity list (`build/integrity`: SHA-256 of `app.phar`, `noirapi.dll` and every file in `php\`), cross-compile, NSIS installer |
| `examples/hello` | the smallest app on the shell (plain PHP, no Composer): what the shell gave PHP |

## At launch

1. The shell prepares `%LOCALAPPDATA%\<identifier>\` (`NOIRAPI_DATA`). It empties `temp\` when the build id changed,
   makes the app's `data\` folders, and creates `data\secret.key` once.
2. It checks the installed files against the list compiled into the exe (`ShellConfig::sealed`): each listed file
   (`app.phar`, `noirapi.dll`, everything in `php\`) is opened so nothing else can write, rename or delete it while
   the app runs, hashed (SHA-256) and compared; a file in `php\`, or a DLL next to the exe, that is not on the list is
   refused too (Windows would find such a DLL first). One that is missing,
   changed or extra stops the launch with "<app>'s files have been changed or damaged … Reinstall <app>", before any
   of PHP is loaded. ~75 ms for 18 files (the first start after installing takes longer: Windows Defender scans
   the new files then, which it would do when PHP loads them anyway).
3. It starts PHP **inside its own process** on a thread of its own: `php\php8ts.dll` and then `noirapi.dll` (next to
   the exe), each loaded by its full path, so `noirapi.dll`'s import is that `php8ts.dll`; every `-d` setting as before (no php.ini), the extensions in `php\ext\` (their DLLs found through `php\`,
   the DLL search folder), `upload_tmp_dir` in `temp\`. `getenv()` answers `CONFIG`, `NOIRAPI_DATA` and the secret in
   the variable the app names (default `NOIRAPI_SECRET_KEY`); none of it is in the process environment or `$_SERVER`.
   Then it starts the other request threads (`.threads(n)`, default 4).
4. Meanwhile the window is built hidden, shown cloaked (Windows draws none of it, WebView2 renders), and uncloaked when
   the loading page reports it has painted its spinner. It requests the warm-up pages in-process and, once the
   spinner is on screen, sends the window to the app: `http://app.localhost/` (the `app`
   scheme). There is no TCP port, so no other program on the PC can reach the app, and no gate.
5. Every request of the window goes to a free PHP thread, which runs `app.phar` once for it, as php-fpm would. Each
   request is a line in `logs\php.log` (status, method, URI, time, peak memory), with PHP's own errors.
6. A response with `X-Noirapi-File: <path>` and no body (noirapi's `Response::sendFile()` with config
   `send_file: {header: X-Noirapi-File}`) is answered by the shell from that file, if it is under `data\` or `temp\`:
   `Range` (206/416), `ETag`/`If-None-Match` (304), PHP's other headers kept.

**Measured on Windows (2026-11-28, a 29.6 MB `app.phar`):** PHP starts in ~30 ms; a request costs the app's own
time plus ~31 ms for PHP to open and verify the signed archive (`file_exists('phar://…')` alone takes that; the same
cost as under `php -S`; `phar.cache_list` does not help: its cache flag is per thread in a thread-safe build). Four
threads run four requests at once. A 3 MB file handed over by `X-Noirapi-File` comes back in ~2 ms.

## In the window

What every app gets, each part switchable in `ShellConfig` (`crates/noirapi-shell/src/webview.rs`):

| What | How | Switch |
| --- | --- | --- |
| No white flash at start | The window is not on screen until the loading page has drawn its spinner: built hidden, shown *cloaked* (DWM draws nothing of it) and uncloaked when the page requests `/__noirapi/painted` (two animation frames and 100 ms after it loaded; `REVEAL_TIMEOUT`, 3 s, at the latest). WebView2's own start, a blank surface for ~250 ms after the page has loaded (#121212 in dark mode, white in light), is never seen. For that the shell turns off Chromium's native-occlusion check (`webview::BROWSER_ARGS`, with wry's default arguments): otherwise a cloaked window draws nothing. The page colour shows behind the loading page and between it and the app's first page; it comes from the user's colour mode: `data\ui-theme` (below), else Windows'. | `.page_colors(Rgb(..), Rgb(..))` (default: the colours the default loading page was drawn for) |
| Documents in app windows | A `target=_blank` link to the app's own page (a PDF) opens in an app window with WebView2's PDF viewer (zoom, print, save). The window has no address bar, is signed in (it shares the opener's WebView2 environment) and takes the document's title. | `.document_windows(Some(DocumentWindow { width, height }))`, `None` refuses them |
| Downloads | A finished download is saved in Downloads and shown selected in Explorer. | `.show_downloads(false)` |
| Links outside the app | http(s) and `mailto:` links open in the PC's browser or mail program. Local servers (any port), `file:` and the like are refused, in the window and as new windows. | always |
| Files dropped from Explorer | The page gets them as HTML5 drag-and-drop events (an upload drop zone); Tauri's own drop handler is off. A file dropped anywhere else would navigate to `file:`, which is refused. | always |
| A desktop app, not a browser | Release builds only, so a debug build keeps Inspect. There is no right-click menu, except in text fields (cut, copy, paste). A two-finger touchpad swipe does not go back or forward (`overscroll-behavior-x: none`; wry already turns off the touch-screen swipe). The page gets `<html data-desktop>` for the app's own CSS. | `.desktop_pages(false)` |

**The colour mode (`data\ui-theme`).** The window needs the user's light/dark choice before PHP is up, so the app
writes it to `<NOIRAPI_DATA>\data\ui-theme` whenever the user signs in or changes it. The file holds `light`, `dark`
or `auto` (anything else counts as auto, which follows Windows). The window theme also sets WebView2's
`prefers-color-scheme`, which the loading page and an app's auto mode follow.

**Left to the app** (web side):
- Page changes that fade in: `@view-transition { navigation: auto }`. Fade in only the new page: a cross-fade shows
  WebView2's white canvas halfway.
- Speculation rules that prefetch on hover.
- Confirm dialogs and toasts in the page, instead of `confirm()` / `alert()`.
- A session cookie with an expiry for "remember me": WebView2 drops session-only cookies when the app closes.
  `Secure` cookies do not work on `http://app.localhost`.

Not covered yet: mouse side buttons and Alt+Left still go back. If the touchpad swipe still navigates on some PC, the
fallback is adding `OverscrollHistoryNavigation` to the disabled features in `webview::BROWSER_ARGS`.

## Credits

The shell's structure (Rust library + thin `main.rs`, PHP started by the shell) is adapted from
[tauri-php](https://github.com/mucan54/tauri-php) by Mucan (MIT). See `NOTICE`.

## License

MIT, see [LICENSE](LICENSE). Third-party notices: [NOTICE](NOTICE). PHP for Windows, which an app's installer ships in
`php\`, is under the PHP License (`php\license.txt`).
