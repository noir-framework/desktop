# noirapi-desktop

The common Windows desktop shell of noirapi apps. It plays the part for the shell that `noirapi/framework` plays
for PHP: each app adds its settings, plugins and icons, and nothing else. The plan and its decisions are in
[the plan](the plan). Status: **step S0**. The single-`php -S` shell from an earlier app is now a library, with shared
build tooling and an example app.

## How an app uses it

An app's repo, a sibling of this one (e.g. `~/src/myapp`), holds a `desktop/` folder:

```text
desktop/
  desktop.conf                 what to stage and how: APP_ROOT, STAGE_PATHS, CONFIG_NAME, PHP_EXTENSIONS, BIN_NAME,
                               PRE_STAGE / POST_STAGE hooks (see examples/hello/desktop.conf)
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
            .setting("upload_max_filesize=45M")
            .setting("upload_max_filesize=45M")
            .data_dir("storage")
            .warm_up(&["/", "/admin/"]),
        tauri::generate_context!(),
    );
}
```

Its `Cargo.toml` takes `noirapi-shell = { path = "../../../noirapi-desktop/crates/noirapi-shell" }` and the same pinned
`tauri`/`tauri-build` as this workspace. That becomes a git dependency once this repo has a remote.

## Commands

```bash
build/scripts/gate.sh                      # the Rust gate (Docker): fmt, clippy Linux + Windows, tests, deny, machete
build/scripts/gate.sh --outdated           # also cargo outdated (when Cargo.toml / Cargo.lock change)
build/scripts/build.sh examples/hello      # the example's installer -> examples/hello/dist/
build/scripts/build.sh ../myapp/desktop       # an app's installer -> ../myapp/desktop/dist/
SKIP_STAGE=1 build/scripts/build.sh <dir>  # only recompile the shell
build/scripts/build.sh <dir> --rebuild     # rebuild the Docker images too
```

## Pieces

| Path | What |
| --- | --- |
| `crates/noirapi-shell-php` | PHP as a child process (`CliServer`: start, readiness from PHP's own line, the gate URL, warm-up, Job Object, stop) and the writable root (`DataDir`: `data\`, `logs\`, `temp\`, `secret.key`). No Tauri: tested on Linux against a real `php -S` |
| `crates/noirapi-shell` | the window: `ShellConfig` (the app's settings) and `run()`: PHP first, the loading page, warm-up, the gate, the PC's time zone, PHP's end with the shell |
| `build/templates/router.php` | the shared router, `htdocs/router.php` in every archive: the gate (`NOIRAPI_DESKTOP_TOKEN` → cookie `noirapi_desktop`, 403 without it), static files with cache headers, the app's `router.app.php` rules, then `index.php` |
| `build/templates/frontend/` | the default loading and error page (`window.showError(message, log)`) |
| `build/templates/windows/hooks.nsh` | installer hooks: clear an older version's `php\` before installing, and on uninstall |
| `build/docker/tauri.Dockerfile` | Rust 1.99.1, cargo-xwin, Tauri CLI 2.12.6, NSIS 3.11, and the gate's tools (rustfmt, clippy, cargo-deny, cargo-machete, cargo-outdated, WebKitGTK for Linux tests, php-cli) |
| `build/docker/php.Dockerfile` | the official PHP 8.5.13 NTS x64 build (sha256-checked); `php-pick.sh` copies php.exe, php8.dll and an app's `PHP_EXTENSIONS` with the DLLs each one loads; the shell loads every extension found there (no second list in `main.rs`) |
| `build/scripts/stage-app.sh` | stages an app (`desktop.conf`), production `vendor/`, the router, the config, `noirapi prebuild`, `app.phar`, `build-id` |
| `build/scripts/build-phar.php` | the signed (SHA-256) archive whose stub is the router |
| `build/scripts/build.sh` | images, PHP, staging, loading page, icons, cross-compile, NSIS installer |
| `examples/hello` | the smallest app on the shell (plain PHP, no Composer): what the shell gave PHP |

## At launch

1. The shell prepares `%LOCALAPPDATA%\<identifier>\` (`NOIRAPI_DATA`). It empties `temp\` when the build id changed,
   makes the app's `data\` folders, and creates `data\secret.key` once.
2. It starts `php.exe -n -d … -S 127.0.0.1:<free port> -t <install dir> <install dir>\app.phar`, with `CONFIG`,
   `NOIRAPI_DATA`, `NOIRAPI_DESKTOP_TOKEN` and the secret in the variable the app names (default
   `NOIRAPI_SECRET_KEY`). There is no console window, and PHP runs in a Job Object that kills it with the shell.
3. PHP is ready when it prints `Development Server (http://…) started`. The shell then requests the warm-up pages
   once and sends the window to `/__desktop/login?token=…`. The router turns that request into the cookie.

## Credits

The shell's structure (Rust library + thin `main.rs`, PHP started by the shell) is adapted from
[tauri-php](https://github.com/mucan54/tauri-php) by Mucan (MIT), by way of an earlier app's desktop shell. See `NOTICE`.
