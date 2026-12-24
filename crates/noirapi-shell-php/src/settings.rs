//! What PHP starts with ([`default_settings`], [`bundled_extensions`]) and why it did not start ([`StartError`]).
//!
//! History:
//! - CREATED 2026-11-28 from the `php -S` runtime (since removed): the parts the embedded PHP keeps. Dropped with it:
//!   `opcache.cache_id`, `opcache.file_cache_fallback` and `opcache.enable_cli`, which only a second PHP process (or
//!   the CLI SAPI) needed.
//! - CHANGES 2026-11-28: `phar.require_hash=0`: `app.phar` has no signature any more (`build-phar.php`): PHP hashed
//!   the whole archive on every request (~27 ms for 30 MB), while the shell checks its SHA-256 once at launch.
//! - CHANGES 2026-11-29: [`ca_bundle`]: PHP's https calls failed on Windows (no CA bundle in php.net's build).
//! - CHANGES 2026-12-01: no `putenv()` and no persistent connections (`disable_functions`, `*.allow_persistent=0`);
//!   the build refuses them in the app's own code too (`build/scripts/shared-state-check.php`).
//! - CHANGES 2026-12-24: `zend.exception_ignore_args=1`, `register_argc_argv=0`, `expose_php=0`,
//!   `allow_url_include=0`.

use std::fs;
use std::path::{Path, PathBuf};

/// Settings every app gets, before its own (later ones win). OPcache: the code never changes while the app runs, so
/// timestamps are not checked; files inside `app.phar` have no time, and OPcache caches a file only when it does not
/// look at it (`file_update_protection=0`). `phar.require_hash=0`: `app.phar` carries no signature, which PHP would
/// check by hashing the whole archive on every request; the shell checks the file's SHA-256 at launch instead
/// (`integrity`) and holds it unchangeable while the app runs.
///
/// No `putenv()` and no persistent connections: the app runs on several PHP threads of one process. `putenv()` changes
/// the whole process's environment (and races the GUI's threads on Linux and macOS); a persistent connection outlives
/// its request on its thread, so one stopped by `max_execution_time` between a command and its reply leaves the reply
/// for that thread's next request. The app's settings reach `getenv()` from the shell instead (`EmbedOptions::env`).
/// PDO's `ATTR_PERSISTENT` has no setting: the build refuses it in the app's code (`shared-state-check.php`). An app
/// that sets `disable_functions` itself replaces this list, so it keeps these names in its own.
///
/// `zend.exception_ignore_args=1`, as php.ini-production has it (there is no php.ini here): an exception's trace goes to
/// the log without the arguments of its calls, a password or a key among them. `register_argc_argv=0`, as there too:
/// `$_SERVER['argv']` is a command line's, and PHP would make one of the address's query.
#[must_use]
pub fn default_settings() -> Vec<String> {
    [
        "memory_limit=512M",
        "max_execution_time=120",
        "default_charset=UTF-8",
        "display_errors=0",
        "display_startup_errors=0",
        "log_errors=1",
        "zend.exception_ignore_args=1",
        "register_argc_argv=0",
        "expose_php=0",
        "allow_url_include=0",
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
        "disable_functions=putenv,pfsockopen,pg_pconnect,odbc_pconnect,oci_pconnect,db2_pconnect",
        "mysqli.allow_persistent=0",
        "pgsql.allow_persistent=0",
        "odbc.allow_persistent=0",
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

/// The CA bundle the shell's own build puts next to PHP (`build/ca/cacert.pem`, Mozilla's roots from curl.se).
pub const SHIPPED_CA_BUNDLE: &str = "cacert.pem";

/// Where systems other than Windows keep their CA bundle, the first that exists wins: Debian, Ubuntu and Arch;
/// Fedora and RHEL; openSUSE; macOS and Alpine.
pub const SYSTEM_CA_BUNDLES: [&str; 4] = [
    "/etc/ssl/certs/ca-certificates.crt",
    "/etc/pki/tls/certs/ca-bundle.crt",
    "/etc/ssl/ca-bundle.pem",
    "/etc/ssl/cert.pem",
];

/// The CA bundle PHP checks https servers against: the system's where it has one (kept up to date by it, with the
/// roots an administrator added), else the one shipped in `php_dir`. `None` when there is neither: PHP's compiled-in
/// defaults then apply.
///
/// On Windows only the shipped one, and only for curl (`curl.cainfo`): php.net's build has no CA bundle and its
/// libcurl does not read Windows' certificate store, so every curl call to an https server failed (error 60, "unable
/// to get local issuer certificate") while the http dev server worked. PHP's own streams (`file_get_contents`,
/// `stream_socket_client`) already check against Windows' store there, roots a company added included, so
/// `openssl.cafile` is left alone on Windows. Elsewhere both point at the bundle: the shell's libssl comes from the
/// build system (Debian) and looks in Debian's place, which other distributions and macOS do not have.
#[must_use]
pub fn ca_bundle(php_dir: Option<&Path>, windows: bool, exists: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let system = if windows { &[][..] } else { &SYSTEM_CA_BUNDLES[..] };
    system.iter().map(PathBuf::from).chain(php_dir.map(|dir| dir.join(SHIPPED_CA_BUNDLE))).find(|path| exists(path))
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
    fn https_checks_against_the_system_bundle_else_the_shipped_one() {
        let php = Path::new("/opt/app/php");
        let shipped = php.join(SHIPPED_CA_BUNDLE);
        let only = |paths: &'static [&'static str]| move |p: &Path| paths.iter().any(|q| Path::new(q) == p);

        // Windows: never a system path, always the shipped bundle
        let all = |_: &Path| true;
        assert_eq!(ca_bundle(Some(php), true, all), Some(shipped.clone()));
        // Linux and macOS: the system's first, in the listed order
        assert_eq!(ca_bundle(Some(php), false, all), Some(PathBuf::from(SYSTEM_CA_BUNDLES[0])));
        let fedora = only(&["/etc/pki/tls/certs/ca-bundle.crt", "/opt/app/php/cacert.pem"]);
        assert_eq!(ca_bundle(Some(php), false, fedora), Some(PathBuf::from("/etc/pki/tls/certs/ca-bundle.crt")));
        let mac = only(&["/etc/ssl/cert.pem"]);
        assert_eq!(ca_bundle(Some(php), false, mac), Some(PathBuf::from("/etc/ssl/cert.pem")));
        // no system bundle: the shipped one; neither: PHP's own defaults
        let shipped_only = only(&["/opt/app/php/cacert.pem"]);
        assert_eq!(ca_bundle(Some(php), false, shipped_only), Some(shipped));
        assert_eq!(ca_bundle(Some(php), true, |_: &Path| false), None);
        assert_eq!(ca_bundle(None, true, all), None);
    }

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
