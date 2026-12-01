# Why the shell runs a thread-safe PHP

The shell embeds PHP in its own process and serves the window's requests on a few PHP threads at once
(`EmbedOptions::threads`, default 4). That needs a **thread-safe (ZTS)** PHP. Why that build, and not the usual NTS
one with fibers or "green threads" (asked and settled on 2026-11-29):

## What the shell needs

A window sends several requests at once: the page, its CSS/JS/images, `fetch` calls, a long download or upload, a sync
with the app's server. Each one needs a whole PHP request of its own (`$_GET`, `$_SERVER`, the session, headers, the
output buffer), and they must not wait for each other: one slow request (a big PDF, a sync) must not freeze navigation
and assets.

## ZTS: one request state per thread

A ZTS build keeps PHP's globals per thread (TSRM), so each request thread runs a whole request of its own, as php-fpm's
worker processes do, inside one process. An NTS build has one set of globals per process, so one request at a time:
on an NTS `libphp` the shell falls back to a single request thread (`embed.rs`, `ffi::is_zts`), and every request
then waits for the one before it.

## Why not fibers

- A fiber (PHP 8.1) is a coroutine **inside one request**: all fibers share that request's globals, superglobals,
  headers and output. PHP cannot run two separate requests in two fibers.
- A fiber switches only at `Fiber::suspend()`. PDO/SQLite, `curl_exec`, `file_get_contents`, `sleep` block the
  whole thread.
- Concurrency from fibers needs an async runtime (Revolt, Amp, ReactPHP), non-blocking drivers and the app written as
  a long-running server (no state leaking between requests). noirapi and the apps on it are the classic
  shared-nothing model: a fresh start for every request. That would be a rewrite of the framework and the apps.
- Real green threads with hooked I/O exist only in Swoole: a third-party extension, not native on Windows, with its
  own programming model.

FrankenPHP, which also embeds PHP in another program, uses ZTS for the same reason.

## The alternative that does work: NTS in several processes

As php-fpm, or `php -S` with `PHP_CLI_SERVER_WORKERS`. Not chosen, because:

- Windows has no `fork` and no php-fpm: it would mean shipping `php-cgi.exe` and a FastCGI client in the shell.
- The launch check gets weaker: today the shell hashes the files and then loads them into its own process; with
  child processes it would hash files another program loads later, and ship a PHP binary anyone can run.
- More processes to start, watch and restart, each with its own memory (and OPcache), more for antivirus to look at.

## What ZTS costs

- A few percent of speed (since PHP 8, with the static TSRM cache): not noticeable for one user's desktop app.
- Every extension shipped must be thread-safe. The ones apps use (`pdo_sqlite`, `mbstring`, `curl`, `openssl`, `gd`,
  `zip`, `fileinfo`, `intl`) are.
- Process-wide state is shared by all threads: `setlocale()` and `putenv()` change it for every request at once, so
  apps avoid them (the shell answers `getenv()` itself). `chdir()` is safe: ZTS keeps a virtual working directory per
  thread.
- No distribution ships an embeddable ZTS `libphp` (Debian's is NTS, without `phar`), so on Linux the shell's PHP is
  compiled from php.net's source (`build/docker/php-linux.Dockerfile`). On Windows it is php.net's own thread-safe
  build (`php8ts.dll`). macOS will need a ZTS build of its own as well ([macos-port.md](macos-port.md)).

## Shared state to fix before a Linux or macOS release

Windows' ZTS PHP keeps more per thread than the others do. These were found on 2026-12-01 by comparing the shell with
oxphp, another server that embeds ZTS PHP; each was checked in PHP 8.5.13's source. None has a trigger in the apps
today (none calls these functions), so they wait for the ports. Each needs a fix, or a test that shows it cannot
happen, before a release on that system.

- **`umask()`.** Each thread remembers the process's mask the first time a request on it calls `umask()`, even only
  to read it (`ext/standard/file.c`, `BG(umask)`), and never forgets it: from then on every request that ends on that
  thread sets the whole process back to it (`basic_functions.c`, request shutdown). If another request had the mask
  at 0 at that moment, files are made 0666 and folders 0777 until the app restarts. Fix: after each request, restore
  the mask saved at startup and reset `BG(umask)` to -1 (in `sapi.c`'s `nsp_handle`).
- **`setlocale()`.** On Windows PHP gives each ZTS thread its own locale (`_configthreadlocale`, `main/main.c`);
  elsewhere `setlocale()` changes the locale of the process, and a request that changed it sets `LC_ALL` back to
  `"C"` as it ends, under the others. Number and date formatting of one request can change in the middle of another.
  Fix: a `uselocale()` locale per thread, with PHP's `setlocale()` replaced by one that changes only that.
- **`opcache_reset()`.** OPcache restarts its shared memory only when nobody uses it. On Linux and macOS it asks with
  `fcntl(F_GETLK)` (`ZendAccelerator.c`, `accel_is_inactive`), which never sees locks held by the asking process, so
  it restarts under the other request threads while they run cached code. On Windows it counts users atomically. The
  shell never resets the cache and 128 MB is far from full, so only an app calling `opcache_reset()` triggers it. Fix:
  `disable_functions=opcache_reset` on those systems, or a count of users of our own.
- **`max_execution_time` on macOS.** Linux's ZTS PHP has a timer per thread (`timer_create`); macOS has no such call,
  and PHP falls back to `setitimer`, one timer for the whole process. Each request then moves or cancels the others'
  limit, and the signal can stop whichever thread gets it. Check `php -i` for "Zend Max Execution Timers" on the Mac
  build; if it is off, test a runaway request next to a short one.
- **Ending the process on Linux and macOS.** When PHP does not stop within the shell's time, `end_now` calls
  `std::process::exit`, which runs the libraries' exit handlers (OpenSSL's among them) while a request may still be
  inside them. Windows uses `TerminateProcess` for that reason. Fix: `_exit` there too.

## putenv() and persistent connections

Two things an app must not do on the shell, on every system, because its requests share one process:

- **`putenv()`** changes the environment of the whole process, under every request thread at once, and on Linux and
  macOS it races the GUI's own threads, which read the environment without PHP's lock. The shell gives the app its
  settings through `getenv()` itself (`EmbedOptions::env`); a child process gets its variables through `proc_open()`'s
  `$env`.
- **Persistent connections** (`PDO::ATTR_PERSISTENT`, `pfsockopen()`, `pg_pconnect()`, `Redis::pconnect()`,
  `STREAM_CLIENT_PERSISTENT`) outlive their request on their thread. A request stopped by `max_execution_time` between
  a command and its reply leaves the reply on the connection, and the thread's next request reads it as its own.

Both are refused twice. The build fails on them in the app's own code (`build/scripts/shared-state-check.php`, run by
`stage-app.sh`: `app/`, `htdocs/`, `prebuilt/`; `vendor/` is listed, since libraries keep such code for the command line
or as an unused option). At run time `putenv()`, `pfsockopen()` and the `*_pconnect()` functions are disabled and
`mysqli`, `pgsql` and `odbc` refuse persistent connections (`settings.rs`, `default_settings`).
