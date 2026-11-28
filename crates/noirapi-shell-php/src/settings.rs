//! What PHP starts with ([`default_settings`], [`bundled_extensions`]) and why it did not start ([`StartError`]).
//!
//! History:
//! - CREATED 2026-11-28 from the `php -S` runtime (since removed): the parts the embedded PHP keeps. Dropped with it:
//!   `opcache.cache_id`, `opcache.file_cache_fallback` and `opcache.enable_cli`, which only a second PHP process (or
//!   the CLI SAPI) needed.
//! - CHANGES 2026-11-28: `phar.require_hash=0`: `app.phar` has no signature any more (`build-phar.php`): PHP hashed
//!   the whole archive on every request (~27 ms for 30 MB), while the shell checks its SHA-256 once at launch.

use std::fs;
use std::path::{Path, PathBuf};

/// Settings every app gets, before its own (later ones win). OPcache: the code never changes while the app runs, so
/// timestamps are not checked; files inside `app.phar` have no time, and OPcache caches a file only when it does not
/// look at it (`file_update_protection=0`). `phar.require_hash=0`: `app.phar` carries no signature, which PHP would
/// check by hashing the whole archive on every request; the shell checks the file's SHA-256 at launch instead
/// (`integrity`) and holds it unchangeable while the app runs.
#[must_use]
pub fn default_settings() -> Vec<String> {
    [
        "memory_limit=512M",
        "max_execution_time=120",
        "default_charset=UTF-8",
        "display_errors=0",
        "display_startup_errors=0",
        "log_errors=1",
        "variables_order=GPCS",
        "request_order=GP",
        "session.use_strict_mode=1",
        "session.cookie_httponly=1",
        "session.cookie_samesite=Strict",
        "phar.readonly=1",
        "phar.require_hash=0",
        "opcache.enable=1",
        "opcache.memory_consumption=128",
        "opcache.validate_timestamps=0",
        "opcache.file_update_protection=0",
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

/// The extensions in `dir`, by name (`php_pdo_sqlite.dll` → `pdo_sqlite` on Windows, `pdo_sqlite.so` on Linux), sorted; none if it cannot be read (PHP then
/// starts without them and the app reports what is missing). The build copies exactly the app's `PHP_EXTENSIONS`
/// (desktop.conf) there, so that list is the only one.
#[must_use]
pub fn bundled_extensions(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let file = entry.file_name().to_string_lossy().to_ascii_lowercase();
            extension_name(&file, cfg!(windows)).map(String::from)
        })
        .collect();
    names.sort();

    names
}

/// An extension's name from its file name, as PHP's `extension=<name>` finds it: `php_<name>.dll` on Windows,
/// `<name>.so` elsewhere.
fn extension_name(file: &str, windows: bool) -> Option<&str> {
    if windows { file.strip_prefix("php_")?.strip_suffix(".dll") } else { file.strip_suffix(".so") }
}

/// Why PHP did not come up, and which log to look at.
#[derive(Debug)]
pub struct StartError {
    pub message: String,
    pub log: PathBuf,
}

impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} (log: {})", self.message, self.log.display())
    }
}

impl std::error::Error for StartError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_every_extension_the_build_bundled() {
        let base = std::env::temp_dir().join(format!("noirapi-shell-php-ext-{}", crate::random_hex(4).unwrap()));
        let ext = base.join("php/ext");
        fs::create_dir_all(&ext).unwrap();
        let (files, names): (&[&str], &[&str]) = if cfg!(windows) {
            (
                &["php_zip.dll", "PHP_CURL.DLL", "php_pdo_sqlite.dll", "libsqlite3.dll", "php_x.so", "readme.txt"],
                &["curl", "pdo_sqlite", "zip"],
            )
        } else {
            (&["zip.so", "PDO_SQLITE.SO", "php_curl.dll", "readme.txt"], &["pdo_sqlite", "zip"])
        };
        for file in files {
            fs::write(ext.join(file), "").unwrap();
        }
        assert_eq!(bundled_extensions(&ext), names);
        assert_eq!(bundled_extensions(&base.join("missing")), Vec::<String>::new());
        assert_eq!(extension_name("php_intl.dll", true), Some("intl"));
        assert_eq!(extension_name("libsqlite3.dll", true), None, "a library an extension loads");
        assert_eq!(extension_name("intl.so", false), Some("intl"));
        assert_eq!(extension_name("php_intl.dll", false), None);

        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn opcache_caches_the_archive_and_never_rechecks() {
        let settings = default_settings();
        assert!(settings.contains(&"opcache.validate_timestamps=0".to_string()));
        assert!(settings.contains(&"opcache.file_update_protection=0".to_string()));
        assert!(
            settings.contains(&"phar.require_hash=0".to_string()),
            "app.phar has no signature: integrity checks it"
        );
    }
}
