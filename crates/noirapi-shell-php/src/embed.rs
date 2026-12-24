//! PHP inside the shell's own process: no `php -S`, no port, no child process.
//!
//! [`Php::start`] loads `noirapi.dll` (the shell's native library, `crates/noirapi-php`: for now the SAPI, linked to
//! PHP), starts PHP once on its first request thread, which then starts the others; [`Php::submit`] hands a
//! [`Request`] to whichever thread is free and calls back with its [`Response`].
//!
//! - **Threads**: `threads` on a thread-safe build (Windows' `php8ts.dll`), each with its own PHP globals and all of
//!   them sharing one OPcache; one on an NTS build (Debian's `libphp`, the Linux tests).
//! - **Settings**: `-d` strings ([`default_settings`], then the extensions, then the app's), parsed by PHP's own `-d`
//!   parser, as `php -S` got them before. No php.ini.
//! - **Environment**: `getenv()` answers `CONFIG`, `NOIRAPI_DATA` and the app's env (its secret) from the shell, before
//!   the process environment; none of it is put in the process environment or in `$_SERVER` (Tracy's error pages
//!   print `$_SERVER`).
//! - **Logs**: PHP's errors and one line per request (status, method, URI, time, peak memory, and the wait for a free
//!   thread when it was long, [`WAIT_WORTH_NOTING`]) go to `logs\php.log`;
//!   so does stderr ([`EmbedOptions::stderr_to_log`]), where PHP says why it ends the process itself. A run that ended
//!   without stopping PHP is named in the next run's log. At [`LOG_LIMIT`] the log starts over, and what it held is
//!   kept in `logs\php.older.log`.
//! - **Once per process**: PHP cannot be started a second time in the same process.
//!
//! The exe imports nothing of PHP. [`Php::start`] makes `php\` the DLL search folder (the extensions' DLLs are there),
//! loads `php\php8ts.dll` by its full path ([`EmbedOptions::preload`]), then `noirapi.dll` next to the exe, also by its
//! full path: its import `php8ts.dll` is then the one already loaded, never a DLL of that name found elsewhere (Windows
//! looks in the DLL's own folder, the install dir, first). The shell checks the installed files ([`crate::integrity`])
//! before any of that, so no code of a changed file runs.
//!
//! History:
//! - CREATED 2026-11-28: PHP inside the shell's own process, replacing a `php -S` child process.
//! - CHANGES 2026-11-28: OPcache per install and with a file cache ([`EmbedOptions::all_settings`]): a second install
//!   (another app on the shell, another copy) running at the same time died at start ("Opcode handlers are unusable
//!   due to ASLR": Windows' OPcache memory is named per user and PHP build, so it was shared); later launches load the
//!   compiled code from `temp\opcache` instead of compiling it again.
//! - CHANGES 2026-11-28: PHP is reached through `noirapi.dll`'s table (`ffi::load`) instead of being linked into the
//!   exe, so it is loaded only after the integrity check; `noirapi.dll` next to the exe, `php8ts.dll` preloaded from
//!   `php\`.
//! - CHANGES 2026-12-01: stderr into `php.log`, and a note when the previous run ended without stopping PHP: PHP 8.5
//!   ends the process itself on its hard memory limit and on a fatal error in an extension's request shutdown, and the
//!   window vanished with nothing in the log.
//! - CHANGES 2026-12-01: a request's line says how long it waited for a free thread: with every thread on a slow
//!   export, a click waited half a minute while its line said "12.0 ms".
//! - CHANGES 2026-12-01: PHP's output comes to the shell as it is written ([`Sink`]), past [`SPOOL_AT`] into a file in
//!   `temp\` ([`FileBody`]), and a handed-over file stays a file: a 400 MB export was held in a buffer that doubled as
//!   it grew (up to 512 MB), then copied whole, so twice over at least. The Linux window streams a file body; Windows' reads
//!   it once ([`Response::in_memory`]), as WebView2 takes an answer's bytes in memory.
//! - CHANGES 2026-12-22: `php.log`'s lines have the date, for an app left open for days, and its size a limit within a
//!   run ([`LOG_LIMIT`]): one warning in a loop could fill the disk.
//! - CHANGES 2026-12-24: a request's line in `php.log` leaves out what somebody searched for and what signs them in
//!   ([`logged_uri`]).
//! - CHANGES 2026-12-24: an app whose own PHP is encrypted in `app.phar` runs without OPcache's file cache
//!   ([`EmbedOptions::encrypted_settings`]).

use std::ffi::CString;
use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Read, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

use crate::data::{DataDir, plain};
use crate::files;
use crate::settings::{StartError, bundled_extensions, default_settings};

/// Whether PHP was started in this process (it can be only once).
static STARTED: AtomicBool = AtomicBool::new(false);
/// `logs\php.log`, shared by every request thread and PHP's own log messages.
static LOG: OnceLock<Mutex<LogFile>> = OnceLock::new();

/// How big `php.log` grows before it starts over ([`LogFile::start_over`]).
const LOG_LIMIT: u64 = 10 * 1024 * 1024;
/// The first line of a log that started over: PHP's start is in the part before ([`ended_abruptly`]).
const LOG_CONTINUED: &str = "log: continued; the lines before are in php.older.log";

/// The file of the SAPI and PHP's import in `php\` ([`EmbedOptions::bridge`]).
pub const BRIDGE_FILE: &str = if cfg!(windows) {
    "noirapi.dll"
} else if cfg!(target_os = "macos") {
    "libnoirapi.dylib"
} else {
    "libnoirapi.so"
};

/// The embedded PHP in `php\`, loaded first by its full path ([`EmbedOptions::preload`]).
const PHP_FILE: &str = if cfg!(windows) {
    "php8ts.dll"
} else if cfg!(target_os = "macos") {
    "libphp.dylib"
} else {
    "libphp.so"
};

/// PHP's output past this many bytes goes to a file in `temp\` ([`Sink`]) rather than memory.
pub const SPOOL_AT: usize = 8 * 1024 * 1024;

/// A wait for a free request thread this long goes on the request's line in `php.log`.
const WAIT_WORTH_NOTING: Duration = Duration::from_millis(500);

/// The stack of a request thread: PHP checks the real stack size, and Rust's 2 MB default is small for a framework.
const THREAD_STACK: usize = 16 * 1024 * 1024;

/// How the shell runs the app's PHP.
#[derive(Debug, Clone)]
pub struct EmbedOptions {
    /// the folder of the extensions' DLLs (`libsqlite3.dll`, `libssl-3-x64.dll`, …), made the DLL search folder
    /// (Windows); `None` on Linux
    pub php_dir: Option<PathBuf>,
    /// `noirapi.dll` ([`BRIDGE_FILE`], next to the exe), loaded by this full path after [`EmbedOptions::preload`]
    pub bridge: PathBuf,
    /// libraries loaded by their full paths before the bridge, so its imports are these (`php\php8ts.dll` on Windows)
    pub preload: Vec<PathBuf>,
    /// `extension_dir`; each `php_<name>.dll` in it is loaded
    pub extension_dir: Option<PathBuf>,
    /// the script every request runs: the app's `app.phar` (its stub requires `htdocs/router.php`)
    pub script: PathBuf,
    /// `$_SERVER['DOCUMENT_ROOT']`
    pub docroot: PathBuf,
    /// the writable root (`NOIRAPI_DATA`)
    pub data: DataDir,
    /// the app's config name (`CONFIG`)
    pub config_name: String,
    /// settings after [`default_settings`] and the shell's own (later ones win), e.g. `upload_max_filesize=45M`
    pub settings: Vec<String>,
    /// what `getenv()` answers besides `CONFIG` and `NOIRAPI_DATA`, e.g. the app's secret
    pub env: Vec<(String, String)>,
    /// this start of the shell, random (`NOIRAPI_LAUNCH_ID`): an app tells by it that the app was started again since
    /// a session began, e.g. to ask for the password again (noirapi's `LaunchLock`)
    pub launch_id: String,
    /// request threads on a thread-safe build
    pub threads: usize,
    /// `$_SERVER['SERVER_NAME']` (the window's host: `app.localhost`; `127.0.0.1` on Linux)
    pub host: String,
    /// `$_SERVER['SERVER_PORT']` (80; the loopback port on Linux)
    pub port: u16,
    /// how long starting PHP may take
    pub start_timeout: Duration,
    /// where the files PHP hands over (`X-Noirapi-File`, [`crate::files`]) may be: the writable root's `data\` and
    /// `temp\`
    pub file_roots: Vec<PathBuf>,
    /// the process's working directory while PHP runs (PHP's `getcwd()`, relative paths): the writable root, as it was
    /// for `php -S`; `None` leaves it
    pub cwd: Option<PathBuf>,
    /// stderr (the process's, PHP's and the shell's) appended to `php.log`: PHP writes there just before it ends the
    /// process itself ("Hard memory limit of … exhausted", `_exit`), and a Windows app has no console to show it.
    /// On in an app; a test process keeps its own stderr.
    pub stderr_to_log: bool,
}

