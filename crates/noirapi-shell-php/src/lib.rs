//! The PHP side of the noirapi desktop shell.
//!
//! An app ships `noirapi.dll` next to its exe (the shell's native library, `crates/noirapi-php`: for now the SAPI),
//! `php\` (the official thread-safe build: `php8ts.dll`, its DLLs, `ext\`) and one signed, prebuilt `app.phar` in a
//! read-only install dir. This crate checks those
//! files against the list compiled into the exe ([`integrity`]), runs that PHP **inside the shell's own process**
//! ([`embed`]: `noirapi.dll`, loaded after the check, and a pool of request threads) and prepares the app's writable
//! root (`NOIRAPI_DATA`): `data\`, `logs\`, `temp\` and the per-install secret.
//!
//! It has no Tauri in it, so its logic is tested on Linux (`tests/embed.rs` against Debian's `libphp`); `noirapi-shell`
//! puts it in a window.
//!
//! History:
//! - CREATED 2026-11-27 from an earlier app's `desktop/src-tauri/src/lib.rs` (the PHP half), for the common shell
//!   (`the plan`, step S0). Changes against that file: app names, env names and settings come from the app
//!   (`ServerOptions`, since gone); the port lock moved from the app's PHP into the shared router
//!   (`NOIRAPI_DESKTOP_TOKEN`, since gone); the clean-up of an earlier app's pre-phar `app\` folders is not carried over
//!   (app-specific legacy).
//! - CHANGES 2026-11-28: PHP inside the shell ([`embed`], `the plan` E1) instead of a `php -S` child process; the files
//!   PHP hands over ([`files`], E4); the `php -S` runtime (`server.rs`, its gate and Job Object) deleted after the
//!   Windows check (E8), its settings kept in [`settings`]; the installed files checked before PHP is loaded
//!   ([`integrity`], E9), PHP in `noirapi.dll` instead of linked into the exe.

pub mod data;
pub mod embed;
pub mod files;
pub mod integrity;
pub mod settings;

pub use data::{DataDir, plain, random_hex};
pub use embed::{BRIDGE_FILE, EmbedOptions, Php, Request, Response};
pub use integrity::{Manifest, Sealed};
pub use settings::{StartError, bundled_extensions, default_settings};
