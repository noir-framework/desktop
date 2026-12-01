# Notes from Linux

What running the shell on Linux turned up, measured on 2026-11-28 in WSL2 (WSLg, Debian 13's WebKitGTK 2.54.3,
Debian's PHP 8.4 `libphp`, run in the `noirapi-desktop-tauri` image with `/tmp/.X11-unix` and `/mnt/wslg` mounted). A
throwaway app on the shell walked itself through cookies, forms, uploads, redirects, a download and a PDF and logged
each result to `php.log`. Each finding is the reason for something in the code.

## The custom scheme cannot carry a web app on WebKitGTK

With the app's pages on `app://localhost` (the custom scheme, as on Windows):

- **No cookies.** Neither PHP's `Set-Cookie` nor `document.cookie` from a script is kept: the next request has none,
  and `document.cookie` reads back empty. A sign-in cannot stick.
- **No redirects.** A `303` from PHP after a POST shows its empty body; `Location` is ignored.
- **A crash on uploads.** A request body that holds a file (a multipart form with a file, or `fetch` with a
  `FormData` holding a `File`) crashes the app: SIGSEGV in `webkit_uri_scheme_request_get_http_body` (gdb backtrace),
  inside WebKitGTK. Text bodies (url-encoded forms, JSON) arrive intact; the same file sent as bytes
  (`Uint8Array`) arrives as a normal `$_FILES` upload.

So on Linux the window talks plain HTTP to the shell on `127.0.0.1` (`crates/noirapi-shell/src/loopback.rs`): the
app's port (from its identifier, so the origin and its localStorage stay the same between starts; any free port if it
is taken), a token made at each start and set as an `HttpOnly`, `SameSite=Lax` cookie by the window's first page
(`/__noirapi/enter`), 403 without it, 421 for another `Host`. `SameSite=Strict` did not work: the first navigation
comes from the loading page (`tauri://localhost`, another site), and a Strict cookie set on it is not sent on its
redirect, so the window itself got 403.

Over loopback everything above works: session and persistent cookies (the persistent one and localStorage survive a
restart), `303` after POST, multipart forms with files, `fetch` with `FormData`, and a PDF in the window.

## What else differs

- **WebKitGTK 2.54 has a PDF viewer** (pdf.js: zoom, print, save): a PDF opens in the window as with WebView2. Older
  WebKitGTK versions (older distros) may not have it.
- **Where the app's files are.** Tauri's resource dir for a release build is `/usr/lib/<productName>/`, where a .deb
  installs them, not the exe's folder: the spike's files had to be mounted there.
- **Debian's `libphp` has no `phar`** (Debian builds it as `phar.so`), and it is NTS, so one request thread. php.net
  publishes no Linux binaries (only the source, with its SHA-256; the official builds are Windows'), so
  `build/docker/php-linux.Dockerfile` compiles the pinned release: ZTS, embed SAPI as `libphp.so` (soname
  `libphp.so`), the same built-ins as Windows' `php8ts.dll`, the rest as `<name>.so` for an app's `EXTENSIONS`.
  `php-linux-pick.sh` copies `libphp.so`, those extensions and every library they load except the C runtime (found
  with `ldd`) into `php/`, `php/ext/`, `php/lib/`, stripped, with rpaths into `php/lib` (`$ORIGIN`): nothing comes
  from the distribution. The shell preloads `php/libphp.so` by its full path, so the bridge's `libphp.so` is that one
  (glibc matches a loaded library by its soname). `crates/noirapi-php` compiles against that build's headers
  (`PHP_CONFIG=/opt/php/bin/php-config`). Checked in WSLg: PHP 8.5.13 ZTS, 4 request threads, `app.phar` without a
  separate `phar.so`, everything below still working. Sizes: `libphp.so` 13 MB; with `intl` (ICU) the `php/` folder
  is ~60 MB, ~20 MB without it.
- **Downloads.** wry saves to `dirs::download_dir()`, the desktop's XDG folder (`~/.config/user-dirs.dirs`); without
  one it fell back to the current directory, the read-only install folder, and the download was lost. The shell picks
  the folder itself on Linux (the XDG one, else `~/Downloads` or `~/Documents`, made if missing) and shows the file
  with the desktop's file manager (D-Bus `org.freedesktop.FileManager1.ShowItems`, else `xdg-open` on its folder).
- **WebKitGTK 2.50 (Debian 12) has the PDF viewer too**: a real app's PDF (sent by the shell from
  `X-Noirapi-File`) opened in a document window with zoom, print and save.
