# Changelog

## 0.6.0 (2026-12-25)

Smaller archives, the app's PHP encrypted on request, and a security review.

- **`app.phar` leaves out what never runs.** The libraries' docs, tests and tool settings go by themselves (licences stay).
  `DROP_PACKAGES="…"` in `desktop.conf` leaves out whole packages the app never uses; the build stops if its code still leads to
  one, and names the candidates (`build/scripts/trim.php`). In two apps this took out about 30 % of the files.
- **`ENCRYPT_SOURCE=1` in `desktop.conf` encrypts the app's own PHP in `app.phar`**, with a key made anew for each build and
  compiled into `noirapi.dll`. A deterrent, not a lock: the key is in the installed app (SECURITY.md). Off by default. With
  it, OPcache keeps no compiled code on disk, so the first page after a start takes longer. A file encrypted for another
  build is an error, never printed. The ABI of `noirapi.dll` is 4.

A security review of the whole repository. No way in from outside was found; these close what one mistake elsewhere (a
script injected into a page, a bad release of a package) could have used.

- **No page can use Tauri's IPC.** On Windows the app's own pages count as local to Tauri, so `core:default`, meant for the
  loading page, was theirs too. `build.sh` now allows nothing. An app deletes `src-tauri/capabilities/`; one that
  really needs IPC lists its capabilities in `tauri.conf.json` (`app.security.capabilities`).
- **Builds see only the two repos.** The containers in which npm, Composer and crates' build scripts run had the folder
  with every project mounted, read-only, and the network. Now they get the shell's repo and the app's, with the app's
  `.git` read-only and its `app/config/*.neon` empty; Composer path repositories are added by name. They also run with few
  privileges.
- **What is fetched is pinned by its content**: GitHub actions, Docker images, and commitlint with all it brings, which the
  commit hook no longer downloads anew. A build says which versions it added to the app's `Cargo.lock`.
- **PHP always gets a service token** (`NOIRAPI_SHELL_TOKEN`), with or without services: code that compared a missing
  token with a missing header found them equal. On a web server there is none, so an app also refuses an empty one.
- **A header with letters other than ASCII is sent with `_` in their place**, and `php.log` says so. It was dropped
  without a word: an `attachment` with such a file name opened as a page of the app.
