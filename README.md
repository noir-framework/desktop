# noirapi-desktop

A Windows desktop shell for [noirapi](https://github.com/noir-framework/framework) apps: the app's PHP, sealed in one
prebuilt `app.phar`, runs **inside the shell's own process** (an embedded PHP 8.5, thread-safe, a few request threads)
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

Status: **0.6.0** (2026-12-25), Windows x64 only. See [CHANGELOG.md](CHANGELOG.md).

## How an app uses it

An app's repo, a sibling of this one (e.g. `~/src/myapp`), holds a `desktop/` folder:

```text
desktop/
  desktop.conf                 what to stage and how: APP_ROOT, STAGE_PATHS, CONFIG_NAME, PHP_EXTENSIONS, BIN_NAME,
                               PUBLISHER (and COPYRIGHT), PRE_STAGE / POST_STAGE hooks, DROP_PACKAGES, ENCRYPT_SOURCE
                               (see examples/hello/desktop.conf)
  src-tauri/                   the app's Tauri crate: main.rs (a ShellConfig), tauri.conf.json (name, identifier,
                               icons, resources: the installer settings come from the shell), Cargo.lock
  templates/<config>.neon.tpl  the app's desktop config (optional), prebuilt into the archive
  templates/router.app.php     the app's router rules (optional), e.g. an SPA's history fallback
  frontend/index.html          its own loading page (optional; else build/templates/frontend); its files by relative path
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

### What goes into `app.phar`

`build/scripts/trim.php` takes out what an installed app never runs: the libraries' own docs, tests and tool settings
(licences stay), and the whole packages the app names in `desktop.conf`, e.g. a mailer Composer installs with the framework:

```bash
DROP_PACKAGES="symfony/mailer symfony/mime egulias/email-validator"
```

It follows the app's code from class to class, so **the build stops when the code still leads to a named package**, with the file and the
class, and it names the packages nothing leads to. It cannot see a class whose name is put together at run time: run
the app's tests without those packages once.

`ENCRYPT_SOURCE=1` encrypts the app's own PHP (all but `vendor/`) with a key made anew for each build and compiled into
`noirapi.dll` (`build/scripts/encrypt-source.php`; the DLL decrypts a file when PHP compiles it). It is **a deterrent, not
a lock**: the key is in the installed app (SECURITY.md). Its price: OPcache keeps no compiled code on disk, where it would be
readable, so the first page after each start is compiled again (87 ms instead of 31 for an app of 280 files, on Linux), and
the installer grows a little, as encrypted code does not compress. The app must not read its own PHP files as text.

### What gets installed

```text
<install dir>                     %LOCALAPPDATA%\<productName>\ (a per-user install)
  <bin>.exe                       the app's Tauri crate on noirapi-shell; imports nothing of PHP; holds the hash list
  noirapi.dll                     the shell's native library (crates/noirapi-php): for now the SAPI; checked
  app.phar                        the app, prebuilt; checked (no phar signature: see Pieces, build-phar.php)
  php\php8ts.dll                  the official thread-safe PHP; checked
  php\license.txt                 PHP's licence; checked
  php\cacert.pem                  the CA bundle PHP's curl checks https servers with (build/ca); checked
  php\<lib>.dll                   the DLLs the extensions load (libsqlite3, libssl-3-x64, …); checked
  php\ext\php_<name>.dll          desktop.conf's PHP_EXTENSIONS and sodium (every app), every one loaded; checked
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

The rest of the installer is the shell's (below, *The installer*).

"Checked": its SHA-256 is in `build/integrity`, compiled into the exe (`.sealed(include_str!("../../build/integrity"))`);
a launch stops before PHP is loaded if one is missing or changed, if `php\` holds a file not on the list, or if a DLL
next to the exe is not on the list. A typical app's installer: ~20 files, ~80 MB, all but the two exes checked.

### The installer

An NSIS installer (Tauri's), the same for every app: `build/scripts/tauri-config.php` hands Tauri the shell's settings
(`--config`, merged over the app's `tauri.conf.json`), and `build/templates/windows/hooks.nsh` is copied to the app's
`build/windows/`.

| What | How |
| --- | --- |
| Per-user install | `installMode: currentUser`: `%LOCALAPPDATA%\<productName>\`, no admin rights; English (`languages`) |
| Microsoft Edge WebView2 | Every install and update reads its version from the registry (all users, then this user; `0.0.0.0`, which an uninstall leaves behind, counts as missing). When it is missing, the installer downloads Microsoft's setup (the Evergreen Bootstrapper, `go.microsoft.com/fwlink/p/?LinkId=2124703`) with Windows' own downloader (urlmon) and runs it with `/silent /install`: for this user, no admin rights. Installed is what the registry says afterwards. Not installed (no internet): Retry, or Cancel the installation. Tauri's own WebView2 step is off (`webviewInstallMode: skip`): it downloads with NSISdl, which on a Linux build host is Debian's, without HTTPS, and it takes `0.0.0.0` for installed |
| Uninstall with "delete the application data" | Tauri removes `%LOCALAPPDATA%\<identifier>\` with NSIS's `RmDir /r`, which stops at 260 characters; OPcache's file cache (`temp\opcache`) has longer paths. The hook removes what is left with `rd /s /q "\\?\…"` |
| A remembered install folder in the temp folder | Tauri installs where the last install of the same `productName` went (remembered in the registry) unless `/D=` is given. A scripted test install into `%TEMP%` left that behind, and the next plain install, silent too, went there. When the remembered folder is inside the temp folder and no `/D=` was given, the hook installs in the per-user default instead. A `/D=` there, or another folder picked on the directory page, is kept |
| An older version's files | The exe, `noirapi.dll`, `app.phar` and `php\` are moved to `<install folder>.old` before the new files are copied, and deleted once those are there. An install that breaks off (a file in use, a full disk) puts them back; only where the app's exe is already there. The app's data (`%LOCALAPPDATA%\<identifier>\`) is never touched |

An app overrides any of these settings in its own `tauri.conf.json` (`bundle.windows.webviewInstallMode`,
`bundle.windows.nsis.*`), key by key: e.g. `"webviewInstallMode": {"type": "offlineInstaller"}` (+~130 MB, no internet
needed; the hook then finds WebView2 installed). An app with hooks of its own copies `hooks.nsh` and adds to it
(Tauri takes one hooks file) and sets `nsis.installerHooks`. The messages the hooks add are in English.

At launch the shell checks WebView2 again (*At launch*, step 0): the installer's check cannot see a WebView2 that is
installed but does not work.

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
PLAIN_SOURCE=1 build/scripts/build.sh <dir>  # leave the app's PHP plain in spite of its ENCRYPT_SOURCE=1 (dev-deploy.sh does)
PUBLISHER="Acme Ltd" build/scripts/build.sh <dir>  # another publisher for this build (default: desktop.conf's)
APP_BUILD_REMOTE_URL=http://localhost:8080 build/scripts/build.sh <dir>  # APP_BUILD_* reach the app's crate: option_env!()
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

Every container these scripts run is capped at 4 CPUs, 4 GB of memory and 100 MB/s of disk I/O
(`build/scripts/limits.sh`; image builds at 4 CPUs and 4 GB). Staging (the app's Composer install, `noirapi prebuild`,
its `PRE_STAGE` such as an npm build, the phar) runs in one too (`build/docker/stage.Dockerfile`), as the host user. `dev-deploy.sh` closes the running app by PID, never by image name.

## Pieces

| Path | What |
| --- | --- |
| `crates/noirapi-php` | `noirapi.dll`, **the shell's native library, next to the exe**: for now the C SAPI (`csrc/sapi.c`) linked to the official thread-safe `php8ts.dll`, one export (`noirapi_php_open`, the table of its calls with a version); more of the shell's native code will join it, so it is not in `php\`. The exe imports nothing of PHP: after the file check it loads `php\php8ts.dll`, then this DLL, by their full paths |
| `crates/noirapi-shell-php` | the installed files checked against the build's list and held open (`integrity`); PHP inside the shell (`embed`: `Php::start` loads `noirapi.dll`, a pool of request threads, `getenv()` answered by the shell, `logs\php.log`); the files PHP hands over (`files`: `X-Noirapi-File`, `Range`, `ETag`, only under `data\` and `temp\`); what PHP starts with (`settings`); the writable root (`DataDir`). No Tauri: tested on Linux against Debian's `libphp` (through `libnoirapi.so`) |
| `crates/noirapi-shell` | the window: `ShellConfig` (the app's settings) and `run()`: the file check and PHP first, the loading page (the window on screen once it has painted), warm-up, the `app` scheme handler, the PC's time zone, PHP's end with the shell; `webview`: how the app's pages behave (below) |
| `build/templates/router.php` | the shared router, `htdocs/router.php` in every archive: static files with cache headers, the app's `router.app.php` rules, then `index.php` |
| `build/templates/frontend/` | the default loading and error page: a spinner on the window's page colour, `window.showError(message, log)`, and the "painted" request that puts the window on screen |
| `build/templates/windows/hooks.nsh` | installer hooks: install in the per-user default when the remembered folder is in the temp folder; install Microsoft Edge WebView2 when it is missing; clear an older version's `php\` before installing, and on uninstall; remove the app data's long paths (OPcache's file cache) that Tauri's uninstaller cannot (*The installer*) |
| `build/scripts/tauri-config.php` | the installer settings every app gets (per-user, the hooks, Tauri's WebView2 step off), under the app's own, then the publisher, then a caller's `TAURI_CONFIG` |
| `build/docker/tauri.Dockerfile` | Rust 1.100.1, cargo-xwin, Tauri CLI 2.13.1, NSIS 3.11, the PHP 8.5.14 Windows devel pack (headers, `php8ts.lib`: `PHP_DEVEL_DIR`), Debian's `libphp8.4-embed` for the Linux tests, and the gate's tools (rustfmt, clippy, cargo-deny, cargo-machete, cargo-outdated, WebKitGTK, php-cli) |
| `build/ca/` | `cacert.pem`, the CA bundle (Mozilla's roots from curl.se, pinned by date and SHA-256; `update.sh <date>` replaces it). Every build copies it into the app's `php/`. php.net's Windows PHP ships none, and its curl does not read Windows' certificate store: every https call through curl failed (error 60) until the shell set `curl.cainfo` (`settings::ca_bundle`) |
| `build/docker/php.Dockerfile` | the official PHP 8.5.14 **thread-safe** x64 build (sha256-checked); `php-pick.sh` copies `php8ts.dll` and an app's `PHP_EXTENSIONS` with the DLLs each one loads; the shell loads every extension found there |
| `build/scripts/stage-app.sh` | stages an app (`desktop.conf`), production `vendor/`, the router, the config, `noirapi prebuild`, `app.phar`, `build-id` |
| `build/scripts/trim.php`, `encrypt-source.php` | what is taken out of the staged app, and its own PHP encrypted when it asks (*What goes into `app.phar`*) |
| `build/scripts/build-phar.php` | the archive whose stub is the router, **without a phar signature**: PHP would check one by hashing the whole archive on every request (~27 ms for 30 MB, against ~1.2 ms without); the shell's launch check (`build/integrity`) covers the file instead, and PHP runs with `phar.require_hash=0` |
| `build/scripts/build.sh` | images, PHP, staging, loading page, icons, `build/noirapi.dll`, the integrity list (`build/integrity`: SHA-256 of `app.phar`, `noirapi.dll` and every file in `php\`), cross-compile, NSIS installer |
| `examples/hello` | the smallest app on the shell (plain PHP, no Composer): what the shell gave PHP |

## At launch

0. The shell asks WebView2 for its version (`GetAvailableCoreWebView2BrowserVersionString`). None: a message box
   (Windows' own, which needs nothing of WebView2) says "<app> needs Microsoft Edge WebView2 Runtime … missing or
   damaged"; OK opens Microsoft's setup in the PC's browser, and the app ends. Later, a window that cannot be built
   (WebView2 installed but not working: a damaged runtime, a policy, a profile folder it cannot write to) or one
   that has neither loaded nor painted a page within 20 s (`DRAW_TIMEOUT`: its processes crashed or hang) ends the
   app with a message box too, with the error and what to do (restart, repair WebView2 in Settings > Apps, or
   reinstall it). Before, each of these ended the app without a word: a GUI app has no console for the error.
1. The shell prepares `%LOCALAPPDATA%\<identifier>\` (`NOIRAPI_DATA`). It empties `temp\` when the build id changed,
   makes the app's `data\` folders, and creates `data\secret.key` once: a random key the app protects its own data
   with (signed or encrypted data, stored sign-in tokens). It is kept encrypted with Windows' DPAPI for
   the current Windows user (`dpapi:<hex>`), so a copied data folder is no use on another account or PC; a plain key
   from an earlier version is encrypted in place. A key that cannot be read is set aside
   (`secret.key.unreadable-<time>`), never overwritten, and a new one is made.
2. It checks the installed files against the list compiled into the exe (`ShellConfig::sealed`): each listed file
   (`app.phar`, `noirapi.dll`, everything in `php\`) is opened so nothing else can write, rename or delete it while
   the app runs, hashed (SHA-256) and compared; a file in `php\`, or a DLL next to the exe, that is not on the list is
   refused too (Windows would find such a DLL first). One that is missing,
   changed or extra stops the launch with "<app>'s files have been changed or damaged … Reinstall <app>", before any
   of PHP is loaded. ~75 ms for 18 files (the first start after installing takes longer: Windows Defender scans
   the new files then, which it would do when PHP loads them anyway).
3. It starts PHP **inside its own process** on a thread of its own: `php\php8ts.dll` and then `noirapi.dll` (next to
   the exe), each loaded by its full path, so `noirapi.dll`'s import is that `php8ts.dll`; every `-d` setting as before (no php.ini; `curl.cainfo` is `php\cacert.pem`, so https works from curl), the extensions in `php\ext\` (their DLLs found through `php\`,
   the DLL search folder), `upload_tmp_dir` in `temp\`. `getenv()` answers `CONFIG`, `NOIRAPI_DATA`, `NOIRAPI_LAUNCH_ID` (random for each start of the app: noirapi's
   `LaunchLock` asks for the password again after a restart when the app wants that) and the secret in
   the variable the app names (default `NOIRAPI_SECRET_KEY`); none of it is in the process environment or `$_SERVER`.
   Then it starts the other request threads (`.threads(n)`, default 4).
4. Meanwhile the window is built hidden, shown cloaked (Windows draws none of it, WebView2 renders), and uncloaked when
   the loading page reports it has painted its spinner. It requests the warm-up pages in-process and, once the
   spinner is on screen, sends the window to the app: `http://app.localhost/` (the `app`
   scheme). There is no TCP port, so no other program on the PC can reach the app, and no gate.