impl EmbedOptions {
    /// The layout of an installed app: `<install>\noirapi.dll` (next to the exe), `<install>\php\` (`php8ts.dll`, the
    /// extensions' DLLs), `<install>\php\ext\`, `<install>\app.phar`. On Linux `libnoirapi.so`, `php/libphp.so`,
    /// `php/ext/<name>.so` and the libraries they load in `php/lib/`; on macOS `libnoirapi.dylib` and
    /// `php/libphp.dylib`.
    #[must_use]
    pub fn bundled(install_dir: &Path, data: DataDir, config_name: &str) -> Self {
        let install_dir = plain(install_dir);
        let php_dir = install_dir.join("php");

        let file_roots = vec![data.data(), data.temp()];
        let cwd = Some(data.base().to_path_buf());

        Self {
            bridge: install_dir.join(BRIDGE_FILE),
            // the app's own PHP, by its full path, before the bridge: the bridge's import (php8ts.dll; libphp.so, matched
            // by its soname; libphp.dylib by its install name, @loader_path/php/) is then this one, never a library of
            // that name found elsewhere
            preload: vec![php_dir.join(PHP_FILE)],
            php_dir: Some(php_dir.clone()),
            extension_dir: Some(php_dir.join("ext")),
            script: install_dir.join("app.phar"),
            docroot: install_dir,
            data,
            config_name: config_name.to_string(),
            settings: Vec::new(),
            env: Vec::new(),
            launch_id: launch_id(),
            threads: 4,
            host: "app.localhost".to_string(),
            port: 80,
            start_timeout: Duration::from_secs(20),
            file_roots,
            cwd,
            stderr_to_log: true,
        }
    }

    /// `php.log` in the writable root's `logs\`.
    #[must_use]
    pub fn log_file(&self) -> PathBuf {
        self.data.logs().join("php.log")
    }

    /// Every setting PHP starts with, in order (PHP keeps the last of a name): the shell's defaults, the extensions,
    /// the writable folders, OPcache's place, the CA bundle for https ([`crate::settings::ca_bundle`]), the app's.
    ///
    /// OPcache, on Windows, keeps its memory in a mapping named per user and PHP build, so two installs running at once
    /// (two apps on the shell, two copies of one) would find each other's, mapped at another address, and PHP stops
    /// ("Opcode handlers are unusable due to ASLR"). So each install has its own (`opcache.cache_id`, from its install
    /// and data folders): the same install started twice shares it, as php-fpm's workers would. Should a mapping still
    /// not fit, `opcache.file_cache_fallback` uses the file cache instead of stopping. The file cache
    /// (`opcache.file_cache`, `temp\opcache`) also serves every launch after the first: the compiled code is loaded,
    /// not compiled again; a new build empties `temp\`, and a new app.phar `temp\opcache`
    /// ([`DataDir::refresh_opcache`]), so it never holds another build's code.
    #[must_use]
    pub fn all_settings(&self) -> Vec<String> {
        let mut settings = default_settings();
        if let Some(dir) = &self.extension_dir {
            settings.push(path_setting("extension_dir", dir));
            settings.extend(bundled_extensions(dir).into_iter().map(|name| format!("extension={name}")));
        }
        let temp = self.data.temp();
        settings.push(path_setting("upload_tmp_dir", &temp));
        settings.push(path_setting("sys_temp_dir", &temp));
        settings.push(path_setting("opcache.file_cache", &self.data.opcache()));
        if cfg!(windows) {
            settings.push(format!("opcache.cache_id={}", self.cache_id()));
            settings.push("opcache.file_cache_fallback=1".to_string());
        }
        if let Some(ca) = crate::settings::ca_bundle(self.php_dir.as_deref(), cfg!(windows), Path::is_file) {
            settings.push(path_setting("curl.cainfo", &ca));
            if !cfg!(windows) {
                settings.push(path_setting("openssl.cafile", &ca));
            }
        }
        settings.extend(self.settings.iter().cloned());

        settings
    }

    /// After [`Self::all_settings`], for an app whose own PHP is encrypted in `app.phar` (`noirapi.dll` then holds its
    /// key): no file cache, whose compiled code would lie in `temp\opcache` with every string and comment of the source
    /// readable. So each launch compiles again, in memory. Without the file cache there is nothing to fall back on
    /// should Windows not map a second copy's shared memory where the first has it, so each start has its own.
    #[must_use]
    pub fn encrypted_settings(&self) -> Vec<String> {
        let mut settings = vec!["opcache.file_cache=".to_string()];
        if cfg!(windows) {
            settings.push(format!("opcache.cache_id={}", self.launch_id));
            settings.push("opcache.file_cache_fallback=0".to_string());
        }

        settings
    }

    /// This install's OPcache name ([`Self::all_settings`]): FNV-1a of its install and data folders (case-insensitive,
    /// as Windows paths are), 16 hex digits.
    #[must_use]
    pub fn cache_id(&self) -> String {
        let key = format!("{}|{}", self.docroot.display(), self.data.base().display()).to_lowercase();
        let hash = key
            .bytes()
            .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3));

        format!("{hash:016x}")
    }

    /// What `getenv()` answers: `CONFIG`, `NOIRAPI_DATA`, an empty `NOIRAPI_ROOT` (the code root is the archive, never
    /// a stray variable of the PC), `NOIRAPI_LAUNCH_ID`, then the app's.
    #[must_use]
    pub fn environment(&self) -> Vec<(String, String)> {
        let mut env = vec![
            ("CONFIG".to_string(), self.config_name.clone()),
            ("NOIRAPI_DATA".to_string(), self.data.base().display().to_string()),
            ("NOIRAPI_ROOT".to_string(), String::new()),
            ("NOIRAPI_LAUNCH_ID".to_string(), self.launch_id.clone()),
        ];
        env.extend(self.env.iter().cloned());

        env
    }
}

/// A path setting, quoted: PHP's INI parser takes `(`, `)`, `&`, `|`, `!`, `~`, `^` and `{}` in an unquoted value for
/// an expression, so an install folder named after a product like "Acme (Beta)", or a Windows user name with such a
/// character, silently gave PHP a wrong `extension_dir` (no extension loaded). Windows paths hold no `"`.
fn path_setting(name: &str, path: &Path) -> String {
    format!("{name}=\"{}\"", path.display())
}

/// A new random id for this start of the shell (16 bytes as hex). Should the OS have no random bytes, the time and the
/// process id still tell one start from the next.
fn launch_id() -> String {
    crate::data::random_hex(16).unwrap_or_else(|_| {
        let nanos = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        format!("{nanos:x}{:x}", std::process::id())
    })
}

/// A request for the app, as the window sent it.
#[derive(Debug, Clone, Default)]
pub struct Request {
    pub method: String,
    /// path and query, e.g. `/admin/?x=1`
    pub uri: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    /// A `GET` with no headers.
    #[must_use]
    pub fn get(uri: &str) -> Self {
        Self { method: "GET".to_string(), uri: uri.to_string(), ..Self::default() }
    }

    /// The first header of that name (case-insensitive).
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
    }
}

/// What PHP answered.
#[derive(Debug, Clone, Default)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    /// the body, when it is in memory; empty when it is a [`FileBody`]
    pub body: Vec<u8>,
    /// the body, when it is a file: PHP's output past [`SPOOL_AT`], or a file PHP handed over ([`crate::files`])
    pub file: Option<FileBody>,
    /// `memory_get_peak_usage()` of the request
    pub peak_memory: usize,
}

/// A body read from an open file: `len` bytes from `start`. The handle is the one the shell checked or wrote, so the
/// bytes are of that version of the file; a spooled answer's file has no name any more (deleted once opened) and goes
/// with its last handle.
#[derive(Debug, Clone)]
pub struct FileBody {
    pub file: Arc<File>,
    pub start: u64,
    pub len: u64,
}

impl FileBody {
    /// Its bytes; `UnexpectedEof` if the file has fewer now (cut while it was open).
    pub fn read_all(&self) -> io::Result<Vec<u8>> {
        let mut body = Vec::with_capacity(usize::try_from(self.len).unwrap_or(0));
        self.reader().read_to_end(&mut body)?;

        Ok(body)
    }

