//! The PHP side of the noirapi desktop shell.
//!
//! An app ships `noirapi.dll` next to its exe (the shell's native library, `crates/noirapi-php`: for now the SAPI),
//! `php\` (the official thread-safe build: `php8ts.dll`, its DLLs, `ext\`) and one prebuilt `app.phar` in a
//! read-only install dir. This crate checks those
//! files against the list compiled into the exe ([`integrity`]), runs that PHP **inside the shell's own process**
//! ([`embed`]: `noirapi.dll`, loaded after the check, and a pool of request threads) and prepares the app's writable
//! root (`NOIRAPI_DATA`): `data\`, `logs\`, `temp\` and the per-install secret.
//!
//! It has no Tauri in it, so its logic is tested on Linux (`tests/embed.rs` against Debian's `libphp`); `noirapi-shell`
//! puts it in a window.
//!
//! History:
//! - CREATED 2026-11-27: the PHP half of the shell (a `php -S` child process behind a port and a cookie gate); app
//!   names, env names and settings come from the app.
//! - CHANGES 2026-11-28: PHP inside the shell ([`embed`]) instead of a `php -S` child process; the files PHP hands over
//!   ([`files`]); the `php -S` runtime removed, its settings kept in [`settings`]; the installed files checked before
//!   PHP is loaded ([`integrity`]), PHP in `noirapi.dll` instead of linked into the exe.

pub mod data;
pub mod embed;
pub mod files;
pub mod integrity;
pub mod service;
pub mod settings;

pub use data::{DataDir, plain, random_hex};
pub use embed::{BRIDGE_FILE, EmbedOptions, Php, Request, Response};
pub use integrity::{Manifest, Sealed};
pub use service::{Service, Services};
pub use settings::{StartError, bundled_extensions, default_settings};