5. Every request of the window goes to a free PHP thread, which runs `app.phar` once for it, as php-fpm would. Each
   request is a line in `logs\php.log` (the date and time in UTC, status, method, URI, time, peak memory), with PHP's
   own errors. At 10 MB the log starts over and what it held is kept in `logs\php.older.log`.
6. A response with `X-Noirapi-File: <path>` and no body (noirapi's `Response::sendFile()` with config
   `send_file: {header: X-Noirapi-File}`) is answered by the shell from that file, if it is under `data\` or `temp\`:
   `Range` (206/416) and `If-Range`, `ETag`/`If-None-Match` (304 to a `GET` or `HEAD`), PHP's other headers kept.
   Headers and bytes come from one open of the file, so a file PHP writes again meanwhile is never sent half old.
7. An app's own services (`.service(name, |service| …)`, e.g. a connector to another program on the PC) start on
   threads of their own once the warm-up is done. `service.call(request)` runs a request in the app's PHP with
   `X-Noirapi-Shell: <token>`, a token made at each launch that PHP also gets as `getenv('NOIRAPI_SHELL_TOKEN')`, so
   the app serves its internal routes only on a match (`hash_equals`), and never when its own token is empty: the same
   code on a web server has none, and `hash_equals('', '')` is true. The shell takes that header out of every
   request from the window, under any spelling PHP reads alike. A service's calls appear in `php.log` only when they
   fail (400 and up). On exit, `service.wait(timeout)` returns true and calls answer 503. The shell waits up to 2 s
   for the services (`SERVICE_STOP_TIMEOUT`), then stops PHP. Release builds abort on a panic, so a service returns
   errors instead.

**Measured on Windows (2026-11-28, a 28 MB `app.phar` of 3006 files):** PHP starts in ~30 ms. A static file from the
archive takes 2–8 ms, a server-rendered page ~35 ms. The first page after launch takes ~65 ms with OPcache's file
cache warm (every launch after the first), ~850 ms on the first launch of a build (everything compiled once). Before
the archive lost its signature, every request paid ~30 ms more for PHP to hash the whole archive (`phar.cache_list`
does not help: its cache flag is per thread in a thread-safe build). Four threads run four requests at once. A 3 MB
file handed over by `X-Noirapi-File` comes back in ~2 ms.

**PHP's settings for speed** (`noirapi-shell-php`, `default_settings` and `EmbedOptions::all_settings`): OPcache on,
never rechecking files (`validate_timestamps=0`, `file_update_protection=0`: files in a phar have no time); its file
cache in `temp\opcache` (kept between launches, emptied with `temp\` for a new build), so a launch loads compiled code
instead of compiling; an OPcache of its own per install (`opcache.cache_id`, from the install and data folders), so two
installs, or two apps on the shell, run side by side (they shared it before and the second died: "Opcode handlers are
unusable due to ASLR"), with `opcache.file_cache_fallback` should a cache still not fit; `phar.require_hash=0` for the
unsigned archive.

## In the window

What every app gets, each part switchable in `ShellConfig` (`crates/noirapi-shell/src/webview.rs`):

| What | How | Switch |
| --- | --- | --- |
| No white flash at start | The window is not on screen until the loading page has drawn its spinner: built hidden, shown *cloaked* (DWM draws nothing of it) and uncloaked when the page requests `/__noirapi/painted` (two animation frames and 100 ms after it loaded; `REVEAL_TIMEOUT`, 3 s, at the latest). WebView2's own start, a blank surface for ~250 ms after the page has loaded (#121212 in dark mode, white in light), is never seen. For that the shell turns off Chromium's native-occlusion check (`webview::BROWSER_ARGS`, with wry's default arguments): otherwise a cloaked window draws nothing. On Windows the loading page is on the app's own origin (`/__noirapi/loading/`, answered by the shell from `frontendDist`), so the browser keeps it on screen until the app's first page has painted; from another origin the window was white in between. The page colour shows behind the loading page; it comes from the user's colour mode: `data\ui-theme` (below), else Windows'. | `.page_colors(Rgb(..), Rgb(..))` (default: the colours the default loading page was drawn for) |
| Documents in app windows | A `target=_blank` link to the app's own page (a PDF) opens in an app window with WebView2's PDF viewer (zoom, print, save). The window has no address bar, is signed in (the same WebView2 environment and profile as the main window) and takes the document's title. The shell opens it and it loads its page through the app's scheme: WebView2's own new-window navigation went around the scheme, to a server on the PC. | `.document_windows(Some(DocumentWindow { width, height }))`, `None` refuses them |
| Downloads | A download (`Content-Disposition: attachment`) is saved in the user's Downloads, or Documents for an app that sets it (Windows' known folders, so a redirected or OneDrive one counts), with " (2)", " (3)"… when the name is taken there, and shown selected in Explorer once finished. | `.download_folder(DownloadFolder::Documents)`; `.show_downloads(false)`: no Explorer |
| Links outside the app | http(s) and `mailto:` links open in the PC's browser or mail program. Local servers (any port), `file:` and the like are refused, in the window and as new windows. | always |
| The window title | The main window, and a document window until its document's title arrives, are titled with the app's own name, not `productName`, which is also the install folder (`%LOCALAPPDATA%\<productName>\`) and the name in Settings > Apps: a side-by-side test install "Acme (test)" still says "Acme" in its title bar and taskbar. | `.title("Acme")` (default: `productName`) |
| The app's sign-in to its hosted service | `.remote_pages("https://example.com", &["/", "/users/*", "/oauth/authorize"])`: those pages of that one `https` origin (exact paths, or a prefix ending in `*`) stay in the window, so an OAuth sign-in ends back on `http://app.localhost/...`; the rest of that origin, and a new window for one of them, open in the PC's browser. Allowed on a server on this PC only when it is the configured origin (a development server). | `.remote_pages(origin, paths)` (default: none) |
| Only the app in its window | A page's speculation rules (`<script type="speculationrules">`, prefetch on hover) are taken out as the page is read, and a `Speculation-Rules` header is left out of PHP's responses (`webview::NO_PREFETCH_SCRIPT`, `to_http`). WebView2 sends such a prefetch to the network instead of the app's scheme, and Chromium resolves every `*.localhost` to this PC: a server there (e.g. a local nginx on port 80) answered the app's `/` and its page showed in the window. The app's pages come from PHP in the shell, so prefetching saved nothing. | always, debug builds too |
| Files dropped from Explorer | The page gets them as HTML5 drag-and-drop events (an upload drop zone); Tauri's own drop handler is off. A file dropped anywhere else would navigate to `file:`, which is refused. | always |
| One running copy | Starting the app while it runs brings its window back, minimised or not, and the second start ends before PHP is started. For an app whose copies would share more than they should: the data folder, services, page timers. Per identifier: a test build with its own runs beside the installed app. A start while the app is still closing waits for it, then opens. Windows only so far. | `.single_instance(true)` (default: off) |
| A desktop app, not a browser | Release builds only, so a debug build keeps Inspect. There is no right-click menu, except in text fields (cut, copy, paste). A two-finger touchpad swipe does not go back or forward (`overscroll-behavior-x: none`; wry already turns off the touch-screen swipe). The page gets `<html data-desktop>` for the app's own CSS. | `.desktop_pages(false)` |