- **The installed files are checked on Linux too** (`ShellConfig::sealed`): 52 files in ~110 ms. Linux has no share
  modes, so nothing holds them shut while the app runs; a .deb's files are root's anyway.
- **`secret.key`** is a plain file with mode 0600 on Linux (no DPAPI). The user decided against the desktop keyring
  (libsecret: not always running, not in WSL) on 2026-11-28.
- **Extensions apps need on Linux that Windows lacks:** `posix` is built into our PHP (noirapi calls
  `posix_isatty()`); `gmp` and `soap` exist as extensions. Staging turns Composer's platform check off, so an
  extension in `composer.json` that no code calls is not needed at runtime.
- **Message boxes** (`alert.rs`) only go to stderr on Linux so far: a desktop user sees none of them.
- **CA certificates for https.** The shell's `libssl` and `libcurl` come from Debian 12 (`php/lib`) and look for
  certificates where Debian keeps them; Fedora/RHEL, openSUSE and others keep them elsewhere. So the shell sets
  `curl.cainfo` and `openssl.cafile` to the system's bundle, the first that exists of `/etc/ssl/certs/ca-certificates.crt`
  (Debian, Ubuntu, Arch), `/etc/pki/tls/certs/ca-bundle.crt` (Fedora, RHEL), `/etc/ssl/ca-bundle.pem` (openSUSE),
  `/etc/ssl/cert.pem` (macOS, Alpine), else `php/cacert.pem`, which every build ships (`build/ca/`,
  `settings::ca_bundle`). The system's comes first: the distribution keeps it current, with roots an administrator
  added. Not yet checked with an https call on another distribution (the Linux tests signed in against an http
  development server).
- WebKitGTK under WSLg drew the loading page, the app and the PDF viewer without `WEBKIT_DISABLE_DMABUF_RENDERER`.

## The app's Windows address on Linux

An app may name its own pages by the Windows address, `http://app.localhost/...`: an app may send
`redirect_uri=http://app.localhost/remote/callback` to its hosted sign-in, registered once for both systems. On Linux
nothing serves `app.localhost` (it would reach whatever listens on port 80), so the shell sends a navigation or a new
window to `http://app.localhost/<path>` to the same path on the loopback origin (`webview::on_loopback`). The app and
its OAuth client need no Linux variant: the sign-in's round trip came back to PHP and nothing reached nginx.

## Building a .deb

`build/scripts/build-linux.sh <app desktop dir>`, in Docker, compiled on Debian 12 (`tauri-linux.Dockerfile`,
glibc 2.36; PHP from `php-linux.Dockerfile`, also Debian 12):

1. `app.phar` by `build.sh`'s own staging (`STAGE_ONLY=1`: the app's `PRE_STAGE`, Composer, prebuild);
2. `build/php-linux`: `libphp.so`, `PHP_EXTENSIONS` and their libraries;
3. the app's icons from `assets/icon-source.png` when it has none (they are generated, not committed);
4. `libnoirapi.so` against that PHP, the integrity list with Linux names (`php-linux/` → `php/`);
5. `cargo tauri build --bundles deb` with a JSON merge patch over `tauri.conf.json`: the Windows resources set to
   `null` (removed), the Linux ones added, the publisher and copyright. The .deb puts the exe in `/usr/bin`, the files
   in `/usr/lib/<productName>/`, a menu entry and icons; it depends on `libwebkit2gtk-4.1-0` and `libgtk-3-0`.