    /// A reader over its bytes, for a body sent as it is read (Linux); it ends with `UnexpectedEof` if the file has
    /// fewer bytes than [`FileBody::len`] now.
    #[must_use]
    pub fn reader(&self) -> FileReader {
        FileReader { file: Arc::clone(&self.file), at: self.start, end: self.start + self.len }
    }
}

/// [`FileBody::reader`]: reads at its own offset, so other readers of the same handle do not move it.
#[derive(Debug)]
pub struct FileReader {
    file: Arc<File>,
    at: u64,
    end: u64,
}

impl Read for FileReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = usize::try_from(self.end - self.at).unwrap_or(usize::MAX);
        let want = buf.len().min(left);
        let Some(buf) = buf.get_mut(..want).filter(|buf| !buf.is_empty()) else { return Ok(0) };
        #[cfg(unix)]
        let n = std::os::unix::fs::FileExt::read_at(&*self.file, buf, self.at)?;
        #[cfg(windows)]
        let n = std::os::windows::fs::FileExt::seek_read(&*self.file, buf, self.at)?;
        if n == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "the file is shorter than when it was opened"));
        }
        self.at += n as u64;

        Ok(n)
    }
}

impl Response {
    /// The first header of that name (case-insensitive).
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
    }

    /// A plain-text answer from the shell itself (PHP could not run the request).
    #[must_use]
    pub fn text(status: u16, text: &str) -> Self {
        Self {
            status,
            headers: vec![("Content-Type".to_string(), "text/plain; charset=utf-8".to_string())],
            body: text.as_bytes().to_vec(),
            file: None,
            peak_memory: 0,
        }
    }

    /// The answer with its whole body in [`Response::body`]: a [`FileBody`] is read. A file cut while it was open is
    /// a 503, never a short body.
    #[must_use]
    pub fn in_memory(mut self) -> Self {
        let Some(file) = self.file.take() else { return self };
        match file.read_all() {
            Ok(body) => Self { body, ..self },
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
                Self::text(503, "The file changed while it was sent: try again.")
            }
            Err(e) => Self::text(500, &format!("The answer could not be read: {e}")),
        }
    }
}

/// PHP's output as it comes ([`ffi::handle`]): in memory up to [`SPOOL_AT`], then all of it in a file in `dir`
/// (`temp\`), deleted as soon as it is open, so nothing is left behind whatever happens.
struct Sink {
    dir: PathBuf,
    memory: Vec<u8>,
    spool: Option<BufWriter<File>>,
    len: u64,
    error: Option<io::Error>,
}

impl Sink {
    fn new(dir: &Path) -> Self {
        Self { dir: dir.to_path_buf(), memory: Vec::new(), spool: None, len: 0, error: None }
    }

    fn write(&mut self, data: &[u8]) {
        if self.error.is_some() {
            return;
        }
        if self.spool.is_none() && self.memory.len() + data.len() > SPOOL_AT {
            match spool_file(&self.dir).and_then(|file| {
                let mut spool = BufWriter::with_capacity(1024 * 1024, file);
                spool.write_all(&self.memory)?;
                Ok(spool)
            }) {
                Ok(spool) => {
                    self.memory = Vec::new();
                    self.spool = Some(spool);
                }
                Err(e) => {
                    self.error = Some(e);
                    return;
                }
            }
        }
        let written = if let Some(spool) = &mut self.spool {
            spool.write_all(data)
        } else {
            self.memory.extend_from_slice(data);
            Ok(())
        };
        match written {
            Ok(()) => self.len += data.len() as u64,
            Err(e) => self.error = Some(e),
        }
    }

    /// The body: in memory, or the spooled file.
    fn finish(self) -> io::Result<(Vec<u8>, Option<FileBody>)> {
        if let Some(e) = self.error {
            return Err(e);
        }
        let Some(spool) = self.spool else { return Ok((self.memory, None)) };
        let file = spool.into_inner().map_err(io::IntoInnerError::into_error)?;

        Ok((Vec::new(), Some(FileBody { file: Arc::new(file), start: 0, len: self.len })))
    }
}

/// A new file in `dir` for one answer, open to write and read, and deleted at once: the open handle keeps it (Windows:
/// the shell's files are opened with delete sharing), and it goes when the handle does, even if the app is killed.
fn spool_file(dir: &Path) -> io::Result<File> {
    let path = dir.join(format!("answer-{}.tmp", crate::data::random_hex(8)?));
    let file = OpenOptions::new().read(true).write(true).create_new(true).open(&path)?;
    let _ = fs::remove_file(&path);

    Ok(file)
}

type Reply = Box<dyn FnOnce(Response) + Send>;

struct Job {
    request: Request,
    reply: Reply,
    /// a service's request ([`crate::service`]): in `php.log` only when it fails
    quiet: bool,
    /// when it was queued: the wait for a free thread is not the request's own time
    queued: Instant,
}

/// What every request needs from the options, shared by the threads.
#[derive(Debug)]
struct Site {
    script: CString,
    docroot: String,
    host: String,
    port: u16,
    file_roots: Vec<PathBuf>,
    /// where answers past [`SPOOL_AT`] go: `temp\`
    spool_dir: PathBuf,
}

/// The running PHP. Dropping it stops PHP (after the requests in flight).
pub struct Php {
    jobs: Option<mpsc::Sender<Job>>,
    main: Option<JoinHandle<()>>,
    threads: usize,
}

impl std::fmt::Debug for Php {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Php").field("threads", &self.threads).finish_non_exhaustive()
    }
}

impl Php {
    /// Loads `noirapi.dll`, starts PHP and its request threads. Fails when the archive or PHP is missing, PHP does not
    /// start, or PHP was already started in this process. Check the installed files first ([`crate::integrity`]).
    pub fn start(options: &EmbedOptions) -> Result<Self, StartError> {
        let log_file = options.log_file();
        let fail = |message: String| StartError { message, log: log_file.clone() };

        if !options.script.is_file() {
            return Err(fail(format!("{} is missing: reinstall the app.", options.script.display())));
        }
        if STARTED.swap(true, Ordering::SeqCst) {
            return Err(fail("PHP was already started in this process.".to_string()));
        }
        open_log(&options.data, &log_file).map_err(|e| fail(format!("creating the log: {e}")))?;
        // OPcache's file cache must exist, or OPcache turns it off (DataDir::prepare makes it too), and it must not
        // hold another app.phar's code: OPcache would run that instead (refresh_opcache)
        let opcache = options.data.opcache();
        let dropped = options
            .data
            .refresh_opcache(&options.script)
            .map_err(|e| fail(format!("preparing {}: {e}", opcache.display())))?;
        if dropped {
            log("OPcache: the app changed since its code was compiled; compiling it again");
        }
        if let Some(dir) = &options.php_dir {
            ffi::use_dll_dir(dir).map_err(fail)?;
        }
        for library in &options.preload {
            ffi::preload(library).map_err(fail)?;
        }
        let api = ffi::load(&options.bridge).map_err(fail)?;
        // before PHP starts, so what it prints while starting is kept too; the app runs without it if it fails
        if options.stderr_to_log
            && let Err(e) = ffi::stderr_to(api, &log_file)
        {
            log(&format!("stderr stays where it was: {e}"));
        }
        // before PHP starts: a thread-safe PHP takes each thread's working directory from the process's
        if let Some(dir) = &options.cwd {
            std::env::set_current_dir(dir).map_err(|e| fail(format!("working directory {}: {e}", dir.display())))?;
        }

        let mut settings = options.all_settings();
        if ffi::has_source_key(api) {
            settings.extend(options.encrypted_settings());
        }
        let settings = cstrings(&settings).map_err(fail)?;
        let env: Vec<(CString, Vec<u8>)> = options
            .environment()
            .into_iter()
            .map(|(name, value)| Ok((cstring(&name)?, value.into_bytes())))
            .collect::<Result<_, String>>()
            .map_err(fail)?;
        let site = Arc::new(Site {
            script: cstring(&options.script.display().to_string()).map_err(fail)?,
            docroot: options.docroot.display().to_string(),
            host: options.host.clone(),
            port: options.port,
            file_roots: options.file_roots.clone(),
            spool_dir: options.data.temp(),
        });
        let threads = if ffi::is_zts(api) { options.threads.max(1) } else { 1 };

        let (jobs, queue) = mpsc::channel::<Job>();
        let queue = Arc::new(Mutex::new(queue));
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
        let main = thread::Builder::new()
            .name("php-0".to_string())
            .stack_size(THREAD_STACK)
            .spawn(move || {
                if let Err(e) = ffi::startup(api, &settings, &env, threads) {
                    let _ = ready_tx.send(Err(e));
                    return;
                }
                let workers: Vec<JoinHandle<()>> = (1..threads)
                    .filter_map(|n| {
                        let queue = Arc::clone(&queue);
                        let site = Arc::clone(&site);
                        thread::Builder::new()
                            .name(format!("php-{n}"))
                            .stack_size(THREAD_STACK)
                            .spawn(move || {
                                ffi::thread_start(api);
                                serve(api, &queue, &site);
                                ffi::thread_end(api);
                            })
                            .ok()
                    })
                    .collect();
                let _ = ready_tx.send(Ok(()));
                serve(api, &queue, &site);
                for worker in workers {
                    let _ = worker.join();
                }
                log("PHP request threads ended");
                ffi::shutdown(api);
            })
            .map_err(|e| fail(format!("starting PHP's thread: {e}")))?;

        match ready_rx.recv_timeout(options.start_timeout) {
            Ok(Ok(())) => {
                log(&format!("PHP started: {threads} request thread(s)"));
                Ok(Self { jobs: Some(jobs), main: Some(main), threads })
            }
            Ok(Err(e)) => Err(fail(e)),
            Err(_) => Err(fail(format!("PHP did not start within {} s.", options.start_timeout.as_secs()))),
        }
    }

