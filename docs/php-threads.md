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