**The colour mode (`data\ui-theme`).** The window needs the user's light/dark choice before PHP is up, so the app
writes it to `<NOIRAPI_DATA>\data\ui-theme` whenever the user signs in or changes it. The file holds `light`, `dark`
or `auto` (anything else counts as auto, which follows Windows). The window theme also sets WebView2's
`prefers-color-scheme`, which the loading page and an app's auto mode follow.

**Left to the app** (web side):
- Page changes that fade in: `@view-transition { navigation: auto }`. Fade in only the new page: a cross-fade shows
  WebView2's white canvas halfway.
- Confirm dialogs and toasts in the page, instead of `confirm()` / `alert()`.
- A session cookie with an expiry for "remember me": WebView2 drops session-only cookies when the app closes.
  `Secure` cookies do not work on `http://app.localhost`.

Not covered yet: mouse side buttons and Alt+Left still go back. If the touchpad swipe still navigates on some PC, the
fallback is adding `OverscrollHistoryNavigation` to the disabled features in `webview::BROWSER_ARGS`.

## Notifications

For work that ends while the user looks at another program, PHP answers any request, the window's or a service's, with
`X-Noirapi-Notify`, and Windows shows the notification under the app's name and icon:

```php
header('X-Noirapi-Notify: ' . http_build_query([
    'title' => 'Sync finished',          // needed, up to 120 characters
    'body'  => '12 new statements',      // optional, up to 400
    'open'  => '/statements?new=1',      // optional: the app's page a click opens
]));
```