    /// How many requests run at once.
    #[must_use]
    pub fn threads(&self) -> usize {
        self.threads
    }

    /// Queues a request from the window; `reply` is called on a PHP thread with the answer (a 503 if PHP has
    /// stopped). A big body comes as a [`FileBody`] ([`Response::file`]): send it from there, or take
    /// [`Response::in_memory`]. A [`crate::service::SHELL_HEADER`] in it is taken out: only the shell's services send that.
    pub fn submit(&self, mut request: Request, reply: impl FnOnce(Response) + Send + 'static) {
        request.headers.retain(|(name, _)| !crate::service::is_shell_header(name));
        self.queue(Job { request, reply: Box::new(reply), quiet: false, queued: Instant::now() });
    }

    /// A service's request, with its [`crate::service::SHELL_HEADER`], waited for; in `php.log` only when it fails.
    pub(crate) fn call_from_shell(&self, request: Request) -> Response {
        let (tx, rx) = mpsc::channel();
        let reply = move |response| {
            let _ = tx.send(response);
        };
        self.queue(Job { request, reply: Box::new(reply), quiet: true, queued: Instant::now() });
        rx.recv().map_or_else(|_| Response::text(500, "PHP did not answer."), Response::in_memory)
    }

    fn queue(&self, job: Job) {
        let Some(jobs) = &self.jobs else {
            (job.reply)(Response::text(503, "The app is stopping."));
            return;
        };
        if let Err(mpsc::SendError(job)) = jobs.send(job) {
            (job.reply)(Response::text(503, "The app is stopping."));
        }
    }

    /// Runs a request and waits for the answer, its whole body in memory ([`Response::in_memory`]).
    #[must_use]
    pub fn call(&self, request: Request) -> Response {
        let (tx, rx) = mpsc::channel();
        self.submit(request, move |response| {
            let _ = tx.send(response);
        });
        rx.recv().map_or_else(|_| Response::text(500, "PHP did not answer."), Response::in_memory)
    }

    /// Requests `paths` once, so OPcache compiles the code while the window is still starting. Best effort.
    pub fn warm_up(&self, paths: &[&str]) {
        for path in paths {
            let _ = self.call(Request::get(path));
        }
    }
}

impl Drop for Php {
    fn drop(&mut self) {
        // the threads end when the queue closes; PHP shuts down on the first one
        log("PHP stopping");
        drop(self.jobs.take());
        if let Some(main) = self.main.take() {
            let _ = main.join();
        }
        log("PHP stopped");
    }
}

/// A line in `logs\php.log` from the shell itself (e.g. its exit).
pub fn note(message: &str) {
    log(message);
}

/// A request thread: takes the next job until the queue closes.
fn serve(api: &ffi::Api, queue: &Mutex<mpsc::Receiver<Job>>, site: &Site) {
    loop {
        let job = queue.lock().unwrap_or_else(PoisonError::into_inner).recv();
        let Ok(job) = job else { return };
        let started = Instant::now();
        let response = hand_over(run(api, site, &job.request), &job.request, site);
        if !job.quiet || response.status >= 400 {
            log(&request_line(&job, &response, started.elapsed(), started - job.queued));
        }
        (job.reply)(response);
    }
}

/// A request's line in `php.log`: status, method, URI, its own time, peak memory, and the wait before a thread took
/// it, when that was [`WAIT_WORTH_NOTING`].
fn request_line(job: &Job, response: &Response, ran: Duration, waited: Duration) -> String {
    let mut line = format!(
        "{} {} {}{} {:.1} ms, peak {:.1} MB",
        response.status,
        job.request.method,
        logged_uri(&job.request.uri),
        if job.quiet { " (service)" } else { "" },
        ran.as_secs_f64() * 1000.0,
        mb(response.peak_memory),
    );
    if waited >= WAIT_WORTH_NOTING {
        let _ = write!(line, ", waited {:.1} s for a free thread", waited.as_secs_f64());
    }

    line
}

/// `uri` for `php.log`, which users send with a question: of the parameters the names, and the values only of short
/// numbers (a page, an id). Any other may be what somebody searched for, a client's name or number, or sign them in (an
/// OAuth `code`, a password reset's `token`), and a code sent by mail is a short number too. A long part of the path (the
/// token of a sign-in link) is cut to its first characters.
fn logged_uri(uri: &str) -> String {
    const EXACT: [&str; 4] = ["code", "state", "sig", "pin"];
    const PART: [&str; 8] = ["token", "secret", "passw", "key", "auth", "signature", "session", "otp"];
    let (path, query) = uri.split_once('?').map_or((uri, None), |(path, query)| (path, Some(query)));
    let path: Vec<String> = path
        .split('/')
        .map(|part| {
            // a file's name has a dot (an asset with its hash)
            if part.len() >= 20 && !part.contains('.') && part.bytes().any(|b| b.is_ascii_digit()) {
                part.chars().take(4).chain("***".chars()).collect()
            } else {
                part.to_string()
            }
        })
        .collect();
    let path = path.join("/");
    let Some(query) = query else { return path };
    let shown: Vec<String> = query
        .split('&')
        .map(|pair| {
            let Some((name, value)) = pair.split_once('=') else {
                // no name, so perhaps all of it a value
                return if pair.len() < 20 { pair.to_string() } else { "***".to_string() };
            };
            let lower = name.to_ascii_lowercase();
            let number = value.len() <= 6 && value.bytes().all(|b| b.is_ascii_digit());
            let signs_in = EXACT.contains(&lower.as_str()) || PART.iter().any(|p| lower.contains(p));
            // a name written with % signs is not looked into: its value goes too
            if number && !signs_in && !lower.contains('%') { pair.to_string() } else { format!("{name}=***") }
        })
        .collect();

    format!("{path}?{}", shown.join("&"))
}

#[allow(clippy::cast_precision_loss)] // megabytes for a log line
fn mb(bytes: usize) -> f64 {
    bytes as f64 / 1_048_576.0
}

/// The file PHP named in `X-Noirapi-File`, if it named one ([`files::resolve`]); a refusal is logged.
fn hand_over(response: Response, request: &Request, site: &Site) -> Response {
    let named = response.header(files::HEADER).map(String::from);
    files::resolve(response, request, &site.file_roots).unwrap_or_else(|(refused, why)| {
        log(&format!("{} refused ({why:?}): {}", files::HEADER, named.unwrap_or_default()));
        refused
    })
}

/// One request on this thread.
fn run(api: &ffi::Api, site: &Site, request: &Request) -> Response {
    let Some(prepared) = Prepared::new(site, request) else {
        return Response::text(400, "Bad request");
    };

    let mut sink = Sink::new(&site.spool_dir);
    let response = match ffi::handle(api, &prepared, &request.body, &mut sink) {
        Ok(response) => response,
        Err(shells) => return shells,
    };
    match sink.finish() {
        Ok((body, file)) => Response { body, file, ..response },
        Err(e) => {
            log(&format!("{} {}: the answer could not be kept: {e}", request.method, logged_uri(&request.uri)));
            Response::text(500, "The answer could not be kept: see logs\\php.log")
        }
    }
}

/// A request as C strings, alive while PHP runs it.
struct Prepared {
    method: CString,
    uri: CString,
    query: CString,
    content_type: Option<CString>,
    cookie: Option<CString>,
    script: CString,
    server: Vec<(CString, Vec<u8>)>,
}

