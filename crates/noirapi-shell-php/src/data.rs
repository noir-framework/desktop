//! The app's writable root (`NOIRAPI_DATA`, noirapi's `WritableRoot`): everything the app writes, never the install
//! dir.
//!
//! ```text
//! <base>\data\    the app's database(s), uploaded files, secret.key; kept across versions
//! <base>\logs\    Tracy, php.log (+ php.previous.log, php.older.log): PHP's errors and the shell's line per request
//! <base>\temp\    work files; emptied when the build changes (temp\opcache also when app.phar does)
//! ```
//!
//! History:
//! - CHANGES 2026-11-28: `data\secret.key` is kept encrypted with Windows' DPAPI (for this Windows user); a plain key
//!   from an earlier version is encrypted the first time it is read. A key that cannot be read is set aside, never
//!   overwritten; the file is replaced whole (written beside it, then renamed).
//! - CHANGES 2026-11-30: OPcache's file cache is emptied when app.phar changes ([`DataDir::refresh_opcache`]): a deploy
//!   of only app.phar (same exe, so the same build id) ran the previous app.phar's compiled code.
//! - CHANGES 2026-12-24: outside Windows the root is this user's alone (0700), and the secret's file is from its first
//!   byte (it was everyone's to read until its mode was set).

use std::fmt::Write as _;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

