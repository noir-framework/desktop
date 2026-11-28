//! The installed files, checked before any of them is loaded (`the plan` E9).
//!
//! `build/scripts/build.sh` writes the SHA-256 of every file the shell loads or runs (`app.phar`, `noirapi.dll` next to
//! the exe, and everything in `php\`: `php8ts.dll`, the extensions and their DLLs) into the app's `build/integrity`, in
//! `sha256sum`'s format (`<hex>  <path>`), and the app compiles that list into its exe (`ShellConfig::sealed`). At
//! launch [`check`]:
//!
//! 1. opens every listed file so that nothing else can change, rename or delete it while the app runs (on Windows the
//!    files are shared for reading only), and keeps them open ([`Sealed`]);
//! 2. hashes each through that handle and compares it with the list;
//! 3. refuses any file in a listed folder that is not on the list, and any DLL in the install dir itself that is not: a
//!    DLL put into `php\` or `php\ext\` would otherwise be loaded (every extension in `ext\`, and Windows looks in
//!    `php\` for DLLs), and one put next to the exe would be found first for any import of that name.
//!
//! The shell loads `noirapi.dll`, and with it PHP, only after that, so a changed file is refused before any of its code
//! runs. Not covered: the exe itself, which holds the list (code signing is for that), and the writable root.
//!
//! History:
//! - CREATED 2026-11-28 from the user's request "we can save the signature into the rust shell. then on startup
//!   before requesting the dll we can hash it" (`the plan` E9).
//! - CHANGES 2026-11-28: DLLs in the install dir itself are checked too (`noirapi.dll` moved next to the exe).

use std::collections::HashSet;
use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read as _};
use std::path::{Component, Path};

use sha2::{Digest as _, Sha256};

/// The files of a build and their SHA-256, as `build.sh` wrote them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    files: Vec<(String, [u8; 32])>,
}

impl Manifest {
    /// `sha256sum` lines (`<64 hex>  <path>`, or ` *<path>`), paths relative to the install dir with `/`. `None` for an
    /// empty list: a build without one (`UNSEALED=1`, the dev loop), which the shell runs unchecked.
    pub fn parse(text: &str) -> Result<Option<Self>, String> {
        let mut files = Vec::new();
        for (n, line) in text.lines().enumerate().filter(|(_, line)| !line.trim().is_empty()) {
            let bad = || format!("integrity list, line {}: {line:?}", n + 1);
            let (hex, path) = line.split_once(' ').ok_or_else(bad)?;
            let path = path.strip_prefix(' ').or_else(|| path.strip_prefix('*')).ok_or_else(bad)?;
            let hash = parse_hex(hex).ok_or_else(bad)?;
            if !is_plain(path) {
                return Err(bad());
            }
            files.push((path.to_string(), hash));
        }

        Ok((!files.is_empty()).then_some(Self { files }))
    }

    /// How many files the list holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.files.len()
    }

    /// Never: an empty list is no manifest ([`Manifest::parse`]).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// The top folders of the listed files (`php`): every file in them must be on the list.
    fn folders(&self) -> HashSet<&str> {
        self.files.iter().filter_map(|(path, _)| path.split_once('/').map(|(top, _)| top)).collect()
    }
}

/// The checked files, held open (so unchangeable) as long as this lives: the shell keeps it until the process ends.
#[derive(Debug)]
pub struct Sealed {
    held: Vec<File>,
}

impl Sealed {
    /// How many files were checked.
    #[must_use]
    pub fn files(&self) -> usize {
        self.held.len()
    }
}

/// Checks the installed files in `install_dir` against `manifest` (the module's steps). The error names the first file
/// that is missing, changed, or not part of the build.
pub fn check(install_dir: &Path, manifest: &Manifest) -> Result<Sealed, String> {
    let mut held = Vec::with_capacity(manifest.files.len());
    for (path, expected) in &manifest.files {
        let full = install_dir.join(path);
        let file = open_held(&full).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => format!("{path} is missing"),
            _ => format!("{path} cannot be opened: {e}"),
        })?;
        let actual = sha256(&file).map_err(|e| format!("{path} cannot be read: {e}"))?;
        if actual != *expected {
            return Err(format!("{path} was changed"));
        }
        held.push(file);
    }

    let listed: HashSet<&str> = manifest.files.iter().map(|(path, _)| path.as_str()).collect();
    for folder in manifest.folders() {
        let mut found = Vec::new();
        files_in(&install_dir.join(folder), folder, &mut found).map_err(|e| format!("reading {folder}: {e}"))?;
        if let Some(stray) = found.iter().find(|path| !listed.contains(path.as_str())) {
            return Err(format!("{stray} is not part of this build"));
        }
    }

    let mut beside = Vec::new();
    for entry in fs::read_dir(install_dir).map_err(|e| format!("reading the install dir: {e}"))? {
        let entry = entry.map_err(|e| format!("reading the install dir: {e}"))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.to_ascii_lowercase().ends_with(".dll") && !entry.path().is_dir() {
            beside.push(name);
        }
    }
    if let Some(stray) = beside.iter().find(|name| !listed.contains(name.as_str())) {
        return Err(format!("{stray} is not part of this build"));
    }

    Ok(Sealed { held })
}