impl Prepared {
    fn new(site: &Site, request: &Request) -> Option<Self> {
        let method = request.method.to_ascii_uppercase();
        let (path, query) = request.uri.split_once('?').unwrap_or((request.uri.as_str(), ""));
        let content_type = request.header("Content-Type").map(String::from);
        let cookie = request.header("Cookie").map(String::from);

        let mut server: Vec<(String, String)> = vec![
            ("REQUEST_METHOD".into(), method.clone()),
            ("REQUEST_URI".into(), request.uri.clone()),
            ("QUERY_STRING".into(), query.to_string()),
            ("SCRIPT_FILENAME".into(), site.script.to_string_lossy().into_owned()),
            ("SCRIPT_NAME".into(), path.to_string()),
            ("PHP_SELF".into(), path.to_string()),
            ("DOCUMENT_ROOT".into(), site.docroot.clone()),
            ("SERVER_SOFTWARE".into(), "noirapi-shell".into()),
            ("SERVER_PROTOCOL".into(), "HTTP/1.1".into()),
            ("SERVER_NAME".into(), site.host.clone()),
            ("SERVER_ADDR".into(), "127.0.0.1".into()),
            ("SERVER_PORT".into(), site.port.to_string()),
            ("REMOTE_ADDR".into(), "127.0.0.1".into()),
            ("REMOTE_PORT".into(), "0".into()),
        ];
        if let Some(content_type) = &content_type {
            server.push(("CONTENT_TYPE".into(), content_type.clone()));
        }
        if !request.body.is_empty() || request.header("Content-Length").is_some() {
            server.push(("CONTENT_LENGTH".into(), request.body.len().to_string()));
        }
        // the first Host only: PHP keeps the last of a name, and the shell checked the first (`Request::header`)
        let mut host_seen = false;
        for (name, value) in &request.headers {
            if name.eq_ignore_ascii_case("Host") && std::mem::replace(&mut host_seen, true) {
                continue;
            }
            if let Some(key) = server_key(name) {
                server.push((key, value.clone()));
            }
        }

        Some(Self {
            method: CString::new(method).ok()?,
            uri: CString::new(request.uri.as_str()).ok()?,
            query: CString::new(query).ok()?,
            content_type: content_type.map(CString::new).transpose().ok()?,
            cookie: cookie.map(CString::new).transpose().ok()?,
            script: site.script.clone(),
            server: server
                .into_iter()
                .map(|(name, value)| Some((CString::new(name).ok()?, value.into_bytes())))
                .collect::<Option<_>>()?,
        })
    }
}

/// `HTTP_<NAME>` for a request header, as a web server sets it; `None` for the ones PHP gets otherwise
/// (`Content-Type`, `Content-Length`), `Proxy` (httpoxy) and names that are not plain tokens.
fn server_key(name: &str) -> Option<String> {
    if name.eq_ignore_ascii_case("Content-Type")
        || name.eq_ignore_ascii_case("Content-Length")
        || name.eq_ignore_ascii_case("Proxy")
        || name.is_empty()
        || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return None;
    }

    Some(format!("HTTP_{}", name.to_ascii_uppercase().replace('-', "_")))
}

/// `Name: value` lines into pairs (lines without a colon are dropped).
fn parse_headers(raw: &[u8]) -> Vec<(String, String)> {
    String::from_utf8_lossy(raw)
        .lines()
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_string(), value.trim().to_string()))
        .collect()
}

fn cstring(text: &str) -> Result<CString, String> {
    CString::new(text).map_err(|_| format!("a NUL byte in {text:?}"))
}

fn cstrings(texts: &[String]) -> Result<Vec<CString>, String> {
    texts.iter().map(|text| cstring(text)).collect()
}

/// Opens `logs\php.log` for this run, keeping the previous run's next to it; if that run ended without stopping PHP
/// ([`ended_abruptly`]), the new log says so first.
fn open_log(data: &DataDir, file: &Path) -> std::io::Result<()> {
    fs::create_dir_all(data.logs())?;
    let mut previous_end = None;
    if file.exists() {
        let previous = data.logs().join("php.previous.log");
        if fs::rename(file, &previous).is_ok() {
            previous_end = fs::read(&previous).ok().and_then(|text| ended_abruptly(&String::from_utf8_lossy(&text)));
        }
    }
    let handle = OpenOptions::new().create(true).append(true).open(file)?;
    let _ = LOG.set(Mutex::new(LogFile { file: handle, path: file.to_path_buf(), limit: LOG_LIMIT }));
    if let Some(last) = previous_end {
        log(&format!(
            "the previous run ended without stopping PHP (a crash, or the process was ended): see php.previous.log; \
             its last line: {last}"
        ));
    }

    Ok(())
}

/// A run's `php.log`: `Some(its last line)` if PHP started and the run then ended without a word of it, neither
/// [`Php`]'s "PHP stopped" nor one of the shell's "exit: …" notes. That is a crash, PHP's own `_exit` (its last words
/// are the line, from stderr), or the process killed from outside.
fn ended_abruptly(log: &str) -> Option<String> {
    let started = log.lines().any(|line| line.contains("] PHP started:") || line.ends_with(LOG_CONTINUED));
    let ended = log.lines().any(|line| line.ends_with("] PHP stopped") || line.contains("] exit: "));
    if !started || ended {
        return None;
    }
    let last = log.lines().rev().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default();

    Some(last.chars().take(300).collect())
}

/// One line in `php.log`, with the date and time (UTC).
fn log(message: &str) {
    let Some(log) = LOG.get() else { return };
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    log.lock().unwrap_or_else(PoisonError::into_inner).line(now, message);
}

/// `php.log`, open for appending.
struct LogFile {
    file: File,
    path: PathBuf,
    /// the size at which it starts over
    limit: u64,
}

impl LogFile {
    /// Appends a line of `now` (seconds since 1970).
    fn line(&mut self, now: u64, message: &str) {
        // the file's own size: PHP's stderr goes to it too
        let size = self.file.metadata().map_or(0, |meta| meta.len());
        if size >= self.limit {
            match self.start_over() {
                Ok(()) => {
                    let _ = writeln!(self.file, "[{}] {LOG_CONTINUED}", timestamp(now));
                }
                // it goes on as it is, and tries again only after as much again, not at every line
                Err(_) => self.limit = size + LOG_LIMIT,
            }
        }
        let _ = writeln!(self.file, "[{}] {}", timestamp(now), message.trim_end());
    }

    /// Keeps what the log holds in `php.older.log` (the one there goes) and empties it. Copied, not renamed: stderr
    /// has the file open too, and on Windows a file the C runtime holds cannot be renamed. Both append, so both write
    /// on at the new end.
    fn start_over(&self) -> io::Result<()> {
        fs::copy(&self.path, self.path.with_file_name("php.older.log"))?;
        // a handle of its own: Windows does not let one opened for appending cut the file
        OpenOptions::new().write(true).open(&self.path)?.set_len(0)
    }
}

