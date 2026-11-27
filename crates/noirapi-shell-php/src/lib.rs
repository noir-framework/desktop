//! The PHP side of the noirapi desktop shell.
//!
//! An app ships `php\` (php.exe, its DLLs, `ext\`) and one signed, prebuilt `app.phar` in a read-only install dir.
//! This crate starts that PHP as a **separate child process** (`php -S 127.0.0.1:<port>`, the archive as its router)
//! and prepares the app's writable root (`NOIRAPI_DATA`): `data\`, `logs\`, `temp\` and the per-install secret.
//!
//! It has no Tauri in it, so its logic is tested on Linux with a real `php -S` (`tests/server.rs`); `noirapi-shell`
//! puts it in a window.
//!
//! History:
//! - CREATED 2026-11-27 from an earlier app's `desktop/src-tauri/src/lib.rs` (the PHP half), for the common shell
//!   (`the plan`, step S0). Changes against that file: app names, env names and settings come from the app
//!   ([`ServerOptions`]); the port lock moved from the app's PHP into the shared router (`NOIRAPI_DESKTOP_TOKEN`);
//!   the clean-up of an earlier app's pre-phar `app\` folders is not carried over (app-specific legacy).

pub mod data;
pub mod server;

pub use data::{DataDir, plain, random_hex};
pub use server::{CliServer, ServerOptions, StartError, bundled_extensions, default_settings};