Tauri names the package kebab-case of `productName` ("MyApp" → `my-app`) and has no setting for it
(tauri-bundler 2.10.6, `debian.rs`: `heck::AsKebabCase(settings.product_name())`; `DebConfig` has no name field).
`productName` must stay (the install folder the exe looks in, the menu entry, the Windows installer), so an app sets
`DEB_PACKAGE=<name>` in `desktop.conf` and the finished package's control file is rewritten (`dpkg-deb -R`, then
`--root-owner-group -Zxz -b`). `dist/` keeps only the newest .deb. Unlike `build.sh`, `build-linux.sh` does not copy
the resolved `Cargo.lock` back into the app.

Two packages that own the same `/usr/bin/<exe>` cannot both be installed: renaming a package that is already
installed somewhere means removing the old one first (`apt remove <old>`), or `Replaces`/`Conflicts` in the control
file once a package has really shipped.

## Tested with a real app (2026-11-28)

A real app on the shell, with a hosted sign-in (remote pages, OAuth) and uploads, built as above against its
development server, installed with `apt` in clean `debian:12` containers and run through WSLg:

- install (45 MB .deb, 36 MB once repacked with xz), start, integrity 52 files in ~0.1 s, PHP 8.5 with 4 threads;
- the hosted sign-in in the window: login, the approval page, the OAuth callback back on loopback, token and profile,
  the app's single-page admin;
- records created in the local SQLite; a PDF uploaded through the GTK file picker (201 in 31 ms, stored under
  `data/storage/`); the PDF in a document window;
- an upgrade in place on the same data folder: the new build applied the app's new migrations at its first start,
  the data was kept, the app's new triggers fired on an edit; still signed in;
- the package renamed with `DEB_PACKAGE` (installed after removing the old name).

Not tested: other distros, a real desktop session.

## Running a Linux build in WSL2

The window shows on the Windows desktop through WSLg. From the build image, as the WSL user, with the shared PC's
limits and a `test-` name (CONTRIBUTING.md, "Heavy runs"; `source build/scripts/limits.sh` and `capped_run <suite>`
do the same):

```sh
docker run --rm --name "test-noirapi-desktop-linux-run-$(date +%H%M)" \
    --cpus=4 --cpuset-cpus=0-3 --memory=4g --memory-swap=4g \
    --device-read-bps /dev/sdd:100mb --device-write-bps /dev/sdd:100mb \
    --user "$(id -u):$(id -g)" \
    -v <out>:"/usr/lib/<productName>":ro -v <home>:/home/app -e HOME=/home/app \
    -v /tmp/.X11-unix:/tmp/.X11-unix -v /mnt/wslg:/mnt/wslg -e DISPLAY=:0 -e WAYLAND_DISPLAY=wayland-0 \
    -e XDG_RUNTIME_DIR=/mnt/wslg/runtime-dir noirapi-desktop-tauri:2.12.6-embed "/usr/lib/<productName>/<bin>"
```

`GDK_BACKEND=x11` makes the window an X11 one, which `xdotool` and ImageMagick's `import -window` can find and
capture. To test a package as a user gets it: a `debian:12` image with WebKitGTK, `xdotool`, ImageMagick and `curl`,
`apt-get install ./<app>.deb` as root, then the app as a user with the WSL user's id (`runuser -u`), and
`--network host` when the app signs in to a development server on WSL's `localhost`.

Driving WebKitGTK there (a release build has no inspector, see below; `php.log` and screenshots show what happened):

- a click is lost unless the pointer moves onto the target and rests there ~0.4 s before `mousedown`/`mouseup`;
- typing goes nowhere until the field is clicked;
- the GTK file picker is a window of its own ("Select Files"): `ctrl+l`, the full path, `Return`. A real desktop (GNOME, KDE; Wayland on real hardware) is still needed for the file manager, the keyring,
scaling and installing the package.

## Inspectors in a release build

Checked 2026-11-30 on Debian 12 (WebKitGTK 4.1, GTK 3) with a release build of `examples/hello`, before and after
`noirapi-shell`'s `guard.rs`:

