# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

The desktop shell for noirapi (PHP) apps: a Tauri 2 window over PHP embedded in the same process. Apps live in their
own repos, siblings of this one, and depend on `crates/noirapi-shell` by relative path. Windows x64 is the shipping
target, cross-compiled on Linux; Linux and macOS build and are tested in CI.

This repo is **public**: name no real app, client, server or local path in code, commits or PRs ("an app",
`example.com`).

## Commands

Everything heavy runs in Docker through `build/scripts/limits.sh` (`capped_run`, `capped_build`: 4 CPUs, 4 GB, at most
2 `test-*` containers at once; a run waits for a slot). Never run cargo, builds or tests on the host, and never raise
the limits without the user's permission (CONTRIBUTING.md, "Heavy runs").

```bash
build/scripts/gate.sh                       # the full gate, before every commit: fmt, clippy for Linux and Windows,
                                            # tests, cargo deny, cargo machete
build/scripts/gate.sh --outdated            # when Cargo.toml / Cargo.lock change
build/scripts/build.sh examples/hello       # Windows installer -> examples/hello/dist/ (or ../<app>/desktop)
SKIP_STAGE=1 build/scripts/build.sh <dir>   # reuse app.phar and php-win, recompile only the shell
build/scripts/build-linux.sh <dir>          # .deb
build/scripts/dev-deploy.sh <dir> [--shell] # from WSL: swap app.phar (--shell: also exe and php\) in the installed app
```

`dev-deploy.sh` closes and restarts the installed app on the user's Windows: ask first.