- **An update stops at 512 MB**: its signature is checked once all of it is in memory.
- **Links**: Windows opens them for the browser or mail program (`ShellExecuteEx`), not Explorer, whose command line an
  address could write switches and paths into; quotes and spaces go percent-encoded; a `data:` link opens no window; a path with a tab or line break is no path of the app
  (`X-Noirapi-Notify`'s `open`, `X-Noirapi-Sign-In-Return`); `remote_pages` takes `http` only for this PC.
- **`X-Noirapi-File` never sends the app's secret** (`data\secret.key`), whatever path PHP was talked into.
- **`php.log` shows of an address the names of its parameters, and the values only of short numbers** (a page, an id):
  the log goes along with questions to support, and held what people searched for and what signs them in. The long part
  of a sign-in link is cut too.
- **`app.phar` takes nothing of the PC it is built on along.** Compiled templates named the build's folder, with the
  user's name in it; `app/config/*.neon.example` is left out as the other configs are. A build is refused when a staged
  file names those folders or holds a private key or an API token (`build/scripts/staged-leaks.sh`).
- **Windows' crash reports go without the app's memory**, which holds its secret and its users' data.
- PHP starts with `zend.exception_ignore_args=1`, as php.ini-production does: exceptions in the logs no longer carry the
  arguments of the calls (`.setting("zend.exception_ignore_args=0")` brings them back), `register_argc_argv=0`,
  `expose_php=0`, `allow_url_include=0`. Static files and `X-Noirapi-File` are sent with `X-Content-Type-Options: nosniff`.
- The installer keeps WebView2's setup in a folder of its own while it runs it, not under a known name in `%TEMP%`.
- A release build ignores `OPENSSL_CONF`, `SSLKEYLOGFILE` and the like in its environment.
- Outside Windows the app's data folder is readable by its user only.
- The gate refuses code that can panic unseen (a release build ends at a panic) and builds `sapi.c` with strict warnings.

An app that takes this version deletes its `src-tauri/capabilities/` and refuses an empty service token; nothing else changes
for it.

## 0.5.0 (2026-12-23)

- **An app can update itself:** `.updates(endpoint, public_key)`. The shell looks for a newer version after the start and
  every 4 hours, downloads and checks it in the background, and the app's page decides when to install it
  (`GET /__noirapi/update`, the window event `noirapi:update`, `POST /__noirapi/update/install`). Only an installer
  signed with the app's key for that very version is taken. `UPDATE_KEY=<file>` makes `build.sh` sign the installer, in a
  container of its own without network. Off by default; Windows only so far (`tauri-plugin-updater`; README, "Updates").
- **An install that breaks off leaves the old version working.** The installer moved nothing out of the way and cleared
  `php\` first, so a locked file or a full disk left an app that refused to start. The old files are now kept until the
  new ones are there, and put back otherwise. An app with a copy of `hooks.nsh` of its own takes the change over.

## 0.4.0 (2026-12-23)

- **Notifications.** An app's PHP can show a Windows notification for work that ends while the user looks at another
  program: any answer, to the window or to a service, with
  `header('X-Noirapi-Notify: ' . http_build_query(['title' => …, 'body' => …, 'open' => '/a/page']))`. It is not shown
  while the app is in front. A click puts the window on top, on the page in `open`, unless the page it is on
  cancels the event `noirapi:open` (an edit not saved yet). Windows only so far.
  `Services::new` takes a third argument, what the shell does with PHP's answers to a service; an app that uses only
  `ShellConfig` changes nothing.
- **One running copy, for an app that wants it:** `.single_instance(true)`. Starting the app again brings its window
  back instead of opening a second copy on the same data, with its services and page timers running twice. It is per
  identifier, so a test build with its own runs beside the installed app, and a start while the app is still closing
  waits for it. Off by default; Windows only so far (`tauri-plugin-single-instance`).
- **A sealed build stops when the shell has uncommitted changes.** The builds copy the shell's working tree, so an app
  built while someone worked on the shell got unfinished code. `build.sh` names the changes and the commit that goes in;
  `ALLOW_DIRTY=1` builds anyway, and `UNSEALED=1` builds are not checked.
- **The loading page no longer asks the app for `/favicon.ico`.** On Windows it is on the app's own address since 0.3.0,
  so WebView2 looked for an icon there and `php.log` got a `GET /favicon.ico` line at every start, before the first
  page. The page now names an empty icon. An app with a loading page of its own adds `<link rel="icon" href="data:,">`
  to it.

## 0.3.0 (2026-12-23)

- **No white flash between the loading page and the app.** On Windows an app with a loading page of its own turned
  white for a moment before its first page. The loading page is now served on the app's own address
  (`http://app.localhost/__noirapi/loading/`), and WebView2 keeps it on screen until the first page has painted. A
  loading page that uses other files of `desktop/frontend/` must name them by relative path (`logo.svg`, not
  `/logo.svg`).
- **PHP 8.5.14**, a security release (from 8.5.13). Among its fixes: OPcache's restart and compilation with several
  threads, which is how the shell runs PHP, temporary files left behind by aborted requests, and memory errors in
  mbstring, DOM, mysqlnd and PDO.
- **Everything else is current too:** Rust 1.100.1, the Tauri CLI 2.13.1, cargo-xwin 0.25.0, every crate, Debian's base
  images, the CI's actions, and the CA bundle of 2026-12-03. The build images have new tags and are built on first use.
- **Tauri 2.13.1 and tao 0.38.0** (from 2.12.7 and 0.37.3). On Windows, tao's event loop could wait for ever for an event
  another thread was still sending, and a text field that opened the IME could end the app. An app's crate must pin the
  same versions (`tauri = "=2.13.1"`, `tauri-build = "=2.8.1"`), and Rust 1.92 is now the oldest that builds it.
- **A failed `composer install` fails the build.** `stage-app.sh` dropped its exit code while filtering its notices, and
  only looked for `vendor/autoload.php`, which is there when one of the app's Composer scripts fails afterwards.
- **An app's name may have a `&` in it.** "Smith & Co" became "Smith {{APP_NAME}} Co" on the loading page and in the
  staged config: the name was handed to `sed` as it is. It is now written as it is, and as HTML on the loading page.
- **A form with a file that cannot be read says so.** When a picked file was deleted or locked before the shell had
  copied it (Windows), the form's button did nothing. The file now leaves the input and the page gets a `change`, so the
  form answers as with no file chosen.
- **`php.log` has dates and a size limit.** Its lines start with the date and time (UTC), not the time alone, for an app
  left open for days. At 10 MB it starts over and what it held is kept in `logs\php.older.log`: a warning in a loop
  could fill the disk. The note about a run that ended without stopping PHP works across that.
- **A build's own `TAURI_CONFIG` no longer drops the installer's hooks.** One key under `bundle.windows.nsis` replaced all
  of the shell's installer settings, so that installer neither installed WebView2 nor cleared the old `php\`. The
  settings are now merged key by key, as Tauri does.
- **Closing the app always stops PHP or ends the process at once.** While a service was in a call to PHP, or PHP was
  still starting or warming up, closing the window went on to a normal exit with a PHP thread inside a request, which
  can leave a process with no window. The shell now waits for such a call too, up to 3 s, then ends the process; and
  no service starts once the app is closing.
- **The window no longer freezes when two of the app's windows open seconds apart.** Three seconds after a window opens
  a timer makes sure it is on screen. It asked the main thread about the window while it held a lock the main thread
  takes when a page has loaded or a document window opens; when the two met, both waited for good.
- **The file picked last is the one that is sent.** On Windows the shell copies a picked file into memory before it is
  sent. When someone picked a big file and then a small one, the big file's copy ended later and took the small one's
  place in the form, so the wrong file was uploaded; a form reset was undone the same way. A copy is now used only
  while the input still holds the file it was made of.
- **Signing in in the system browser.** An app's PHP answers with `X-Noirapi-Sign-In` (the authorization URL, with
  `state` and the PKCE challenge) and `X-Noirapi-Sign-In-Return` (a path of the app). The shell listens once on
  `127.0.0.1`, opens the URL in the system browser with `redirect_uri=http://127.0.0.1:<port>/cb`, refuses a
  callback with another `state`, shows "you can close this tab", and sends the window to the return path with
  `code`, `state` and `redirect_uri` (or `error`, e.g. `timeout` after 10 minutes). A newer sign-in replaces the one
  still waiting, which ends without an answer. The device code way needs nothing of the shell; the app chooses
  (`docs/desktop-sign-in.md`, which also says where the tokens are kept and how a server offers the device code
  safely).