- Nothing is shown while one of the app's windows is in front: the page itself says it then.
- A click puts the main window on top, whether it was minimised or behind another program. With `open` it leaves the
  page it was on, unless that page cancels the event it gets first, e.g. for an edit that is not saved:
  `addEventListener('noirapi:open', (event) => { if (unsaved) { event.preventDefault(); … event.detail.path … } })`.
- Windows does not give the window the keyboard, so the user clicks into it before typing
  ([docs/windows-notes.md](docs/windows-notes.md)).
- `header(…, false)` adds a second one to the same answer. The page never sees the header.
- `php.log` says what became of each (given to Windows, the app in front, turned off in Windows, a bad header), never
  its text. Notifications can be seen on a locked screen: put no names or amounts in them that should not be.
- Only while the app runs, and only once it is installed: Windows knows the app by the identifier in its Start menu
  shortcut. On Linux and macOS nothing is shown yet.

## Updates

An app can update itself: `.updates("https://example.com/app/latest.json", include_str!("../update.pub"))`. Off by
default, Windows only so far. The shell looks for a newer version some seconds after the first page and every 4 hours,
downloads its installer in the background and checks its signature. It never installs on its own: the app's page says
that a version is ready, and asks for the install.

```js
const show = (update) => { /* { state, current, version, notes } */ };
addEventListener('noirapi:update', (event) => show(event.detail));
show(await (await fetch('/__noirapi/update')).json());
// "Update now": 202, and the app ends, is replaced and starts again
await fetch('/__noirapi/update/install', { method: 'POST', headers: { 'X-Noirapi-Update': 'install' } });
```

