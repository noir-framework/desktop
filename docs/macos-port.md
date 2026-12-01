# Porting the shell to macOS

A guide for whoever builds the macOS version (written 2026-11-29, before any work on a Mac). It says what the shell
is, where the code differs per system, what macOS will need, and what is still to decide. The points marked **check**
are expectations to confirm first.

**Done so far (2026-11-29, on GitHub's macOS runners, `.github/workflows/macos.yml`):**

- PHP 8.5.13 thread-safe with the embed SAPI as `libphp.dylib`: `build/scripts/php-macos.sh` (Homebrew's libraries,
  the Linux image's extensions).
- The bridge and PHP are `libnoirapi.dylib` and `php/libphp.dylib` on macOS, and `RTLD_GLOBAL` is macOS's value
  (`embed.rs`).
- clippy with warnings as errors and every test pass on macOS, the embedded-PHP tests included.
- `build/scripts/build-macos.sh` builds an app as a `.app` natively (no Docker). It:
  - stages it with `stage-app.sh` and that PHP;
  - rewrites the bridge's import to `@loader_path/php/libphp.dylib`;
  - signs everything ad-hoc again *before* hashing the integrity list;
  - runs `tauri build --bundles app`.
- `examples/hello` built this way starts on the runner:
  - the integrity check passes (4 files);
  - PHP starts 4 request threads;
  - the page and its CSS come over the loopback transport.

  CI keeps `php.log` and a screenshot with each run.
- The `.app` is self-contained. Every library PHP and its extensions load (37 from Homebrew: ICU, OpenSSL, curl,
  libxml2, …) is copied into `php/lib/` with `@loader_path` imports. The build fails if anything still points
  outside the app or the system.
- CI builds hello with all 17 shared extensions, and all of them load with no warning.
- The bundle is 89 MB, and the launch check of its 58 files takes ~0.8 s on the runner.
- The launch check works on macOS. CI changes one byte of `app.phar`, then plants an extra `php/ext/planted.so`. Both
  times the app shows "files have been changed or damaged … Reinstall" and never starts PHP.
- **What apps do works in the real window** (`examples/hello`'s `selftest.php`, run by CI with `NOIRAPI_SELFTEST=1`,
  then `=2` after a restart):
  - an upload (`FormData`, multipart, 300 KB);
  - a POST with a 303;
  - a 1 MB file from PHP (`X-Noirapi-File`), whole and a Range;
  - an attachment saved to `~/Downloads`;
  - a web link opened in the browser while the window stays;
  - session and remember-me cookies, localStorage and SQLite rows, the last three across a restart (the session cookie
    goes, as it should);
  - DNS, TCP, http and https from PHP (streams and curl);
  - all 17 extensions doing real work (e.g. sodium Ed25519, intl, gd, zip).
- **Found by it, fixed: PHP must be linked with a two-level namespace.**
  - The symptom: the first https call from PHP crashed the app.
  - What lldb showed: `openssl.so`'s `SSL_CTX_new` ran Apple's BoringSSL, which WebKit loads into every app with a
    webview.
  - The cause: PHP's bundled libtool links extensions with `-flat_namespace -undefined suppress` unless
    `MACOSX_DEPLOYMENT_TARGET` is a 10.x, so every symbol went to the first loaded library with that name. The PHP
    command line worked, because no WebKit is loaded there.
  - The fix: `php-macos.sh` rewrites the generated libtool to `-undefined dynamic_lookup`, and fails if `libphp` or
    an extension is still flat (`otool -hv` must show `TWOLEVEL`). The same applies to a macOS PHP built any other
    way.
- WebKit pauses the timers of a window that is fully covered (here by the browser it opened). The page carries on when
  the window shows again; tests must not wait on a timer while the window is hidden.
- Not for shipping yet:
  - there is no Developer ID or notarization;
  - Homebrew's libraries target the macOS they were built for (the minimum version is still to decide).

Read first: [README.md](../README.md) (what the shell does), [linux-notes.md](linux-notes.md) (the last port: most of
it applies to macOS), [windows-notes.md](windows-notes.md), [php-threads.md](php-threads.md) (why a thread-safe PHP).

## The shell in one paragraph

A Tauri 2 app whose PHP runs **inside its own process**: the app's code is one prebuilt `app.phar`, PHP is an embedded
thread-safe `libphp` loaded at runtime (never linked into the exe), and `crates/noirapi-php` is the small C SAPI
between them (`noirapi.dll` / `libnoirapi.so`). Before loading any of it, the exe checks every file against SHA-256
hashes compiled into it (`build/integrity`, `ShellConfig::sealed`). On Windows the window gets its pages through a
custom URI scheme; on Linux (and so far on every system that is not Windows) over HTTP on `127.0.0.1` with a token
(`crates/noirapi-shell/src/loopback.rs`), because WebKitGTK's custom scheme kept no cookies, followed no redirects and
crashed on uploads. Each app is a sibling repo with a `desktop/` folder (`desktop.conf`, `src-tauri/`, an icon); the
shell's scripts build it.

## Where the code splits per system today

Everything not Windows is written for Linux. `#[cfg(not(windows))]` already makes macOS take the Linux path, so it may
compile almost as is; these are the places that are Linux-specific and need a macOS branch (`target_os = "macos"`):

| Where | Today (not Windows) | On macOS |
| --- | --- | --- |
| `crates/noirapi-shell-php/src/embed.rs`, `mod os` (`RTLD_NOW`, `RTLD_GLOBAL`) | the constants are Linux's: `RTLD_GLOBAL = 0x100` | **done**: `0x8` on macOS (`0x100` is `RTLD_FIRST` there) |
| `embed.rs`, `BRIDGE_FILE` and the `preload` (`libphp.so`) | `libnoirapi.so`, `php/libphp.so` | **done**: `libnoirapi.dylib`, `php/libphp.dylib` (`build-macos.sh` writes the integrity list with them) |
| `embed.rs`, `use_dll_dir` | nothing (rpath `$ORIGIN` finds `php/lib`) | nothing, if the libraries use `@loader_path` / `@rpath` install names (below) |
| `crates/noirapi-php/build.rs`, `unix()` | `php-config --includes`, `-lphp` | the same with the macOS PHP's `php-config`; the cdylib must find `libphp.dylib` at runtime by `@rpath` (set an rpath of `@loader_path/php`) |
| `crates/noirapi-shell-php/src/settings.rs`, `extension_name` | `<name>.so` | `<name>.so` too (PHP's extensions are `.so` on macOS): **check** |
| `crates/noirapi-shell/src/webview.rs`, `open_outside` | `xdg-open` | **done**: `open <url>` (CI: Safari opens) |
| `webview.rs`, `show_download` | D-Bus `FileManager1.ShowItems`, else `xdg-open` | **done**: `open -R <path>` (Finder, file selected; not checked by CI) |
| `crates/noirapi-shell/src/alert.rs`, `show` | stderr only | a real dialog: `CFUserNotificationDisplayAlert` (CoreFoundation, works without the app's run loop, like Windows' `MessageBoxW`), or `osascript` as a stopgap |
| `crates/noirapi-shell/src/lib.rs`, `downloads` | the XDG folder, else `~/Downloads` / `~/Documents` | Tauri's `download_dir()` / `document_dir()` are `~/Downloads` / `~/Documents`: likely fine as is |
| `lib.rs`, `cloak` / `present` | no cloaking: the window stays hidden until the loading page has painted | **check** that a hidden `WKWebView` still renders and sends `/__noirapi/painted` (a hidden window may throttle `requestAnimationFrame`); `REVEAL_TIMEOUT` (3 s) is the fallback either way |
| `crates/noirapi-shell-php/src/data.rs` | `secret.key` as a 0600 file | the same, or the Keychain: **a decision for the owner** (below) |
| `crates/noirapi-shell-php/src/settings.rs`, `ca_bundle` | the system's CA bundle (Linux paths, `/etc/ssl/cert.pem` included), else the shipped `php/cacert.pem`, for `curl.cainfo` and `openssl.cafile` | `/etc/ssl/cert.pem` is macOS's: it holds the system roots, but **not** roots added to the Keychain (a company's). **check** an https call with curl and with `file_get_contents`, and decide with the owner whether Keychain roots matter (then: export them at start, or curl's native CA option with a libcurl built against the Secure Transport / Apple SecTrust backend) |
| `crates/noirapi-shell-php/src/integrity.rs` | no share modes (Linux has none) | the same. A signed `.app` is checked by Gatekeeper at first launch only, so the shell's own check still matters |

Things that should carry over unchanged: `loopback.rs` (token cookie, `Host` check, the app's own port), the
`http://app.localhost/...` → loopback rebase for OAuth (`webview::on_loopback`), `free_path`, `data.rs`'s folders, the
PHP thread pool (its 16 MB stack is set explicitly, so macOS's 512 KB default for threads does not matter), OPcache's
file cache, `X-Noirapi-File`.

**https from PHP needs a CA bundle on every system** (found on Windows on 2026-11-29: php.net's build ships none, and
every curl call to an https server failed with error 60 in production while tests against an http dev server passed).
The shell sets it (`settings::ca_bundle`, `build/ca/cacert.pem`, `docs/windows-notes.md`). On the Mac, test the
app's real https calls (OAuth token, API) against an https server, not only an http dev server.

## What macOS will need

### Transport: loopback first

Tauri serves a custom scheme on macOS through `WKURLSchemeHandler`. WebKit there is the same engine family as
WebKitGTK, and custom schemes in `WKWebView` are known to keep no cookies. Start with the loopback transport the
non-Windows path already takes. **Check**, as on Linux: session and persistent cookies (and after a restart), `303`
after a POST, a multipart upload with a file, `fetch` with `FormData`, a download, a PDF in a document window
(WKWebView shows PDFs itself). Also **check** that App Transport Security lets the window load `http://127.0.0.1`
(IP addresses should be exempt; else `NSAllowsLocalNetworking` in `Info.plist`), and that a socket bound to
`127.0.0.1` only asks nothing of the firewall or of macOS 15's "local network" permission.

### PHP: a thread-safe `libphp.dylib`, compiled on the Mac

php.net has no macOS binaries, and Homebrew's PHP is NTS and linked to Homebrew's paths. Do what
`build/docker/php-linux.Dockerfile` and `php-linux-pick.sh` do, natively:

- the same pinned release (8.5.13, its SHA-256 from php.net), `--enable-zts --enable-embed=shared`, the same built-ins
  as the Linux build (copy its `./configure` line), the rest as shared extensions for `PHP_EXTENSIONS`;
- `MACOSX_DEPLOYMENT_TARGET` set (the macOS equivalent of the glibc base: the build runs on that version and newer);
- what macOS itself provides can be linked from the system (zlib, libxml2, libcurl, sqlite3, libiconv): nothing to
  bundle. The rest (OpenSSL, oniguruma, libzip, libpng/jpeg/freetype for `gd`, ICU for `intl`) bundled into
  `php/lib`. Homebrew's bottles target the build Mac's own macOS version, so either build those from pinned sources
  with the deployment target, or accept that minimum;
- the pick step: `otool -L` instead of `ldd`; `install_name_tool -id @rpath/<lib>` on each library and
  `-change <old> @loader_path/lib/<lib>` (or `@rpath`) on `libphp.dylib` and every extension, so nothing points at
  `/opt/homebrew` or `/usr/local`; strip;
- `opcache.jit` stays off (the shell does not turn it on): JIT under the hardened runtime would need the
  `allow-jit` entitlement.

Thread-safe is not enough on its own: a few things are shared by every thread on macOS that Windows keeps per thread
(`umask()`, `setlocale()`, OPcache's restart check, and `max_execution_time` with one timer for the process). See
[php-threads.md](php-threads.md#shared-state-to-fix-before-a-linux-or-macos-release) before calling the port done.

Architectures: Apple Silicon (`aarch64-apple-darwin`) first. Intel (`x86_64-apple-darwin`) or a universal build
(`lipo` of every library) only if the owner wants it.

### Signing, notarization and the integrity list

- Every native file in the `.app` must be signed (ad-hoc at least on Apple Silicon); a build for other Macs needs a
  Developer ID certificate, the hardened runtime and notarization, else Gatekeeper refuses it.
- **Signing changes the files**: `codesign` writes the signature into each Mach-O. The integrity list must therefore
  hash `libphp.dylib`, the extensions, `php/lib/*` and `libnoirapi.dylib` **after** they are signed, and the final
  signing of the app must not sign them again (no `--deep`; signing the bundle only, or the same signature kept).
  After the last signing step, check the installed app's files against `build/integrity` (start it: a mismatch stops
  the launch with "files have been changed or damaged").
- Under the hardened runtime, `dlopen` accepts only libraries signed by the same team, unless the app has the
  `com.apple.security.cs.disable-library-validation` entitlement. Sign everything with the same identity.
- Apple prefers nested code in `Contents/Frameworks`, not `Contents/Resources` (where Tauri's `bundle.resources` and
  so the shell's `resource_dir()` put `php/` and the bridge). **Check** whether notarization accepts signed dylibs in
  `Resources/`; if not, the shell needs a macOS path for them (Tauri's `bundle.macOS.frameworks`, and `embed.rs`
  looking there).

### The window

- Tauri 2 gives a macOS app a default menu when it sets none. **Check** that Cmd+C/V/X/A work in text fields and
  Cmd+Q/Cmd+W do what the owner wants: without an Edit menu, `WKWebView` gets no copy/paste shortcuts.
- Closing the last window: a Mac app usually stays running; for these apps quitting is likely right (ask).
- `data/ui-theme` and the page colours work as on the other systems; **check** the window's own appearance
  (dark/light title bar) follows it.
- Files dragged from Finder should reach the page as HTML5 drop events, as on Windows: **check**.

### Packaging

`cargo tauri build --bundles app,dmg`. The data folder is Tauri's `app_local_data_dir()`, `~/Library/Application
Support/<identifier>/`. An app's `tauri.conf.json` icons need `icons/icon.icns` (`cargo tauri icon` makes it). The
identifier must not end in `.app`.

## The build script

There is no Docker for macOS, so the build runs natively on the Mac. `build/scripts/build-linux.sh` is the model for a
`build/scripts/build-macos.sh`:

1. `app.phar` by `build.sh`'s staging (`STAGE_ONLY=1`): it runs in Docker (`stage.Dockerfile`, a Linux PHP for
   Composer and the phar), which Docker Desktop on the Mac can run as it is; or a native staging if that is simpler;
2. `build/php-macos`: the PHP build and pick above (pinned, checked, cached between builds);
3. icons from `assets/icon-source.png` when the app has none;
4. `libnoirapi.dylib` against that PHP; sign the native files; then the integrity list with the macOS names
   (`php-macos/` → `php/`);
5. `cargo tauri build --bundles app,dmg` with a JSON merge patch over the app's `tauri.conf.json`: the Windows resources
   set to `null`, the macOS ones added (as `build-linux.sh` does), the publisher and copyright, `bundle.macOS`
   (minimum system version, signing identity, entitlements);
6. sign and notarize (when there is an identity), and check the result against the integrity list.

Keep the conventions: the app's repo is a sibling of this one; `desktop.conf` drives it (`PHP_EXTENSIONS`, `BIN_NAME`,
`PUBLISHER`); `APP_BUILD_*` variables reach the app's crate; `UNSEALED=1` for a dev build; nothing of an app is
written into this repo.

## Checks before calling it done

`build/scripts/gate.sh` runs in Docker for Linux and Windows. On the Mac add the same natively: `cargo fmt --check`,
`cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (the `noirapi-shell-php` tests need
`PHP_CONFIG` pointing at the macOS build), and keep the Linux and Windows gate green. Then, with `examples/hello` and a
real app: install from the `.dmg`, start, the integrity line in `logs/php.log` (in the data folder), cookies and
sign-in, uploads, a download shown in Finder, a PDF window, an upgrade over an existing data folder, a second app
side by side, and a tampered `app.phar` refused.

Write each finding into `docs/macos-notes.md`, as [linux-notes.md](linux-notes.md) does: what was seen, measured
where, and what in the code it is the reason for.

## Where to build and test (looked at on 2026-11-29)

Docker cannot run macOS: the Mac-native steps need a real Mac or a macOS VM on one. Apple's licence makes every
rented Mac a 24-hour minimum.

| Option | Price (late 2026, check before buying) | Fits |
| --- | --- | --- |
| GitHub-hosted runner `macos-15` / `macos-26` / `macos-latest` (arm64, 3 cores M1, 7 GB, 14 GB disk) | **free in a public repo**; ~$0.06–0.08/min in a private one | CI for this repo: a clean VM per job; no screen, slow to start, no nested VMs, everything rebuilt unless cached |
| Scaleway Mac mini M4 (16 GB, 256 GB) | €0.22/h (24 h minimum, ~€5.30/day) or €149/month, excl. VAT | a hands-on test (VNC + SSH), deleted afterwards; or a self-hosted runner |
| MacStadium Mac mini M4 | ~$149/month | a dedicated build Mac |
| AWS EC2 Mac (M4) | ~$1.23/h (us-east-1), 24 h minimum, ~$900/month | only inside an AWS setup |
| Buying a Mac mini (M4, 16 GB, 512 GB) | $799 (US, May 2026) | pays off against renting after ~6 months |

$149 buys ~1,900–2,400 GitHub macOS minutes, ~60–120 full builds (20–30 min each). The plan: GitHub's free runners
for this repo's macOS CI (`examples/hello`, `examples/probe`, their self-test); a rented Mac by the hour for the
hands-on test; a rented or bought Mac as a self-hosted runner if apps ship for macOS (no per-minute cost, no queue,
caches kept). A public repo's workflow logs and artifacts are public, and secrets (signing) are not given to runs
from forks.

## Decisions for the owner (ask before building on them)

- `secret.key`: a 0600 file as on Linux, or the Keychain (always there on a Mac, unlike libsecret on Linux).
- Apple Silicon only, or Intel / universal too; the minimum macOS version.
- A Developer ID and notarization now, or ad-hoc signed builds for testing first.
- Quit on closing the last window, or stay in the Dock.

## Rules for this repo

It is public. No names of the apps built on the shell, their companies, servers, accounts or local paths in files or
commit messages: use `MyApp`, `com.example.app`, `report.pdf`, `localhost:8080`. Work on a branch and open a pull
request against `master` (the default branch; never `main`); keep `master` buildable, as apps build from it.