/// The app's secret, in `data\` ([`DataDir::secret`]).
pub const SECRET_FILE: &str = "secret.key";
/// The file in `temp\` that remembers which build last used it.
const BUILD_ID_FILE: &str = ".build-id";
/// The file in `temp\opcache\` that remembers which app archive its compiled code came from.
const APP_STAMP_FILE: &str = ".app-stamp";
/// Bytes of randomness in a new secret (64 hex characters).
const SECRET_BYTES: usize = 32;
/// How `data\secret.key` starts when it holds the secret encrypted with DPAPI (then the blob, as hex).
const PROTECTED: &str = "dpapi:";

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

    /// OPcache's file cache (`temp\opcache`): compiled code kept between launches, emptied with `temp\` for a new
    /// build, and on its own for a new app.phar ([`Self::refresh_opcache`]).
    #[must_use]
    pub fn opcache(&self) -> PathBuf {
        self.temp().join("opcache")
    }

    /// Empties OPcache's file cache when `app` (app.phar) is not the file its compiled code came from: another size or
    /// modification time than the cache recorded (`.app-stamp`), or no record. True when it dropped compiled code.
    ///
    /// OPcache never looks at the archive again (`opcache.validate_timestamps=0`), and only a new build id empties
    /// `temp\` ([`Self::prepare`]). That id is compiled into the exe, so a new app.phar under the same exe (a deploy of
    /// only the app) ran the previous app.phar's code from the file cache.
    pub fn refresh_opcache(&self, app: &Path) -> io::Result<bool> {
        let cache = self.opcache();
        let stamp = app_stamp(app)?;
        let recorded = fs::read_to_string(cache.join(APP_STAMP_FILE)).ok();
        if recorded.as_deref().map(str::trim) == Some(stamp.as_str()) {
            return Ok(false);
        }

        let compiled = fs::read_dir(&cache)
            .is_ok_and(|mut entries| entries.any(|entry| entry.is_ok_and(|e| e.file_name() != APP_STAMP_FILE)));
        if cache.is_dir() {
            fs::remove_dir_all(&cache)?;
        }
        fs::create_dir_all(&cache)?;
        fs::write(cache.join(APP_STAMP_FILE), &stamp)?;

        Ok(compiled)
    }

    /// Creates `data\`, `logs\`, `temp\` and the app's own folders under `data\` (`extra`, e.g. `storage`); empties
    /// `temp\` when `build_id` differs from the one recorded there (a new version may not read an old one's work
    /// files). An empty `build_id` always empties it.
    pub fn prepare(&self, build_id: &str, extra: &[&str]) -> io::Result<()> {
        fs::create_dir_all(&self.base)?;
        // Windows' per-user folder is the user's alone; elsewhere a home folder may be open to every account
        #[cfg(unix)]
        fs::set_permissions(&self.base, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;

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

        fs::create_dir_all(self.opcache())?;
        fs::create_dir_all(self.logs())?;
        fs::create_dir_all(self.data())?;
        for dir in extra {
            fs::create_dir_all(self.data().join(dir))?;
        }

        Ok(())
    }

    /// The app's signing key: made once per installation, kept in `data\secret.key`. On Windows the file holds it
    /// encrypted with DPAPI for the current Windows user (`dpapi:<hex>`): a copy of the file is no use on another
    /// account or PC. A plain key (an earlier version, or another OS) is kept and, on Windows, encrypted in place. A
    /// file that holds neither (DPAPI cannot open it: another Windows account, a password an administrator reset) is
    /// set aside as `secret.key.unreadable-<unix time>`, never overwritten, and a new key is made: what the old key
    /// protected may still be recovered with it. The file is replaced whole (written beside it, then renamed), so a
    /// crash while writing cannot leave half a key.
    ///
    /// # Errors
    /// The file cannot be read (other than missing) or written, or DPAPI refuses (then the app does not start: it says
    /// so).
    pub fn secret(&self) -> io::Result<String> {
        let file = self.data().join(SECRET_FILE);
        // only a missing file means "no key yet": one that cannot be read now (locked, no access) stops the start
        // instead of being replaced
        let stored = match fs::read(&file) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e),
        };
        let stored = stored.trim();
        let secret = match stored.strip_prefix(PROTECTED) {
            Some(blob) => from_hex(blob)
                .and_then(|blob| dpapi::unprotect(&blob).ok())
                .and_then(|plain| String::from_utf8(plain).ok()),
            None => Some(stored.to_string()),
        };
        if let Some(secret) = secret.filter(|secret| secret.len() >= SECRET_BYTES * 2) {
            if cfg!(windows) && !stored.starts_with(PROTECTED) {
                Self::store(&file, &secret)?;
            }
            return Ok(secret);
        }
        if !stored.is_empty() {
            let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            fs::rename(&file, file.with_file_name(format!("secret.key.unreadable-{since}")))?;
        }

        let secret = random_hex(SECRET_BYTES)?;
        Self::store(&file, &secret)?;

        Ok(secret)
    }

    /// Writes the secret: encrypted where the OS can (DPAPI on Windows), plain elsewhere; to a file beside it first,
    /// renamed over it once complete.
    fn store(file: &Path, secret: &str) -> io::Result<()> {
        let content = match dpapi::protect(secret.as_bytes())? {
            Some(blob) => format!("{PROTECTED}{}", to_hex(&blob)),
            None => secret.to_string(),
        };
        let next = file.with_file_name("secret.key.new");
        // one that a crash left behind: a new file, so its mode is the one below
        match fs::remove_file(&next) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        // no DPAPI outside Windows: readable by this user only, as an SSH key is
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut new = options.open(&next)?;
        new.write_all(content.as_bytes())?;
        // on disk before it takes the old one's place: after a power cut there is one or the other, never an empty file
        new.sync_all()?;
        drop(new);
        fs::rename(&next, file)
    }
}

/// `bytes` random bytes from the OS, as lowercase hex.
pub fn random_hex(bytes: usize) -> io::Result<String> {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).map_err(|e| io::Error::other(e.to_string()))?;

    Ok(to_hex(&buf))
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::with_capacity(bytes.len() * 2), |mut hex, b| {
        let _ = write!(hex, "{b:02x}");
        hex
    })
}

/// Lowercase or uppercase hex to bytes; `None` for anything else.
fn from_hex(hex: &str) -> Option<Vec<u8>> {
    if !hex.len().is_multiple_of(2) {
        return None;
    }
    (0..hex.len()).step_by(2).map(|at| u8::from_str_radix(hex.get(at..at + 2)?, 16).ok()).collect()
}

/// Windows' Data Protection API, for the current user: what one Windows account encrypts, only it can decrypt, and
/// only on this PC (its key comes from the account's logon secret). Nothing to keep or ask for.
#[cfg(windows)]
#[allow(unsafe_code)]
mod dpapi {
    use std::ffi::c_void;
    use std::io;
    use std::ptr;

    #[repr(C)]
    struct Blob {
        len: u32,
        data: *mut u8,
    }