A single test, or one crate (the gate's image and caches; the source is mounted read-only):

```bash
source build/scripts/limits.sh
capped_run one-test -v "$PWD:/src:ro" -w /src \
    -v noirapi-desktop-cargo-registry:/usr/local/cargo/registry -v noirapi-desktop-gate-target:/target \
    noirapi-desktop-tauri:2.13.1-embed bash -euc \
    'cargo build -p noirapi-php --locked && cargo test -p noirapi-shell-php --locked --test embed upload'
```

- `cargo build -p noirapi-php` comes first: the integration tests load `libnoirapi.so` at run time, and cargo does not
  know it is a dependency, so a changed `sapi.c` is otherwise tested in its old build.
- PHP starts once per process: the tests in `tests/embed.rs` share one `Php` fixture, and a test that needs other
  settings or kills PHP gets its own file (as `last_words.rs`).
- Tests on Linux use Debian's **NTS** libphp, so one request thread. Real ZTS concurrency and the window itself are
  covered only by the CI workflows (`examples/hello/app/htdocs/selftest.php`, `.github/scripts/`).
- `cargo test -p noirapi-shell --locked --lib <filter>` works the same way and needs no bridge. Only the `hello` crate
  (so any `--workspace` command) needs generated files (build id, icons, loading page): `gate.sh` makes placeholders.

## Architecture

Three layers, split so that nothing of PHP is loaded before the installed files are verified:

1. **`crates/noirapi-shell`** (Tauri): `ShellConfig` and `run()`, called by each app's thin `main.rs`. Starts PHP and
   the window (a loading page) in parallel, warms pages up, then opens the app. `webview.rs`: page behaviour, links,
   downloads; `guard.rs`: keeps debuggers and foreign code out of release builds; `signin.rs`: system-browser sign-in;
   `update.rs`: an app that updates itself (its test on Windows, `.github/scripts/update-test.ps1`, is run by hand);
   `alert.rs`: messages when there is no working window; `loopback.rs`: see below.
2. **`crates/noirapi-shell-php`** (no Tauri, so testable on Linux): `integrity.rs` checks and holds the installed
   files; `embed.rs` loads PHP and runs the pool of request threads; `files.rs`, `data.rs`, `settings.rs`,
   `service.rs`.
3. **`crates/noirapi-php`** → `noirapi.dll` / `libnoirapi.so`: the C SAPI (`csrc/sapi.c`), the only thing linked to
   PHP. It exports one function returning a versioned table of calls.

**A request**: window → `app` scheme handler (Windows, `http://app.localhost/`, no TCP port) or `loopback.rs` (Linux:
HTTP on 127.0.0.1 behind a per-launch token cookie, as WebKitGTK cannot carry a web app on a custom scheme) →
`Php` queue → a free PHP thread runs `app.phar` once, shared-nothing as php-fpm does → `build/templates/router.php`
(static files, the app's `router.app.php`, then `index.php`).

**PHP and the shell talk** through response headers the shell acts on (`X-Noirapi-File`, `X-Noirapi-Sign-In`) and
`getenv()`, which the SAPI answers from the shell's map; secrets never enter the process environment. Shell services
call PHP with `X-Noirapi-Shell: <launch token>`, a header stripped from every window request.

**Tauri's IPC** is closed to every page: `tauri-config.php` names one capability that allows nothing. On Windows the app's
own pages count as local to Tauri, so a file in `src-tauri/capabilities/` would open it to them.

**The build** (`build.sh`): `stage-app.sh` packs the app into an unsigned `app.phar`, readable by everyone who has the
installer (`staged-leaks.sh` refuses keys and this PC's paths; `trim.php` takes out what never runs, `DROP_PACKAGES`; with
`ENCRYPT_SOURCE=1` the app's own PHP is encrypted, its key `build/source-key` compiled into `noirapi.dll`); `php-pick.sh` takes PHP and the
extensions (`desktop.conf`, plus `extensions.sh` for every app) from the official build; the SHA-256 of all of them goes
into `build/integrity`, which the app's crate compiles in (`.sealed(include_str!(…))`). So any file added to the install
must be in that list, or the launch is refused. `UNSEALED=1` builds an exe that skips the check.

### Kept in step by hand

- The SAPI boundary: `sapi.c`'s structs, `Api` and `ABI` in `crates/noirapi-php/src/lib.rs`, and their mirror in
  `embed.rs` (`mod ffi`). Raise `ABI` in both Rust files on any change to the table or the structs.
- Versions of PHP, Rust and the Tauri CLI are repeated in `build/docker/*.Dockerfile`, the image tags in
  `build/scripts/`, `php-macos.sh` and `.github/workflows/`. `tauri`/`tauri-build` are pinned with `=` in `Cargo.toml`,
  and each app's crate pins the same.

### Constraints that are easy to break

- PHP must be **thread-safe (ZTS)** in shipped builds; NTS and fibers were considered and rejected
  (`docs/php-threads.md`). All threads share one process: `putenv()` and persistent connections are refused both at
  build time (`shared-state-check.php`) and at run time (`settings.rs`).
- Release builds are `panic = "abort"`: a panic anywhere ends the app.
- Nothing may lead to a panic unseen: clippy refuses `panic!`, `unreachable!`, indexing and slicing outside tests; use
  `get`, `split_once`, iterators.
- Actions and Docker images are pinned by SHA (`pins-test.sh`; CONTRIBUTING.md, "Pins"). Build containers run other
  people's code: mount only what they need (`stage-mounts.sh`), never the parent folder.
- `unsafe` is denied except in `embed::ffi`, `noirapi-php` and the system calls that need it (`#[allow(unsafe_code)]`
  on that item), each with a `SAFETY` comment. Clippy pedantic with `-D warnings`; no `unwrap()`/`expect()` outside
  tests.
- The macOS workflow is no gate: GitHub often has no free Mac, and the run then fails without having started ("not
  acquired by Runner"). Do not hold a release for it; run it again later (`gh run rerun`).
- The gate only compiles `cfg(windows)` code (clippy), never runs it. `.github/workflows/windows.yml` runs
  `noirapi-shell-php`'s tests and the `hello` app on Windows, but not `noirapi-shell`'s unit tests.

## Conventions

- Commits are Conventional Commits with a **required body** that says why, checked by commitlint
  (`git config core.hooksPath .githooks`, and CI). Work is committed on `master`; a PR, when there is one, is
  squash-merged and its squash message must pass the same rules.
- User-visible changes go under "Unreleased" in `CHANGELOG.md`. Module headers keep a dated `History:` list; add a
  `CHANGES <date>` line when a module's behaviour changes.

Further reading: `README.md` (`ShellConfig` switches, installer, launch sequence), `docs/windows-notes.md`,
`docs/linux-notes.md`, `docs/macos-port.md`, `docs/desktop-sign-in.md`.