- **Every app gets sodium.** The build adds PHP's `sodium` extension (libsodium: signatures, sealed boxes, password
  hashing) to whatever an app's `PHP_EXTENSIONS` lists (`build/scripts/extensions.sh`, read by `build.sh`,
  `build-linux.sh`, `build-macos.sh` and CI), so a signed licence or lease can be checked in any app on the shell.
  On Windows that is `php_sodium.dll` and `libsodium.dll`, both in the integrity list. CI no longer lists it, and the
  self-test fails a build without it.

## 0.2.0 (2026-12-01)

- **A big answer no longer has to fit in memory twice.** PHP's output was collected in `noirapi.dll` in a buffer
  that doubled as it grew, then copied whole into the shell, and a handed-over file was read whole into memory. Now
  PHP's output goes to the shell as it is written (`noirapi.dll`'s table is version 3); past 8 MB it continues in a
  file in `temp\`, deleted as soon as it is open, so nothing is left behind even if the app is killed. A handed-over
  file stays the open file it was checked from. On Linux the window gets such a body as it is read, so its size
  never has to fit in memory; WebView2 takes an answer's bytes in memory, so on Windows it is read once, where it
  used to be in memory two or three times. `Php::call` and services still get their bytes in `Response::body`.
- **No `putenv()` and no persistent connections in an app.** The app runs on several PHP threads of one process:
  `putenv()` changes the environment under every request at once (and races the GUI's threads on Linux and macOS),
  and a persistent connection outlives its request, so one stopped by `max_execution_time` mid-command leaves its
  reply for the thread's next request. `stage-app.sh` now runs `shared-state-check.php`, which fails the build on
  `putenv()`, `pfsockopen()`, `*_pconnect()`, `->pconnect()`, `PDO::ATTR_PERSISTENT` or `STREAM_CLIENT_PERSISTENT`
  in the app's own code (PHP's tokens, so comments and strings do not count) and lists them in `vendor/`. At run
  time those functions are disabled and `mysqli`, `pgsql` and `odbc` refuse persistent connections. An app that sets
  `disable_functions` itself keeps these names in its list. See `docs/php-threads.md`.
- **Two `Host` lines no longer give PHP another host than the one checked.** Linux's loopback gate checked the first
  `Host` line, and PHP's `$_SERVER['HTTP_HOST']` was the last. A request needs the start's token cookie anyway, so
  this was not open to a web page, but the gate and PHP disagreed. Two `Host` lines are now a 400, and PHP gets the
  first `Host` only on every platform.
- **`php.log` says when a request waited for a free PHP thread.** A request's line had only its own time. With all
  four threads on slow exports, a click waited half a minute and its line still said "12.0 ms". Now a wait of half a
  second or more is on the line: "…, waited 8.3 s for a free thread".
- **A file PHP hands over is sent as one version of it.** The shell took the size and the `ETag` from the path, then
  opened it again to read. A report written again in between (a second click, another window) got the old
  `Content-Length` with the new bytes, or a mix of the two. Now one handle gives the size, the tag and the bytes, and
  a file cut while it is read is a 503, never a short answer. The tag has the modification time to the nanosecond: a
  file rewritten in the same second with the same size kept its tag, so the window was told its old copy was still
  good. A 304 goes only to `GET` and `HEAD`, and `If-Range` sends a part only of the version the window already has
  (the whole new file otherwise), as PDF viewers expect.
- **When PHP ends the app itself, `php.log` says why.** PHP 8.5 ends the whole process with `_exit` when one request
  goes past its hard memory limit (twice `memory_limit`, so 1 GB at the default 512M) inside one call that grows a
  string, as `serialize()` of a big array does (arrays, objects and most string functions get the usual "Allowed
  memory size" fatal instead), or on a fatal error in an extension's request shutdown. It says why on
  stderr first, and a Windows app has no console: the window vanished and `php.log` just stopped. stderr now goes to
  `php.log` (`EmbedOptions::stderr_to_log`, on in an app; `noirapi.dll`'s table is version 2). And the next start's
  log begins with "the previous run ended without stopping PHP …" and that run's last line, whenever a run started
  PHP and then ended without "PHP stopped" or an "exit: …" note.
- **Linux: messages the window cannot show are GTK dialogs.** They went only to stderr, so an app started from the
  menu showed nothing at all. Now the exe starts itself again as a GTK dialog (`NOIRAPI_ALERT`) with the app's name
  as its title. The texts name WebKitGTK and the `apt` command that repairs it, not WebView2 and Windows' Settings.
  WebKitGTK used to end the app without a word when it could not start its processes; the shell now checks them
  before building the window and shows the "missing or damaged" dialog instead. The Linux CI shows both dialogs and
  breaks WebKitGTK's page process on purpose.
- **`php.log` tells how long a start took**: "startup: PHP up 0.8 s after launch", and the first page's line has its
  time too. On Linux a start of 20 s or more names the usual cause: a desktop portal that is installed but never
  answers holds every GTK 3 application about 25 s (D-Bus's default timeout), ours as any other. A plain
  `Gtk.Application` took 25.1 s against such a portal and 0.0 s without. GitHub's Ubuntu runner has one.
  `docs/linux-notes.md` ("A start that takes 25 s") says what to check; the fix is the machine's.
- **A slow machine's window no longer stays on the loading page.** PHP starts on its own thread while the main
  thread builds the window. Once PHP was ready, the shell waited at most 3 s, then sent the window to the app's first
  page. A window not built by then was sent nowhere and stayed on "Starting…" for good: a GitHub Linux runner without a
  GPU built it later than that. The first fix waited up to 20 s, which only moved the race to slower machines. Now
  neither side waits with a timeout: whichever comes second, PHP or the window, opens the first page (`FIRST_PAGE`),
  so a window built a minute late still gets it. Error messages for the window take the same path. `php.log` notes the
  step ("window: to the app's first page …"), never the URL, which carries the start's token on Linux.
- **Linux CI** (`.github/workflows/linux.yml`, Ubuntu 24.04, GitHub's standard runners). It builds `examples/hello`'s
  `.deb` with `build-linux.sh` (the build images kept in GitHub's cache), installs it with apt as a user would, and
  runs it on Xvfb with a window manager. The self-test runs in the real window over two starts, as on macOS. A
  stand-in `xdg-open` shows that the web page reached the browser. Then `.github/scripts/linux-guard-tests.sh` checks
  `guard.rs`: each way in is first shown to work on the runner with WebKitGTK or GTK on their own, then must fail
  against the app. Run against master's build, the same script fails 13 of its 21 checks.
- **Release builds keep DevTools closed.** `--remote-debugging-port` opened DevTools in an installed app, and anything
  on the PC could then drive the signed-in window through that port. The switch reaches WebView2 from the environment
  (`WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS`) or from its policies in the registry. A release build now has three layers
  (`noirapi-shell`'s `guard.rs`):
  - It removes every `WEBVIEW2_*` variable from its process before the web view starts, and on Linux WebKitGTK's
    `WEBKIT_INSPECTOR_*` and GTK's `GTK_DEBUG`. `php.log` names the ones it removed ("webview: a release build
    ignores …").
  - It refuses to start, with a message naming the key, when a WebView2 policy under
    `Software\Policies\Microsoft\Edge\WebView2` (HKLM or HKCU) sets `AdditionalBrowserArguments`,
    `BrowserExecutableFolder` or `UserDataFolder` for its exe, its identifier or every app (`*`).
  - It ends at once, noting "exit: a debugging port opened" in `php.log`, if a debugging port opens anyway: a TCP
    port that WebView2's browser process (`msedgewebview2.exe`, a child of the app) listens on. Chromium's
    `DevToolsActivePort` file was no signal, because WebView2 157 did not write it. A debug build only notes the port.
  - Linux: GTK's inspector no longer opens with `Ctrl+Shift+D` or `Ctrl+Shift+I`. The user's own GTK setting
    (`org.gtk.Settings.Debug enable-inspector-keybinding`) turned those keys on in the file picker, and the inspector
    can switch the web view's developer extras back on. `WEBKIT_INSPECTOR_HTTP_SERVER` served the window to any
    browser as an inspectable target, developer extras off or not. `docs/linux-notes.md` has the checks, before and
    after, on Debian 12.
  - Linux: the variables that load code into the app or WebKit's processes go too: `LD_PRELOAD`, `LD_AUDIT`,
    `LD_LIBRARY_PATH`, `GTK_MODULES`, GTK's and GIO's module paths, gdk-pixbuf's and GStreamer's plugins, and
    `WEBKIT_EXEC_PATH`. A preloaded library has already run in the app by `main()`, but no longer reaches the page's
    process. A release build also ends when its memory holds code from outside the system's folders and its own
    (`/proc/self/maps`, every second). That catches modules named in the user's GTK `settings.ini`, which GTK loads at
    start whatever the environment says, and a preloaded library that does not hide.

  Debug builds keep every switch, and `NOIRAPI_DEVTOOLS_PORT` still opens DevTools there. So a live DevTools check
  of an app now needs a debug build of it. The Windows CI checks it in real windows. In the debug build, the app's own
  port must be seen by the same watch. In the release build, the variable must leave the port closed with the app
  running, and the policy must stop the start at its message box, before PHP. Whether the variable works at all
  depends on the WebView2: the CI runner's 157 ignored it next to the app's own arguments, another PC's did not. The same CI's self-test
  step no longer fails when it reads `selftest.log` while PHP holds its write lock.
- **Release builds keep Tracy in production mode.** The shell sets `NOIRAPI_RELEASE=1` for PHP in release builds,
  before the app's own variables, so an app cannot switch it off. noirapi then keeps dev mode off whatever the app's
  config says. Every request in the window comes from `127.0.0.1`, so a `dev_ips` entry or `dev: true` left in a
  shipped config would otherwise show the user Tracy's bar and full error pages. Errors still go to `logs\` with full
  detail. Debug builds set nothing, so Tracy works there as in development. This needs a noirapi with
  `NOIRAPI_RELEASE` support; older versions ignore the variable. The CI checks it in a real window: the macOS
  release build must see it, the Windows debug build must not.
- **macOS: one OpenSSL in the bundle.** PHP's `openssl` extension was built against OpenSSL 3, while Homebrew's curl
  (with libssh2 and libngtcp2) uses OpenSSL 4. So the app carried both majors. PHP is now built against
  `openssl@4` too: PHP 8.5.13 supports OpenSSL 4.0 and 4.1, per its NEWS. `build-macos.sh` fails if more than one
  `libssl` major ends up in `php/lib`.

- **A deploy of only app.phar runs the new app.** OPcache's file cache (`temp\opcache`) was emptied only with a new
  build id, which is compiled into the exe. So after `dev-deploy.sh` (or any copy of just app.phar), the app ran the
  previous app.phar's compiled code, because OPcache does not check timestamps. Now the cache records the size and
  modification time of the app.phar it compiled (`.app-stamp`), and empties itself at launch when they differ.
  `php.log` then notes "OPcache: the app changed since its code was compiled". The rest of `temp\` stays.
  `DataDir::refresh_opcache`, tested with real PHP (a stale cache is dropped at start).

- **Closing the main window ends the app.** A document window (a PDF behind a `target=_blank` link) still open, perhaps
  behind other windows, kept the process running after the main window had gone: Tauri ends an app only once every
  window is closed. Now the document windows close with the main window, and `php.log` notes "exit: the main window
  closed". A deploy script that calls .NET's `CloseMainWindow()` should call it again while the process lives: with
  a document window open, .NET picks that window, the topmost, and not the main one. The Windows CI checks it
  (`.github/scripts/close-tests.ps1`): seven closes (idle, a request running, starting, a document open, through
  `CloseMainWindow`, a document closed first, after 3 minutes idle) must each end the process with PHP stopped. When
  one does not, the report shows the process's windows and thread stacks. Without the fix the "document open" close
  failed.

- **macOS: the real window is tested.** The macOS CI runs a self-test in the app's own window over two starts:
  - uploads, a POST with a 303, files from PHP whole and in a Range;
  - an attachment saved to `~/Downloads`, a web link handed to the browser;
  - cookies, localStorage and SQLite across a restart;
  - https from PHP, and all 17 extensions at work.

  All pass. Two fixes came out of it:
  - web links and "show download" now use `open` and `open -R` on macOS (they called Linux's `xdg-open`);
  - PHP for macOS is now linked with a two-level namespace. With PHP's default flat namespace, `openssl.so` called
    Apple's BoringSSL, which WebKit loads, and the first https call crashed the app.
- **Services: an app's own threads that call its PHP** (`ShellConfig::service`, `noirapi-shell-php`'s `service`
  module), e.g. an app's built-in connector to a desktop program, connected while the app runs. Each starts once PHP
  is up. `Service::call` runs a request in the app's PHP with `X-Noirapi-Shell` set to a per-launch token, which PHP
  also gets as `getenv('NOIRAPI_SHELL_TOKEN')`. The window can never send that header: `Php::submit` drops it under
  any spelling. Successful calls stay out of `php.log`. `Service::wait` wakes at once on exit, the shell waits up to 2 s
  for the services and then stops PHP, and calls after the stop answer 503. Tested with real PHP: the token reaches
  PHP, a forged header from the window does not, and the stop wakes a waiting service.
- **https from PHP works on Windows.** php.net's PHP for Windows ships no CA bundle and its curl does not read Windows'
  certificate store, so every curl call to an https server failed (error 60), e.g. an app's OAuth token request in
  production; tests used an http dev server. Every build now ships `php/cacert.pem` (`build/ca/`: Mozilla's roots
  from curl.se, 2026-11-05, pinned by SHA-256; `build/ca/update.sh <date>` updates it), covered by the integrity list.
  The shell sets `curl.cainfo` to it on Windows (PHP's own streams keep Windows' store), and on Linux (and macOS)
  `curl.cainfo` and `openssl.cafile` to the system's bundle, else the shipped one (`settings::ca_bundle`). Checked on
  Windows through the embedded PHP: 6/6 https calls with it, 0/6 without. An app's own `ShellConfig::setting` still wins.
- **Installer: no more installs into the temp folder by mistake.** Tauri's installer reuses the folder of the last
  install of the same `productName` unless `/D=` is given; after a scripted test install into `%TEMP%`, a plain
  (also silent) install went there too. The hooks (`NOIRAPI_INSTALL_DIR`) now install in `%LOCALAPPDATA%\<productName>`
  when the remembered folder is inside the temp folder and no `/D=` was given. Checked on Windows with a test
  installer: remembered temp folder, `/D=` the same or another, another remembered folder, none, `Temp2`, upper case.
- **Notes: why a thread-safe PHP** (`docs/php-threads.md`: ZTS against NTS, fibers and worker processes) and **a
  guide for the macOS port** (`docs/macos-port.md`: the per-system code, PHP as `libphp.dylib`, signing and the
  integrity list, the build script, open decisions). Found while writing it: `embed.rs`'s `dlopen` flags are Linux's
  values (`RTLD_GLOBAL = 0x100`), which mean something else on macOS.
- **`DEB_PACKAGE` in desktop.conf** (Linux): the .deb's package name, e.g. `myapp`. Tauri always names it
  kebab-case of `productName` ("MyApp" -> `my-app`) with no setting for it, and `productName` must stay
  (install folder, menu entry, the Windows installer), so `build-linux.sh` rewrites the finished package's control file.
  `dist/` keeps only the newest .deb.
- **Linux: the app's pages over loopback HTTP with a token** (`loopback.rs`). WebKitGTK keeps no cookies on a custom
  scheme, follows no redirect from it and crashes on an upload's body there, so on Linux the window reaches PHP over
  `http://127.0.0.1:<the app's port>`, guarded by a token made at each start (an `HttpOnly` cookie set by the first
  page; 403 without it, 421 for another `Host`). Checked in WSLg: cookies (kept across a restart), redirects, uploads,
  a PDF and a download work. Windows is unchanged. Also for Linux: extensions as `<name>.so`, `SERVER_PORT` from the
  port, downloads in the XDG folder (else `~/Downloads`, `~/Documents`) shown in the file manager, the loading page's
  "painted" signal on `app://`. `docs/linux-notes.md`.
