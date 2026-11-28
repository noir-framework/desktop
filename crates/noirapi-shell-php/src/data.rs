//! The app's writable root (`NOIRAPI_DATA`, noirapi's `WritableRoot`): everything the app writes, never the install
//! dir.
//!
//! ```text
//! <base>\data\    the app's database(s), uploaded files, secret.key; kept across versions
//! <base>\logs\    Tracy, php.log (+ php.previous.log): PHP's errors and the shell's line per request
//! <base>\temp\    work files; emptied when the build changes
//! ```

use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// The file in `temp\` that remembers which build last used it.
const BUILD_ID_FILE: &str = ".build-id";
/// Bytes of randomness in a new secret (64 hex characters).
const SECRET_BYTES: usize = 32;

/// One app's writable root.
#[derive(Debug, Clone)]
pub struct DataDir {
    base: PathBuf,
}

impl DataDir {
    #[must_use]
    pub fn new(base: &Path) -> Self {
        Self { base: plain(base) }
    }

    /// The root itself: what `NOIRAPI_DATA` is set to.
    #[must_use]
    pub fn base(&self) -> &Path {
        &self.base
    }

    #[must_use]
    pub fn data(&self) -> PathBuf {
        self.base.join("data")
    }

    #[must_use]
    pub fn logs(&self) -> PathBuf {
        self.base.join("logs")
    }

    #[must_use]
    pub fn temp(&self) -> PathBuf {
        self.base.join("temp")
    }

    /// Creates `data\`, `logs\`, `temp\` and the app's own folders under `data\` (`extra`, e.g. `storage`); empties
    /// `temp\` when `build_id` differs from the one recorded there (a new version may not read an old one's work
    /// files). An empty `build_id` always empties it.
    pub fn prepare(&self, build_id: &str, extra: &[&str]) -> io::Result<()> {
        let temp = self.temp();
        let build = build_id.trim();
        let cached = fs::read_to_string(temp.join(BUILD_ID_FILE)).unwrap_or_default();
        if build.is_empty() || build != cached.trim() {
            if temp.is_dir() {
                fs::remove_dir_all(&temp)?;
            }
            fs::create_dir_all(&temp)?;
            fs::write(temp.join(BUILD_ID_FILE), build)?;
        }

        fs::create_dir_all(self.logs())?;
        fs::create_dir_all(self.data())?;
        for dir in extra {
            fs::create_dir_all(self.data().join(dir))?;
        }

        Ok(())
    }

    /// The app's signing key: made once per installation, kept in `data\secret.key`. A file holding less than 64
    /// characters is replaced.
    pub fn secret(&self) -> io::Result<String> {
        let file = self.data().join("secret.key");
        if let Ok(secret) = fs::read_to_string(&file) {
            let secret = secret.trim().to_string();
            if secret.len() >= SECRET_BYTES * 2 {
                return Ok(secret);
            }
        }

        let secret = random_hex(SECRET_BYTES)?;
        fs::write(&file, &secret)?;

        Ok(secret)
    }
}

/// `bytes` random bytes from the OS, as lowercase hex.
pub fn random_hex(bytes: usize) -> io::Result<String> {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).map_err(|e| io::Error::other(e.to_string()))?;

    Ok(buf.iter().fold(String::with_capacity(bytes * 2), |mut hex, b| {
        let _ = write!(hex, "{b:02x}");
        hex
    }))
}

/// `\\?\C:\…` → `C:\…`. Tauri's resource dir on Windows is a verbatim ("extended-length") path, which PHP cannot
/// open (`-c \\?\C:\…\php.ini` once ran PHP without its extensions); the archive and `extension_dir` are paths too.
/// UNC verbatim paths (`\\?\UNC\server\share`) become `\\server\share`.
#[must_use]
pub fn plain(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }

    match text.strip_prefix(r"\\?\") {
        Some(rest) => PathBuf::from(rest),
        None => path.to_path_buf(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("noirapi-shell-php-{name}-{}", random_hex(4).unwrap()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn plain_strips_verbatim_prefixes() {
        assert_eq!(plain(Path::new(r"\\?\C:\Program Files\App")), PathBuf::from(r"C:\Program Files\App"));
        assert_eq!(plain(Path::new(r"\\?\UNC\server\share\app")), PathBuf::from(r"\\server\share\app"));
        assert_eq!(plain(Path::new(r"C:\App")), PathBuf::from(r"C:\App"));
        assert_eq!(plain(Path::new("/opt/app")), PathBuf::from("/opt/app"));
    }

    #[test]
    fn random_hex_has_two_characters_per_byte() {
        let hex = random_hex(16).unwrap();
        assert_eq!(hex.len(), 32);
        assert!(hex.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        assert_ne!(hex, random_hex(16).unwrap());
    }

    #[test]
    fn prepare_keeps_temp_for_the_same_build_and_empties_it_for_a_new_one() {
        let base = scratch("prepare");
        let dir = DataDir::new(&base);

        dir.prepare("build-1", &["storage"]).unwrap();
        assert!(dir.data().join("storage").is_dir());
        assert!(dir.logs().is_dir());
        fs::write(dir.temp().join("work"), "x").unwrap();

        dir.prepare("build-1", &[]).unwrap();
        assert!(dir.temp().join("work").exists(), "same build: temp\\ kept");

        dir.prepare("build-2", &[]).unwrap();
        assert!(!dir.temp().join("work").exists(), "new build: temp\\ emptied");
        assert_eq!(fs::read_to_string(dir.temp().join(BUILD_ID_FILE)).unwrap(), "build-2");

        fs::write(dir.temp().join("work"), "x").unwrap();
        dir.prepare("", &[]).unwrap();
        assert!(!dir.temp().join("work").exists(), "no build id: always emptied");

        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn secret_is_made_once_and_a_short_one_replaced() {
        let base = scratch("secret");
        let dir = DataDir::new(&base);
        dir.prepare("b", &[]).unwrap();

        let first = dir.secret().unwrap();
        assert_eq!(first.len(), 64);
        assert_eq!(dir.secret().unwrap(), first);

        fs::write(dir.data().join("secret.key"), "short").unwrap();
        let replaced = dir.secret().unwrap();
        assert_eq!(replaced.len(), 64);
        assert_ne!(replaced, first);

        fs::remove_dir_all(base).unwrap();
    }
}