/// Opens a file for reading; on Windows nobody else may write, rename or delete it while the handle is open (readers,
/// PHP and the DLL loader among them, are still let in).
fn open_held(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        const FILE_SHARE_READ: u32 = 0x0000_0001;
        options.share_mode(FILE_SHARE_READ);
    }

    options.open(path)
}

fn sha256(mut file: &File) -> io::Result<[u8; 32]> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }

    Ok(hasher.finalize().into())
}

/// Every file under `dir`, as `prefix/…` with `/`.
fn files_in(dir: &Path, prefix: &str, found: &mut Vec<String>) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = format!("{prefix}/{}", entry.file_name().to_string_lossy());
        if entry.file_type()?.is_dir() {
            files_in(&entry.path(), &name, found)?;
        } else {
            found.push(name);
        }
    }

    Ok(())
}

/// A relative path down from the install dir: no root, no `..`, no `.`.
fn is_plain(path: &str) -> bool {
    !path.is_empty()
        && !path.contains('\\')
        && Path::new(path).components().all(|part| matches!(part, Component::Normal(_)))
}

fn parse_hex(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 || !hex.is_ascii() {
        return None;
    }
    let mut hash = [0u8; 32];
    for (byte, pair) in hash.iter_mut().zip(hex.as_bytes().chunks(2)) {
        *byte = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }

    Some(hash)
}

/// The hash as `sha256sum` prints it.
#[must_use]
pub fn to_hex(hash: &[u8; 32]) -> String {
    hash.iter().fold(String::with_capacity(64), |mut out, byte| {
        let _ = write!(out, "{byte:02x}");
        out
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::random_hex;

    /// An install dir with `app.phar`, `noirapi.dll` and `php/ext/php_a.dll`; the list of those three.
    fn install() -> (std::path::PathBuf, String) {
        let dir = std::env::temp_dir().join(format!("noirapi-integrity-{}", random_hex(8).unwrap()));
        fs::create_dir_all(dir.join("php/ext")).unwrap();
        let mut list = String::new();
        for (path, body) in [("app.phar", "phar"), ("noirapi.dll", "bridge"), ("php/ext/php_a.dll", "ext")] {
            fs::write(dir.join(path), body).unwrap();
            let _ = writeln!(list, "{}  {path}", to_hex(&Sha256::digest(body).into()));
        }
        (dir, list)
    }

    #[test]
    fn the_list_is_read_as_sha256sum_writes_it() {
        let hex = "ab".repeat(32);
        let manifest = Manifest::parse(&format!("{hex}  app.phar\n{hex} *php/php8ts.dll\n\n")).unwrap().unwrap();
        assert_eq!(manifest.len(), 2);
        assert_eq!(manifest.files[1].0, "php/php8ts.dll");
        assert_eq!(to_hex(&manifest.files[0].1), hex);
        assert_eq!(Manifest::parse("").unwrap(), None, "an unsealed build");
        assert_eq!(Manifest::parse(" \n").unwrap(), None);
    }

    #[test]
    fn a_bad_list_is_refused() {
        let hex = "ab".repeat(32);
        assert!(Manifest::parse("abc  app.phar").is_err());
        assert!(Manifest::parse(&format!("{hex}  ../outside.dll")).is_err());
        assert!(Manifest::parse(&format!("{hex}  /etc/passwd")).is_err());
        assert!(Manifest::parse(&format!("{hex}  php\\php8ts.dll")).is_err());
        assert!(Manifest::parse(&format!("{hex}app.phar")).is_err());
    }

    #[test]
    fn the_files_of_the_build_pass_and_stay_held() {
        let (dir, list) = install();
        let sealed = check(&dir, &Manifest::parse(&list).unwrap().unwrap()).unwrap();
        assert_eq!(sealed.files(), 3);
        drop(sealed);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_changed_missing_or_extra_file_is_refused() {
        let (dir, list) = install();
        let manifest = Manifest::parse(&list).unwrap().unwrap();

        fs::write(dir.join("php/ext/php_evil.dll"), "evil").unwrap();
        assert_eq!(check(&dir, &manifest).unwrap_err(), "php/ext/php_evil.dll is not part of this build");
        fs::remove_file(dir.join("php/ext/php_evil.dll")).unwrap();

        fs::write(dir.join("version.DLL"), "planted").unwrap();
        assert_eq!(check(&dir, &manifest).unwrap_err(), "version.DLL is not part of this build");
        fs::remove_file(dir.join("version.DLL")).unwrap();
        fs::write(dir.join("readme.txt"), "not a DLL").unwrap();
        assert!(check(&dir, &manifest).is_ok(), "other files beside the exe are not the build's business");

        fs::write(dir.join("app.phar"), "other").unwrap();
        assert_eq!(check(&dir, &manifest).unwrap_err(), "app.phar was changed");

        fs::remove_file(dir.join("app.phar")).unwrap();
        assert_eq!(check(&dir, &manifest).unwrap_err(), "app.phar is missing");

        fs::remove_dir_all(dir).unwrap();
    }
}