| Way in | Before | Now |
|---|---|---|
| `WEBKIT_INSPECTOR_HTTP_SERVER=127.0.0.1:9223` | a "Remote inspector" page on that port, the window listed as an inspectable target, developer extras off or not | removed from the process: no port |
| `WEBKIT_INSPECTOR_SERVER` | the same, for WebKit's own inspector protocol | removed |
| `GTK_DEBUG=interactive` | GTK's inspector at start | removed |
| `gsettings set org.gtk.Settings.Debug enable-inspector-keybinding true`, then `Ctrl+Shift+D` or `Ctrl+Shift+I` | GTK's inspector, from the file picker ("Select Files"); the main window's keys did not reach GTK | `GtkWindow`'s `enable-debugging` handler does nothing |

GTK's inspector matters because it edits any object's properties: the web view's `enable-developer-extras` brings
back WebKit's "Inspect Element". `php.log` names the variables a release build removed ("webview: a release build
ignores …"). Debug builds keep all of them.

Code loaded into the app can do anything the app can. Checked the same way, with a test library that marks each
process it is loaded into:

| Way in | Before | Now |
|---|---|---|
| `LD_PRELOAD` | the app, WebKit's web and network processes, `dbus-launch` | the app only: the loader runs it before `main()`, so the variable leaves only WebKit's processes. The library is found in the app's memory, and the app ends |
| `GTK_MODULES` | the app and WebKit's web process | removed: nowhere |
| `gtk-modules=/path/lib.so` in `~/.config/gtk-3.0/settings.ini` | the app | GTK loads it, the app finds it, and it ends ("exit: code from outside the system's folders: …") |

The rest of the variables that load code (`guard::LOADS_CODE`: GTK's and GIO's module paths, gdk-pixbuf's and
GStreamer's plugins, `WEBKIT_EXEC_PATH`, `LD_AUDIT`, `LD_LIBRARY_PATH`) are removed too. The app's own libraries are
found by rpath, so `LD_LIBRARY_PATH` is not needed. The app looks at its memory map (`/proc/self/maps`) every second:
executable code from outside `/usr`, `/lib*`, `/opt` and the app's own folders ends a release build (a debug build
only notes it). A library preloaded before `main()` that hides itself from `/proc/self/maps` is not caught, and
neither is root (`/etc/ld.so.preload`). An AppImage build, run from `/tmp/.mount_*`, counts that folder as its own
through its exe's folder; check it there when it comes.

## Which distros a build runs on, and how to test them

glibc is backward compatible: a binary built against an older glibc runs on every newer one, never the other way
round. Tauri 2 also needs WebKitGTK 4.1 from the distribution (not bundled in a .deb or .rpm). So the oldest base a
build is compiled on decides where it runs (2026-11-28):

| Compiled on | glibc | Runs on |
|---|---|---|
| Debian 13 (the gate image) | 2.41 | Debian 13, Ubuntu 25.04+, Arch, current Fedora only |
| Debian 12 | 2.36 | Debian 12–13, Ubuntu 23.04+, Fedora, Arch, RHEL/Alma/Rocky 10 |
| Ubuntu 22.04 | 2.35 | the above and Ubuntu 22.04, Mint 21 |
| Debian 11 / Ubuntu 20.04 | 2.31 | cannot build: no WebKitGTK 4.1 |

RHEL/Alma/Rocky 9 (glibc 2.34) would need an even older base, and whether they have WebKitGTK 4.1 is unchecked.
Formats: .deb (Debian, Ubuntu, Mint, Pop!_OS), .rpm (Fedora, RHEL clones, openSUSE), AppImage (any distro, bundles
WebKitGTK, 80–100 MB, needs FUSE 2: `libfuse2` is not installed by default on Ubuntu 22.04+), Flatpak later. Arch: the
AppImage or an AUR `-bin` package that unpacks the .deb. An older distro has an older WebKitGTK (the PDF viewer may be
missing), so each app is checked on the oldest supported one.