- `state`: `off` (this build does not look), `none`, `downloading`, `ready`, `installing`, `failed` (the install did not
  start; the same request tries again). A failed check or download is only in `php.log`. `notes` come from the
  manifest, which is not signed: show them as text, never as HTML.
- Save what is open before the request: the app ends within seconds.
- **The key.** `cargo tauri signer generate -w <file>` makes a pair; the `.pub` file goes into the app, the private key
  stays outside of every repository. Whoever has it can put code on every PC with the app, and without it no installed
  app takes an update any more: keep a copy of it in a safe place.
- **The build.** `UPDATE_KEY=<file>` (and `UPDATE_KEY_PASSWORD_FILE=<file>`) makes `build.sh` write
  `dist/<installer>.exe.sig`. It signs in a container of its own without network, after the build: the build runs the
  code of every crate, and never sees the key.
- **The version** (`TAURI_CONFIG='{"version":"0.1.812"}'`) has to rise with every release; each part stays under 65536.
  It is part of the signature, so an old installer cannot be offered as a new version.
- **The manifest**, put on the server after the installer:
  `{"version": "0.1.812", "notes": "…", "platforms": {"windows-x86_64": {"url": "https://…/setup.exe", "signature": "<content of the .sig>"}}}`.
- HTTPS only, except for an address on this PC (`http://127.0.0.1:…`), which is compiled in: a test build. An
  `UNSEALED` or debug build looks at such an address only.