- **PHP for Linux, compiled from php.net's source** (`build/docker/php-linux.Dockerfile`, php.net publishes no Linux
  binaries): 8.5.13 thread-safe, embed `libphp.so`, the same built-ins as Windows, optional extensions as `<name>.so`;
  `php-linux-pick.sh` bundles an app's extensions and every library they load into `php/lib` (rpath `$ORIGIN`). The
  shell preloads `php/libphp.so` as it does `php8ts.dll`. Still to do for a Linux release: a Linux path in `build.sh`
  (.deb/AppImage), message boxes.
- **Downloads in Documents, and Explorer on the file.** `ShellConfig::download_folder(DownloadFolder::Documents)` saves
  downloads in the user's Documents (the known folder, so a redirected or OneDrive one), with " (2)", " (3)"… when
  the name is taken; the default stays Downloads. Explorer now opens the download's folder with it selected: with a
  space in the path, Rust quoted the whole `/select,…` argument and Explorer opened Documents instead.
- **PDFs in document windows.** A `target=_blank` link to the app's own page opened a window that WebView2 loaded
  itself, around the scheme handler: with a web server on port 80 a PDF link showed nginx's "404 Not Found". The
  shell now refuses WebView2's new window and opens the document window itself, after the click's event has returned;
  it loads its page through the scheme like the main window (same environment and profile, so still signed in).