/// `seconds` since 1970 as `YYYY-MM-DD HH:MM:SS` (UTC).
fn timestamp(seconds: u64) -> String {
    // the civil date of a day number: years counted from March, so a leap day ends its year; 400 years have 146,097 days
    let days = seconds / 86_400 + 719_468;
    let (era, day) = (days / 146_097, days % 146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let date = day - (153 * month + 2) / 5 + 1;
    let (year, month) = (era * 400 + year + u64::from(month >= 10), if month < 10 { month + 3 } else { month - 9 });

    format!("{year:04}-{month:02}-{date:02} {:02}:{:02}:{:02}", seconds / 3600 % 24, seconds / 60 % 60, seconds % 60)
}

/// The calls into `noirapi.dll` (`crates/noirapi-php`: `csrc/sapi.c` and PHP): the only unsafe code of the crate,
/// each call with why it is sound.
#[allow(unsafe_code)]
mod ffi {
    use std::ffi::{CString, c_char, c_int, c_void};
    use std::path::Path;
    use std::ptr;

    use super::{Prepared, Response, Sink, log, parse_headers};

    #[repr(C)]
    struct Pair {
        name: *const c_char,
        value: *const c_char,
        value_len: usize,
    }

    #[repr(C)]
    struct RawRequest {
        method: *const c_char,
        uri: *const c_char,
        query: *const c_char,
        content_type: *const c_char,
        cookie: *const c_char,
        script: *const c_char,
        body: *const u8,
        body_len: usize,
        server: *const Pair,
        server_len: usize,
        write: WriteFn,
        write_context: *mut c_void,
    }

    #[repr(C)]
    struct RawResponse {
        status: c_int,
        headers: *mut c_char,
        headers_len: usize,
        peak_memory: usize,
        out_of_memory: c_int,
    }

    type WriteFn = extern "C" fn(*mut c_void, *const c_char, usize) -> c_int;

    /// The body as PHP writes it (`nsp_ub_write`), into the [`Sink`] [`handle`] passed.
    extern "C" fn write(context: *mut c_void, data: *const c_char, len: usize) -> c_int {
        if context.is_null() || data.is_null() || len == 0 {
            return 0;
        }
        // SAFETY: `context` is the `&mut Sink` handle() put in the request, alive and not otherwise used until
        // (api.handle) returns, and PHP writes from the thread running that call; `data` holds `len` bytes for the call
        let (sink, data) =
            unsafe { (&mut *context.cast::<Sink>(), std::slice::from_raw_parts(data.cast::<u8>(), len)) };
        sink.write(data);
        0
    }

    type LogFn = extern "C" fn(*const c_char, usize);

    /// The version of [`Api`] this shell speaks: `crates/noirapi-php`'s `ABI`.
    const ABI: u32 = 4;

    /// The table `noirapi_php_open()` returns: `crates/noirapi-php`'s `Api`, field for field (the structs as `sapi.c`
    /// declares them).
    #[repr(C)]
    pub struct Api {
        abi: u32,
        is_zts: unsafe extern "C" fn() -> c_int,
        startup: unsafe extern "C" fn(*const *const c_char, usize, *const Pair, usize, c_int, LogFn) -> c_int,
        thread_start: unsafe extern "C" fn(),
        thread_end: unsafe extern "C" fn(),
        handle: unsafe extern "C" fn(*const RawRequest, *mut RawResponse) -> c_int,
        response_free: unsafe extern "C" fn(*mut RawResponse),
        shutdown: unsafe extern "C" fn(),
        stderr_to: unsafe extern "C" fn(*const c_void) -> c_int,
        has_source_key: unsafe extern "C" fn() -> c_int,
    }

    type Open = unsafe extern "C" fn() -> *const Api;

    /// Loads a library by its full path and keeps it loaded (`php8ts.dll`, before the bridge imports it by name).
    pub fn preload(path: &Path) -> Result<(), String> {
        if !path.is_file() {
            return Err(format!("{} is missing: reinstall the app.", path.display()));
        }
        os::open(path).map(|_| ())
    }

    /// Loads `noirapi.dll` by its full path (it stays loaded: PHP runs once per process) and takes its table.
    pub fn load(path: &Path) -> Result<&'static Api, String> {
        if !path.is_file() {
            return Err(format!("{} is missing: reinstall the app.", path.display()));
        }
        let symbol = os::symbol(os::open(path)?, path, c"noirapi_php_open")?;
        // SAFETY: the symbol is noirapi-php's `noirapi_php_open`, an `extern "C" fn() -> *const Api`
        let open = unsafe { std::mem::transmute::<*mut c_void, Open>(symbol) };
        // SAFETY: no arguments; it returns a pointer to a static of the DLL, which is never unloaded
        let api = unsafe { open().as_ref() }.ok_or_else(|| format!("{}: no table", path.display()))?;
        if api.abi != ABI {
            let found = api.abi;
            return Err(format!("{} is version {found}, the shell needs {ABI}: reinstall the app.", path.display()));
        }

        Ok(api)
    }

    /// Windows: `LoadLibraryExW` by full path. An import already loaded under its name (`php8ts.dll`, preloaded) is that
    /// module; others are looked for in the DLL's folder, then the DLL search folder (`php\`), then Windows'.
    #[cfg(windows)]
    mod os {
        use std::ffi::{CStr, c_char, c_void};
        use std::os::windows::ffi::OsStrExt as _;
        use std::path::Path;
        use std::ptr;

        const LOAD_WITH_ALTERED_SEARCH_PATH: u32 = 0x0000_0008;

        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
            fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *mut c_void;
        }

        pub fn open(path: &Path) -> Result<*mut c_void, String> {
            let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
            // SAFETY: a NUL-terminated full path, alive for the call. The module is never freed.
            let module = unsafe { LoadLibraryExW(wide.as_ptr(), ptr::null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH) };
            if module.is_null() {
                return Err(format!("loading {}: {}", path.display(), std::io::Error::last_os_error()));
            }

            Ok(module)
        }

        pub fn symbol(module: *mut c_void, path: &Path, name: &CStr) -> Result<*mut c_void, String> {
            // SAFETY: a loaded module and a NUL-terminated name
            let symbol = unsafe { GetProcAddress(module, name.as_ptr()) };
            if symbol.is_null() {
                return Err(format!("{}: no {}", path.display(), name.to_string_lossy()));
            }

            Ok(symbol)
        }
    }

    /// Linux and macOS: `dlopen`, global, so the extensions PHP loads find libphp's symbols.
    #[cfg(not(windows))]
    mod os {
        use std::ffi::{CStr, CString, c_char, c_int, c_void};
        use std::os::unix::ffi::OsStrExt as _;
        use std::path::Path;

        const RTLD_NOW: c_int = 2;
        // macOS's value is not Linux's: there 0x100 is RTLD_FIRST
        #[cfg(target_os = "macos")]
        const RTLD_GLOBAL: c_int = 0x8;
        #[cfg(not(target_os = "macos"))]
        const RTLD_GLOBAL: c_int = 0x100;

        unsafe extern "C" {
            fn dlopen(file: *const c_char, mode: c_int) -> *mut c_void;
            fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
            fn dlerror() -> *const c_char;
        }

        pub fn open(path: &Path) -> Result<*mut c_void, String> {
            let file =
                CString::new(path.as_os_str().as_bytes()).map_err(|_| format!("{}: a NUL byte", path.display()))?;
            // SAFETY: a NUL-terminated path, alive for the call. The library is never closed.
            let handle = unsafe { dlopen(file.as_ptr(), RTLD_NOW | RTLD_GLOBAL) };
            if handle.is_null() {
                return Err(format!("loading {}: {}", path.display(), last_error()));
            }

            Ok(handle)
        }

        pub fn symbol(handle: *mut c_void, path: &Path, name: &CStr) -> Result<*mut c_void, String> {
            // SAFETY: an open library and a NUL-terminated name
            let symbol = unsafe { dlsym(handle, name.as_ptr()) };
            if symbol.is_null() {
                return Err(format!("{}: no {}", path.display(), name.to_string_lossy()));
            }

            Ok(symbol)
        }

        fn last_error() -> String {
            // SAFETY: dlerror() returns null or a NUL-terminated message, valid until the next dl call on this thread
            let message = unsafe { dlerror() };
            if message.is_null() {
                return "unknown error".to_string();
            }
            // SAFETY: as above, copied at once
            unsafe { CStr::from_ptr(message) }.to_string_lossy().into_owned()
        }
    }

    /// PHP's log messages (errors, warnings), from any PHP thread.
    extern "C" fn php_log(message: *const c_char, length: usize) {
        if message.is_null() {
            return;
        }
        // SAFETY: sapi.c passes a buffer of `length` bytes that lives for this call
        let bytes = unsafe { std::slice::from_raw_parts(message.cast::<u8>(), length) };
        log(&String::from_utf8_lossy(bytes));
    }

    pub fn is_zts(api: &Api) -> bool {
        // SAFETY: reads a compile-time constant of sapi.c, no arguments, no state
        unsafe { (api.is_zts)() == 1 }
    }

    /// Whether the library holds the key of the app's encrypted PHP.
    pub fn has_source_key(api: &Api) -> bool {
        // SAFETY: as is_zts()
        unsafe { (api.has_source_key)() == 1 }
    }

    pub fn startup(api: &Api, settings: &[CString], env: &[(CString, Vec<u8>)], threads: usize) -> Result<(), String> {
        let settings: Vec<*const c_char> = settings.iter().map(|s| s.as_ptr()).collect();
        let env: Vec<Pair> = env
            .iter()
            .map(|(name, value)| Pair { name: name.as_ptr(), value: value.as_ptr().cast(), value_len: value.len() })
            .collect();
        let threads = c_int::try_from(threads).unwrap_or(c_int::MAX);
        // SAFETY: every pointer refers to `settings`/`env` (and the CStrings behind them), alive for the call; sapi.c
        // copies what it keeps. Called once per process (Php::start's STARTED guard), on the thread that will shut PHP
        // down.
        let result =
            unsafe { (api.startup)(settings.as_ptr(), settings.len(), env.as_ptr(), env.len(), threads, php_log) };
        match result {
            0 => Ok(()),
            -1 => Err("out of memory while starting PHP".to_string()),
            -2 => Err("PHP's thread support did not start".to_string()),
            _ => Err("PHP did not start: see the log".to_string()),
        }
    }

    /// stderr appended to `file` (sapi.c's `nsp_stderr_to`).
    pub fn stderr_to(api: &Api, file: &Path) -> Result<(), String> {
        #[cfg(windows)]
        let path: Vec<u16> = {
            use std::os::windows::ffi::OsStrExt as _;
            file.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
        };
        #[cfg(not(windows))]
        let path = {
            use std::os::unix::ffi::OsStrExt as _;
            CString::new(file.as_os_str().as_bytes()).map_err(|_| format!("{}: a NUL byte", file.display()))?
        };
        // SAFETY: a NUL-terminated path in the form sapi.c reads (UTF-16 on Windows), alive for the call; it is not kept
        if unsafe { (api.stderr_to)(path.as_ptr().cast()) } != 0 {
            return Err(format!("{} could not be opened", file.display()));
        }

        Ok(())
    }

    pub fn thread_start(api: &Api) {
        // SAFETY: called once at the start of each request thread except the one that started PHP
        unsafe { (api.thread_start)() }
    }

    pub fn thread_end(api: &Api) {
        // SAFETY: called once at the end of each thread that called thread_start(), before shutdown()
        unsafe { (api.thread_end)() }
    }

    pub fn shutdown(api: &Api) {
        // SAFETY: on the thread that ran startup(), after every other request thread ended
        unsafe { (api.shutdown)() }
    }

    /// Runs the request; its body goes to `sink` as PHP writes it, and the rest of the answer comes back. `Err`: the
    /// shell's own answer, as PHP could not run the request.
    pub fn handle(api: &Api, request: &Prepared, body: &[u8], sink: &mut Sink) -> Result<Response, Response> {
        let server: Vec<Pair> = request
            .server
            .iter()
            .map(|(name, value)| Pair { name: name.as_ptr(), value: value.as_ptr().cast(), value_len: value.len() })
            .collect();
        let c_request = RawRequest {
            method: request.method.as_ptr(),
            uri: request.uri.as_ptr(),
            query: request.query.as_ptr(),
            content_type: request.content_type.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
            cookie: request.cookie.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
            script: request.script.as_ptr(),
            body: body.as_ptr(),
            body_len: body.len(),
            server: server.as_ptr(),
            server_len: server.len(),
            write,
            write_context: ptr::from_mut(sink).cast(),
        };
        let mut out =
            RawResponse { status: 0, headers: ptr::null_mut(), headers_len: 0, peak_memory: 0, out_of_memory: 0 };

        // SAFETY: `c_request` points into `request`, `body` and `server`, all alive until the call returns; sapi.c
        // does not keep them. This thread is a PHP request thread (startup() or thread_start() ran on it).
        let result = unsafe { (api.handle)(&raw const c_request, &raw mut out) };
        // SAFETY: the call filled `out.headers` with a malloc'd buffer of that length (or null); copied before freeing
        let headers = unsafe { bytes(out.headers, out.headers_len) };
        let status = u16::try_from(out.status).unwrap_or(500);
        let peak_memory = out.peak_memory;
        let out_of_memory = out.out_of_memory != 0;
        // SAFETY: frees the buffers the call allocated, once
        unsafe { (api.response_free)(&raw mut out) };

        if result != 0 {
            return Err(Response::text(500, "PHP could not start the request: see logs\\php.log"));
        }
        if out_of_memory {
            return Err(Response::text(500, "The answer's headers did not fit in memory."));
        }

        Ok(Response { status, headers: parse_headers(&headers), peak_memory, ..Response::default() })
    }

    /// # Safety
    /// `data` is null or points to `len` readable bytes.
    unsafe fn bytes(data: *const c_char, len: usize) -> Vec<u8> {
        if data.is_null() || len == 0 {
            return Vec::new();
        }
        // SAFETY: the caller's guarantee
        unsafe { std::slice::from_raw_parts(data.cast::<u8>(), len) }.to_vec()
    }

    /// Makes `dir` the folder Windows looks in for DLLs, so the extensions find theirs (`libsqlite3.dll`, …).
    #[cfg(windows)]
    pub fn use_dll_dir(dir: &Path) -> Result<(), String> {
        use std::os::windows::ffi::OsStrExt as _;

        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn SetDllDirectoryW(path: *const u16) -> i32;
        }

        if !dir.is_dir() {
            return Err(format!("{} is missing: reinstall the app.", dir.display()));
        }
        let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        // SAFETY: `wide` is a NUL-terminated UTF-16 path, alive for the call; Windows copies it
        if unsafe { SetDllDirectoryW(wide.as_ptr()) } == 0 {
            return Err(format!("SetDllDirectory({}) failed: {}", dir.display(), std::io::Error::last_os_error()));
        }

        Ok(())
    }

    /// Linux: libphp is found by the dynamic loader; nothing to do.
    #[cfg(not(windows))]
    #[allow(clippy::unnecessary_wraps)]
    pub fn use_dll_dir(_dir: &Path) -> Result<(), String> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_headers_become_http_variables() {
        assert_eq!(server_key("Accept-Language").as_deref(), Some("HTTP_ACCEPT_LANGUAGE"));
        assert_eq!(server_key("x-requested-with").as_deref(), Some("HTTP_X_REQUESTED_WITH"));
        assert_eq!(server_key("Content-Type"), None);
        assert_eq!(server_key("content-length"), None);
        assert_eq!(server_key("Proxy"), None, "httpoxy");
        assert_eq!(server_key("bad name"), None);
    }

    #[test]
    fn the_log_keeps_no_value_that_signs_somebody_in() {
        assert_eq!(logged_uri("/statements/17?page=2&q=Example%20Ltd"), "/statements/17?page=2&q=***");
        assert_eq!(logged_uri("/clients?vat=123456789&sort="), "/clients?vat=***&sort=");
        assert_eq!(logged_uri("/login/9f8e7d6c5b4a39281706f5e4"), "/login/9f8e***");
        assert_eq!(logged_uri("/assets/index-0123456789abcdef.js"), "/assets/index-0123456789abcdef.js");
        assert_eq!(logged_uri("/x?code=123456&otp=123456"), "/x?code=***&otp=***");
        assert_eq!(
            logged_uri("/sign-in/done?code=c1&state=s1&redirect_uri=x"),
            "/sign-in/done?code=***&state=***&redirect_uri=***"
        );
        assert_eq!(
            logged_uri("/r?reset_Token=t&flag&api%5Fkey=k&PASSWORD=p"),
            "/r?reset_Token=***&flag&api%5Fkey=***&PASSWORD=***"
        );
        assert_eq!(logged_uri("/"), "/");
    }

    #[test]
    fn a_run_that_ended_without_stopping_php_is_told_by_its_log() {
        let started = "[10:00:00] PHP started: 4 request thread(s)\n[10:00:01] 200 GET / 3.1 ms, peak 2.0 MB\n";
        let died = format!(
            "{started}Hard memory limit of 1073741824 bytes exhausted (tried to allocate 5) in x.php on line 3\n\n"
        );
        assert_eq!(
            ended_abruptly(&died).as_deref(),
            Some("Hard memory limit of 1073741824 bytes exhausted (tried to allocate 5) in x.php on line 3")
        );
        assert_eq!(ended_abruptly(started).as_deref(), Some("[10:00:01] 200 GET / 3.1 ms, peak 2.0 MB"), "killed");
        assert_eq!(ended_abruptly(&format!("{started}[10:05:00] exit: the main window closed\n")), None);
        assert_eq!(ended_abruptly(&format!("{started}[10:05:00] PHP stopping\n[10:05:00] PHP stopped\n")), None);
        assert_eq!(
            ended_abruptly(&format!("{started}[10:05:03] exit: PHP did not stop in time; ending the process\n")),
            None,
            "the shell ended it on purpose"
        );
        let continued = format!("[10:06:00] {LOG_CONTINUED}\n[10:06:00] 200 GET / 3.1 ms, peak 2.0 MB\n");
        assert!(ended_abruptly(&continued).is_some(), "PHP's start is in the part before");
        assert_eq!(ended_abruptly("[10:00:00] guard: …\n"), None, "PHP never started: that run said why itself");
        assert_eq!(ended_abruptly(&format!("{started}{}\n", "é".repeat(400))).map(|l| l.chars().count()), Some(300));
    }

    #[test]
    fn log_lines_have_the_date_and_the_time() {
        assert_eq!(timestamp(0), "1970-01-01 00:00:00");
        assert_eq!(timestamp(951_782_399), "2000-02-28 23:59:59");
        assert_eq!(timestamp(951_782_400), "2000-02-29 00:00:00");
        assert_eq!(timestamp(1_798_761_599), "2026-12-31 23:59:59");
        assert_eq!(timestamp(1_798_761_600), "2027-01-01 00:00:00");
        assert_eq!(timestamp(4_107_542_400), "2100-03-01 00:00:00", "2100 has no leap day");
    }

    #[test]
    fn a_full_log_starts_over_and_keeps_what_it_held() {
        let dir = std::env::temp_dir().join(format!("noirapi-log-{}", crate::data::random_hex(4).unwrap()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("php.log");
        let open = || OpenOptions::new().create(true).append(true).open(&path).unwrap();
        // stderr's own handle on the file, as PHP has one
        let mut stderr = open();
        let mut log = LogFile { file: open(), path: path.clone(), limit: 100 };
        log.line(0, &"x".repeat(100));
        log.line(1, "after");
        stderr.write_all(b"last words\n").unwrap();

        let older = fs::read_to_string(dir.join("php.older.log")).unwrap();
        assert_eq!(older, format!("[1970-01-01 00:00:00] {}\n", "x".repeat(100)));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            format!("[1970-01-01 00:00:01] {LOG_CONTINUED}\n[1970-01-01 00:00:01] after\nlast words\n")
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_big_answer_goes_to_a_file_that_leaves_nothing_behind() {
        let dir = std::env::temp_dir().join(format!("noirapi-sink-{}", crate::data::random_hex(4).unwrap()));
        fs::create_dir_all(&dir).unwrap();
        let mut small = Sink::new(&dir);
        small.write(b"hello");
        let (body, file) = small.finish().unwrap();
        assert_eq!(body, b"hello");
        assert!(file.is_none(), "small answers stay in memory");

        let mut big = Sink::new(&dir);
        let chunk = vec![7u8; 1024 * 1024];
        for _ in 0..9 {
            big.write(&chunk);
        }
        big.write(b"end");
        if cfg!(unix) {
            assert_eq!(fs::read_dir(&dir).unwrap().count(), 0, "the spooled file has no name: nothing to leave behind");
        }
        let (body, file) = big.finish().unwrap();
        assert_eq!(body, b"", "not held in memory");
        let file = file.unwrap();
        assert_eq!(file.len, 9 * 1024 * 1024 + 3);
        let all = file.read_all().unwrap();
        assert_eq!(all.len(), 9 * 1024 * 1024 + 3);
        assert!(all.starts_with(&[7, 7, 7]) && all.ends_with(b"end"));
        let mut part = Vec::new();
        FileBody { start: all.len() as u64 - 3, len: 3, ..file }.reader().read_to_end(&mut part).unwrap();
        assert_eq!(part, b"end");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_long_wait_for_a_thread_is_on_the_requests_line() {
        let job =
            Job { request: Request::get("/export"), reply: Box::new(|_| {}), quiet: false, queued: Instant::now() };
        let response = Response { status: 200, peak_memory: 2 * 1_048_576, ..Response::default() };
        let ran = Duration::from_millis(12);
        assert_eq!(
            request_line(&job, &response, ran, Duration::from_millis(40)),
            "200 GET /export 12.0 ms, peak 2.0 MB"
        );
        assert_eq!(
            request_line(&job, &response, ran, Duration::from_millis(8_340)),
            "200 GET /export 12.0 ms, peak 2.0 MB, waited 8.3 s for a free thread"
        );
    }

    #[test]
    fn header_lines_become_pairs() {
        let pairs = parse_headers(b"Content-type: text/html; charset=UTF-8\nSet-Cookie: a=b; path=/\nbroken\n");
        assert_eq!(
            pairs,
            [
                ("Content-type".to_string(), "text/html; charset=UTF-8".to_string()),
                ("Set-Cookie".to_string(), "a=b; path=/".to_string()),
            ]
        );
    }

    #[test]
    fn settings_come_in_order_and_env_never_leaks_the_root() {
        let data = DataDir::new(Path::new("/tmp/x"));
        let mut options = EmbedOptions::bundled(Path::new("/opt/app"), data, "app.desktop");
        options.extension_dir = None;
        options.settings.push("memory_limit=1G".to_string());
        let settings = options.all_settings();
        let default = settings.iter().position(|s| s == "memory_limit=512M").unwrap();
        let app = settings.iter().position(|s| s == "memory_limit=1G").unwrap();
        assert!(default < app, "PHP keeps the last setting of a name");
        // the system's separator (a backslash on Windows)
        let temp = Path::new("/tmp/x").join("temp");
        assert!(settings.contains(&format!("upload_tmp_dir=\"{}\"", temp.display())), "{settings:?}");
        assert!(settings.contains(&format!("opcache.file_cache=\"{}\"", temp.join("opcache").display())));

        options.env.push(("APP_SECRET".to_string(), "s".to_string()));
        let env = options.environment();
        assert_eq!(env[0], ("CONFIG".to_string(), "app.desktop".to_string()));
        assert!(env.contains(&("NOIRAPI_ROOT".to_string(), String::new())));
        assert!(env.contains(&("APP_SECRET".to_string(), "s".to_string())));
        let launch = env.iter().find(|(k, _)| k == "NOIRAPI_LAUNCH_ID").map(|(_, v)| v.clone()).unwrap();
        assert_eq!(launch.len(), 32);
        assert_eq!(launch, options.launch_id);
    }

    #[test]
    fn paths_are_quoted_for_the_ini_parser() {
        let mut options =
            EmbedOptions::bundled(Path::new("/opt/Acme (Beta)"), DataDir::new(Path::new("/home/a&b")), "a");
        options.extension_dir = Some(PathBuf::from("/opt/Acme (Beta)/php/ext"));
        let settings = options.all_settings();
        assert!(settings.contains(&"extension_dir=\"/opt/Acme (Beta)/php/ext\"".to_string()));
        let temp = Path::new("/home/a&b").join("temp");
        assert!(settings.contains(&format!("sys_temp_dir=\"{}\"", temp.display())), "{settings:?}");
    }

    #[test]
    fn each_start_has_its_own_launch_id() {
        let data = || DataDir::new(Path::new("/tmp/x"));
        let one = EmbedOptions::bundled(Path::new("/opt/app"), data(), "a").launch_id;
        let two = EmbedOptions::bundled(Path::new("/opt/app"), data(), "a").launch_id;
        assert_ne!(one, two);
        assert!(one.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn each_install_has_its_own_opcache() {
        let options =
            |install: &str, data: &str| EmbedOptions::bundled(Path::new(install), DataDir::new(Path::new(data)), "a");
        let one = options("/opt/one", "/data/one").cache_id();
        assert_eq!(one.len(), 16);
        assert_eq!(one, options("/OPT/One", "/data/ONE").cache_id(), "Windows paths: case does not matter");
        assert_ne!(one, options("/opt/two", "/data/one").cache_id());
        assert_ne!(one, options("/opt/one", "/data/two").cache_id());
    }

    #[test]
    fn a_request_is_described_as_a_web_server_would() {
        let site = Site {
            script: cstring("/opt/app/app.phar").unwrap(),
            docroot: "/opt/app".into(),
            host: "app.localhost".into(),
            port: 80,
            file_roots: Vec::new(),
            spool_dir: PathBuf::from("/tmp"),
        };
        let request = Request {
            method: "post".into(),
            uri: "/a/b?x=1&y=2".into(),
            headers: vec![
                ("Content-Type".into(), "application/json".into()),
                ("Cookie".into(), "s=1".into()),
                ("Host".into(), "app.localhost".into()),
                ("host".into(), "evil.example".into()),
            ],
            body: b"{}".to_vec(),
        };
        let prepared = Prepared::new(&site, &request).unwrap();
        let server: Vec<(String, String)> = prepared
            .server
            .iter()
            .map(|(k, v)| (k.to_string_lossy().into_owned(), String::from_utf8_lossy(v).into_owned()))
            .collect();
        let get = |key: &str| server.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
        assert_eq!(get("REQUEST_METHOD"), Some("POST"));
        assert_eq!(get("QUERY_STRING"), Some("x=1&y=2"));
        assert_eq!(get("SCRIPT_NAME"), Some("/a/b"));
        assert_eq!(get("CONTENT_LENGTH"), Some("2"));
        assert_eq!(get("CONTENT_TYPE"), Some("application/json"));
        assert_eq!(get("HTTP_COOKIE"), Some("s=1"));
        assert_eq!(get("HTTP_CONTENT_TYPE"), None);
        assert_eq!(get("HTTP_HOST"), Some("app.localhost"));
        assert_eq!(server.iter().filter(|(k, _)| k == "HTTP_HOST").count(), 1, "a second Host line never reaches PHP");
        assert_eq!(prepared.cookie.as_deref(), Some(c"s=1"));
        assert!(Prepared::new(&site, &Request::get("/nul\0")).is_none());
    }
}