## Signing in to the app's backend

In the system browser, not the app's window, one of two ways the app chooses: the authorization code with PKCE and a
loopback redirect (PHP answers with `X-Noirapi-Sign-In` and `X-Noirapi-Sign-In-Return`; the shell listens on
`127.0.0.1`, opens the browser and sends the window back with the code), or the device code, which needs nothing of
the shell: [docs/desktop-sign-in.md](docs/desktop-sign-in.md).

## Linux (in progress)

The shell builds and runs on Linux (WebKitGTK), checked in WSL2/WSLg. There the window reaches PHP over plain HTTP on
`127.0.0.1` instead of the custom scheme, which WebKitGTK cannot carry a web app on (no cookies, no redirects, a crash
on uploads): the app's own port, a token made at each start as an `HttpOnly` cookie (403 without it, 421 for another
`Host`), PHP still inside the shell. PHP is our own build of php.net's source (php.net has no Linux binaries):
`build/docker/php-linux.Dockerfile`, thread-safe, `libphp.so` with the libraries it needs in the app's `php/lib`.

`build/scripts/build-linux.sh <app desktop dir>` makes the app's .deb, compiled on Debian 12 (it runs on Debian 12+,
Ubuntu 23.04+, current Fedora and Arch); `DEB_PACKAGE=<name>` in `desktop.conf` names the package. A real app was
built, installed with apt and used this way in WSLg, sign-in and an upgrade with migrations included. Not done yet:
Ubuntu 22.04 as the base, .rpm and AppImage, a test matrix over the distros. Findings, the distro
table and how to run and test a build in WSLg: [docs/linux-notes.md](docs/linux-notes.md).

## macOS (planned)

Begun: on GitHub's macOS runners the shell passes clippy and its tests, and `build/scripts/build-macos.sh` builds
`examples/hello` as a `.app` that starts and serves its page (not for shipping yet). What a port needs (the code's
per-system seams, a thread-safe `libphp.dylib`, signing against the
integrity list, the build script) and the decisions it waits on: [docs/macos-port.md](docs/macos-port.md).

## Why a thread-safe PHP

The window's requests run side by side on a few PHP threads inside the shell, which needs ZTS; fibers share one
request's state and cannot serve separate requests, and NTS worker processes would weaken the launch check and need
`php-cgi` on Windows: [docs/php-threads.md](docs/php-threads.md).

## Credits

The shell's structure (Rust library + thin `main.rs`, PHP started by the shell) is adapted from
[tauri-php](https://github.com/mucan54/tauri-php) by Mucan (MIT). See `NOTICE`.

## License

MIT, see [LICENSE](LICENSE). Third-party notices: [NOTICE](NOTICE). PHP for Windows, which an app's installer ships in
`php\`, is under the PHP License (`php\license.txt`).