- **One build at a time.** `build.sh` holds a lock on the shared target volume for the whole container step: two apps
  built at once deleted each other's `bundle/` while makensis ran ("failed to bundle project: No such file or
  directory") and could copy the other app's exe or installer. A second build says it is waiting, then runs.
- **`ShellConfig::title`.** The windows' title (title bar, taskbar) can be the app's own name instead of the
  installer's `productName`, which is also the install folder: a side-by-side test install "Acme (test)" still says
  "Acme". Document windows start with it, then take their document's title.
- **`data\secret.key` under DPAPI.** The per-install key is kept encrypted for the current Windows user
  (`dpapi:<hex>`): a copied data folder is no use on another account or PC. A plain key from an earlier version is
  encrypted in place on the first start. A key that cannot be read is set aside (`secret.key.unreadable-<time>`),
  never overwritten; the file is replaced whole (written beside it, then renamed).
- **`ShellConfig::remote_pages(origin, paths)`.** Chosen pages of the app's hosted service (its sign-in) stay in the
  window; the rest of that origin, and new windows for them, open in the PC's browser.
- **`APP_BUILD_*` at build time.** `build.sh` passes every `APP_BUILD_*` variable into the build, where the app's crate
  reads it with `option_env!()` (e.g. a test build pointed at a development server).