The first Linux build is compiled on Debian 12 (a Debian 12 WSL can run it at once); Ubuntu 22.04
is the next base, for Ubuntu 22.04 and Mint 21 too. Testing without
those systems: a Docker matrix under WSLg (one official image per distro: install the package with its own tool, start
the app, run a self-test, screenshots) for every build, and a real desktop (Hyper-V Quick Create Ubuntu, or VirtualBox
with Ubuntu/Fedora ISOs) once before a release, for the file manager, keyring, Wayland and scaling.

## Messages the window cannot show

What Windows shows in its own message box (`alert.rs`: the web view missing or damaged, the window not built or not
drawn) is a GTK dialog on Linux, titled with the app's name, its text selectable so the `apt` command in it can be
copied. The exe starts itself again with `NOIRAPI_ALERT` (JSON: title, text, whether there is a Cancel button) and
waits: a message can come from any thread, at a moment when the app's own GTK is not usable. The text goes to stderr
as well; without a display the dialog process ends with 2 and only stderr has it.

WebKitGTK ends the whole app at once (`g_error`, a trap, exit 133) when it cannot start its page or network process,
so before building the window the shell checks that both are there and can run (`webview::WEBKIT_HELPER_DIRS`:
Debian/Ubuntu, Fedora/openSUSE, Arch; an unknown layout is left to WebKit). Checked 2026-11-30 with
`WebKitWebProcess` made unrunnable: before, the app died with "Unable to spawn a new child process"; now the
"WebKitGTK is missing or damaged" dialog names the file and the `apt install --reinstall` command, PHP never starts,
and the app ends after OK. The Linux CI does the same.

## A start that takes 25 s

`php.log` says how long after launch PHP was up ("startup: PHP up 25.3 s after launch"). About 25 s, every start, is
the machine's desktop portal, not the app: `xdg-desktop-portal` is installed (or registered on the session bus) but
never answers. Every GTK 3 application registers on the session bus as it starts (`g_application_register`) and asks
the portal for its "inhibit" interface, synchronously; with no answer it waits D-Bus's default timeout, 25 s. Checked
2026-11-30 with a plain Python `Gtk.Application`: 0.0 s normally, 25.1 s with a portal that never answers. Tauri then
asks the same portal for the colour scheme (up to 5 s) for the window. The fix is the machine's: repair or remove the
portal (`systemctl --user status xdg-desktop-portal`, `journalctl --user -u xdg-desktop-portal`); any other GTK app
there (gedit, Firefox) starts as late. Minimal desktops and WSL have shown it. Not done in the app: leaving the session
bus would also cut screen readers off (AT-SPI).

GitHub's Ubuntu runner has such a portal, so every start there takes about 30 s (the window more than PHP): the Linux
CI keeps it, as a slow-window start is what found the first-page race (`FIRST_PAGE`).

## The Linux CI

`.github/workflows/linux.yml` builds `examples/hello`'s `.deb` on GitHub's Ubuntu 24.04 runner, installs it with apt
and runs it on Xvfb with openbox: the self-test over two starts, then `.github/scripts/linux-guard-tests.sh`. Keys
sent with `xdotool` reach a GTK window reliably there; under WSLg they reached it only now and then, so run the guard
tests locally in a container with its own Xvfb and openbox, not on WSLg's display. A GTK file picker that has saved its
layout once can take Ctrl+Shift+D itself, so the keys' control is a plain GTK window (`gtk-probe.py plain`), and the
check on the app's picker presses Escape after it: the picker closing shows the keys arrived.

## Still to do for a Linux release

- The shared process state in [php-threads.md](php-threads.md#shared-state-to-fix-before-a-linux-or-macos-release):
  `umask()`, `setlocale()`, `opcache_reset()`, and `_exit` when PHP does not stop in time.
- An https call from PHP on each distribution of the test matrix (the CA bundle above).

- Compile on Ubuntu 22.04 (both images) for the widest reach; .rpm and AppImage from the same build.
- The Docker test matrix (Ubuntu 22.04/24.04, Debian 12/13, Fedora, Rocky 10, Arch): install, start, self-test.
- One check on a real desktop (Hyper-V or VirtualBox Ubuntu) before the first release: file manager, Wayland,
  scaling.