    /// no prompt, ever: the shell has no window for one yet
    const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x1;
    /// ties the blob to this purpose, so another program's DPAPI blob of the same user is not taken for it
    const ENTROPY: &[u8] = b"noirapi-desktop secret.key";

    #[link(name = "crypt32")]
    unsafe extern "system" {
        fn CryptProtectData(
            data_in: *const Blob,
            description: *const u16,
            entropy: *const Blob,
            reserved: *mut c_void,
            prompt: *mut c_void,
            flags: u32,
            data_out: *mut Blob,
        ) -> i32;
        fn CryptUnprotectData(
            data_in: *const Blob,
            description: *mut *mut u16,
            entropy: *const Blob,
            reserved: *mut c_void,
            prompt: *mut c_void,
            flags: u32,
            data_out: *mut Blob,
        ) -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LocalFree(memory: *mut c_void) -> *mut c_void;
    }

    fn blob(bytes: &[u8]) -> io::Result<Blob> {
        let len = u32::try_from(bytes.len()).map_err(|_| io::Error::other("too much data for DPAPI"))?;
        Ok(Blob { len, data: bytes.as_ptr().cast_mut() })
    }

    /// Copies DPAPI's output and frees it (`LocalFree`, as the API says).
    fn take(out: &Blob) -> Vec<u8> {
        let len = usize::try_from(out.len).unwrap_or(0);
        // SAFETY: DPAPI returned `len` bytes at `data` (LocalAlloc'd); they are copied, then freed once
        let bytes = unsafe { std::slice::from_raw_parts(out.data, len) }.to_vec();
        // SAFETY: memory DPAPI allocated for this call's output, freed once
        unsafe { LocalFree(out.data.cast()) };
        bytes
    }

    /// `plain` encrypted for the current Windows user.
    pub fn protect(plain: &[u8]) -> io::Result<Option<Vec<u8>>> {
        let (input, entropy) = (blob(plain)?, blob(ENTROPY)?);
        let mut out = Blob { len: 0, data: ptr::null_mut() };
        // SAFETY: input and entropy point at slices alive for the call (DPAPI only reads them); out receives a buffer
        // DPAPI allocates, which take() frees
        let ok = unsafe {
            CryptProtectData(
                &raw const input,
                ptr::null(),
                &raw const entropy,
                ptr::null_mut(),
                ptr::null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &raw mut out,
            )
        };
        if ok == 0 {
            return Err(io::Error::other(format!("DPAPI could not protect the key: {}", io::Error::last_os_error())));
        }

        Ok(Some(take(&out)))
    }

    /// The plain bytes of a blob [`protect`] made for this Windows user.
    pub fn unprotect(protected: &[u8]) -> io::Result<Vec<u8>> {
        let (input, entropy) = (blob(protected)?, blob(ENTROPY)?);
        let mut out = Blob { len: 0, data: ptr::null_mut() };
        // SAFETY: as in protect(); no description is asked for
        let ok = unsafe {
            CryptUnprotectData(
                &raw const input,
                ptr::null_mut(),
                &raw const entropy,
                ptr::null_mut(),
                ptr::null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &raw mut out,
            )
        };
        if ok == 0 {
            return Err(io::Error::other(format!("DPAPI could not open the key: {}", io::Error::last_os_error())));
        }

        Ok(take(&out))
    }
}

/// No DPAPI outside Windows: the key stays plain (the Linux tests).
#[cfg(not(windows))]
mod dpapi {
    use std::io;

    #[allow(clippy::unnecessary_wraps)]
    pub fn protect(_plain: &[u8]) -> io::Result<Option<Vec<u8>>> {
        Ok(None)
    }