- **Only the app in its window.** A page's speculation rules (prefetch on hover) are taken out, in every window and
  in debug builds too, and the `Speculation-Rules` header is left out of PHP's responses: WebView2 sent their prefetch to
  the network instead of the app's scheme, where a server on the PC answered. With a web server on port 80
  (here a local nginx), the logo's link to `/` showed "Welcome to nginx!" in the window. The README no longer suggests such rules.
- **Install folders with `(`, `)`, `&` and the like.** The path settings PHP starts with (`extension_dir`, `upload_tmp_dir`,
  `sys_temp_dir`, `opcache.file_cache`) are quoted: PHP's INI parser read those characters in an unquoted value as an
  expression, so an app named e.g. "Acme (Beta)" (its install folder), or a Windows user name with such a character,
  got no extensions at all and failed on its first database call.
- **`NOIRAPI_LAUNCH_ID`.** `getenv()` answers a random id made at each start of the shell, so an app can tell that it
  was started again since a session began: noirapi's `LaunchLock` uses it to ask for the password again after a restart,
  when the app asks for that.
- **Microsoft Edge WebView2 at install.** The installer hooks look for WebView2 at every install and update and, when
  it is missing, download Microsoft's setup with Windows' own downloader (HTTPS) and run it for the current user;
  Retry or Cancel when that fails. Tauri's own step is off: from a Linux build its download (Debian's NSISdl) cannot
  use HTTPS, and it took a leftover version `0.0.0.0` for installed.
- **WebView2 at launch.** A message box instead of a silent exit when WebView2 is missing (OK opens Microsoft's setup),
  when the window cannot be built with it, or when the window has not loaded or painted a page within 20 s.
- **Two installs at once.** Each install has its own OPcache (`opcache.cache_id` from its folders): a second one
  running at the same time (another app on the shell, another copy) died at start with "Opcode handlers are unusable
  due to ASLR". Should a cache still not fit, `opcache.file_cache_fallback` uses the file cache instead.
- **Faster starts.** OPcache's file cache (`temp\opcache`, emptied with `temp\` for a new build): every launch after
  the first loads the compiled code instead of compiling it.
- **Faster requests.** `app.phar` has no phar signature any more and PHP runs with `phar.require_hash=0`: PHP checked
  the signature by hashing the whole archive on every request (~27 ms for 30 MB, ~1.2 ms without). The launch check
  of the file's SHA-256 (`ShellConfig::sealed`) covers it.
- **One installer config.** `build/scripts/tauri-config.php` gives every app the installer settings (per-user install,
  the hooks, the WebView2 step); an app's `tauri.conf.json` keeps only its own details and may override any of them.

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