    pub fn unprotect(_protected: &[u8]) -> io::Result<Vec<u8>> {
        Err(io::Error::other("DPAPI is Windows' only"))
    }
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

/// What tells one app.phar from another without reading it: its size and modification time (nanoseconds). A copy
/// over it changes the time even when the size stays.
fn app_stamp(app: &Path) -> io::Result<String> {
    let meta = fs::metadata(app)?;
    let modified = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::SystemTime::UNIX_EPOCH).ok())
        .map_or(0, |since| since.as_nanos());

    Ok(format!("{} {modified}", meta.len()))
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
    fn the_secret_is_made_once_and_kept() {
        let base = scratch("secret");
        let dir = DataDir::new(&base);
        dir.prepare("b", &[]).unwrap();

        let secret = dir.secret().unwrap();
        assert_eq!(secret.len(), 64);
        assert_eq!(dir.secret().unwrap(), secret, "kept");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(dir.data().join("secret.key")).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "readable by this user only");
            let mode = fs::metadata(&base).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700, "and so is the whole root");
        }
        // stored plain outside Windows; on Windows encrypted for this user (dpapi:<hex>), never the key itself
        let stored = fs::read_to_string(dir.data().join("secret.key")).unwrap();
        if cfg!(windows) {
            assert!(stored.starts_with("dpapi:") && !stored.contains(&secret), "{stored}");
        } else {
            assert_eq!(stored, secret);
        }

        let set_aside = || {
            let mut kept: Vec<String> = fs::read_dir(dir.data())
                .unwrap()
                .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
                .filter(|name| name.starts_with("secret.key.unreadable-"))
                .map(|name| fs::read_to_string(dir.data().join(name)).unwrap())
                .collect();
            kept.sort();
            kept
        };
        fs::write(dir.data().join("secret.key"), "short").unwrap();
        assert_ne!(dir.secret().unwrap(), "short", "a broken file gets a new key");
        assert_eq!(set_aside(), ["short"], "and is kept, not overwritten");
        std::thread::sleep(std::time::Duration::from_millis(1100)); // the set-aside name has the time in seconds
        fs::write(dir.data().join("secret.key"), "dpapi:zz").unwrap();
        assert_eq!(dir.secret().unwrap().len(), 64, "a blob that does not open gets a new key");
        assert_eq!(set_aside(), ["dpapi:zz", "short"]);
        assert!(!dir.data().join("secret.key.new").exists(), "nothing left over from writing");

        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn hex_round_trips() {
        assert_eq!(from_hex(&to_hex(&[0, 1, 0xab, 0xff])), Some(vec![0, 1, 0xab, 0xff]));
        assert_eq!(from_hex("ABcd"), Some(vec![0xab, 0xcd]));
        assert_eq!(from_hex("abc"), None);
        assert_eq!(from_hex("zz"), None);
    }

    #[test]
    fn random_hex_has_two_characters_per_byte() {
        let hex = random_hex(16).unwrap();
        assert_eq!(hex.len(), 32);
        assert!(hex.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        assert_ne!(hex, random_hex(16).unwrap());
    }

    #[test]
    fn a_new_app_phar_empties_the_opcache_file_cache_and_the_same_one_keeps_it() {
        let base = scratch("app-stamp");
        let dir = DataDir::new(&base);
        dir.prepare("build-1", &[]).unwrap();
        let app = base.join("app.phar");
        fs::write(&app, "one").unwrap();
        let compiled = dir.opcache().join("compiled.bin");

        assert!(!dir.refresh_opcache(&app).unwrap(), "an empty cache: nothing dropped");
        fs::write(&compiled, "x").unwrap();
        assert!(!dir.refresh_opcache(&app).unwrap(), "the same app.phar: kept");
        assert!(compiled.exists());

        fs::write(&app, "two!").unwrap();
        assert!(dir.refresh_opcache(&app).unwrap(), "another size: dropped");
        assert!(!compiled.exists());

        // the same size, copied over later (another modification time)
        fs::write(&compiled, "x").unwrap();
        let later = fs::metadata(&app).unwrap().modified().unwrap() + std::time::Duration::from_secs(5);
        fs::File::options().write(true).open(&app).unwrap().set_modified(later).unwrap();
        assert!(dir.refresh_opcache(&app).unwrap(), "another modification time: dropped");
        assert!(!compiled.exists());
        assert!(dir.opcache().join(APP_STAMP_FILE).is_file());

        // a cache from before the stamp existed: no record, so its code is dropped once
        fs::remove_file(dir.opcache().join(APP_STAMP_FILE)).unwrap();
        fs::write(&compiled, "x").unwrap();
        assert!(dir.refresh_opcache(&app).unwrap(), "no record: dropped");
        assert!(!dir.refresh_opcache(&app).unwrap());

        fs::remove_dir_all(base).unwrap();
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
