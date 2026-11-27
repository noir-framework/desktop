//! PHP's built-in server as a child process: `php -n -d … -S 127.0.0.1:<port> -t <docroot> <router>`.
//!
//! - **No php.ini** (`-n`): every setting is a `-d` ([`default_settings`], then the app's, later ones win).
//! - **Extensions**: every `php_<name>.dll` in `extension_dir` is loaded ([`bundled_extensions`]). The build copies
//!   exactly the app's `PHP_EXTENSIONS` (desktop.conf) there, so that list is the only one.
//! - **Ready** when PHP prints its own "Development Server (http://…) started" line on stderr. Polling the port is
//!   slower: on Windows a connect to a port nobody listens on yet takes ~0.5–2 s to fail (the SYN is retried).
//! - **Locked to the window**: a per-launch token. The shared router (`build/templates/router.php`) turns
//!   `/__desktop/login?token=…` into a cookie and refuses every request without it, so other programs on the PC can
//!   reach the port but not the app.
//! - **Never outlives the shell**: on Windows the process sits in a Job Object that kills it when the shell ends,
//!   even on a crash.
//! - **OPcache** gets a fixed `opcache.cache_id` per app plus `file_cache_fallback=1`: without them a second PHP of
//!   the same build fails with "Opcode handlers are unusable due to ASLR".
//!
//! One `php -S` serves one request at a time on Windows (`PHP_CLI_SERVER_WORKERS` is Unix-only). More workers behind
//! one front door are step S1 of `the plan`.

use std::fs::{self, File};
use std::io::{self, BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use crate::data::{DataDir, random_hex};

/// The cookie the router expects; its value is the per-launch token.
pub const GATE_COOKIE: &str = "noirapi_desktop";
/// The path that turns the token into the cookie.
pub const GATE_LOGIN_PATH: &str = "/__desktop/login";
/// The environment variable that carries the token to PHP (read by the router).
pub const GATE_TOKEN_ENV: &str = "NOIRAPI_DESKTOP_TOKEN";

/// Settings every app gets, before its own. `opcache.cache_id` is added from [`ServerOptions::cache_id`].
/// OPcache: the code never changes while the app runs, so timestamps are not checked.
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
        "phar.require_hash=1",
        "opcache.enable=1",
        "opcache.enable_cli=1",
        "opcache.memory_consumption=128",
        "opcache.validate_timestamps=0",
        "opcache.file_cache_fallback=1",
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

/// How to start one PHP server.
#[derive(Debug, Clone)]
pub struct ServerOptions {
    /// php.exe (php on Linux, for tests)
    pub php: PathBuf,
    /// `-d extension_dir=…` (an `extension_dir` relative to php.exe would resolve against the cwd); each
    /// `php_<name>.dll` in it is loaded
    pub extension_dir: Option<PathBuf>,
    /// the router script: the app's `app.phar` (its stub requires `htdocs/router.php`)
    pub router: PathBuf,
    /// `-t`: has to exist; the router serves everything itself
    pub docroot: PathBuf,
    /// the writable root (`NOIRAPI_DATA`); also PHP's cwd
    pub data: DataDir,
    /// the app's config name (`CONFIG`)
    pub config_name: String,
    /// `opcache.cache_id`: letters and digits of the app identifier
    pub cache_id: String,
    /// `-d` settings after [`default_settings`] (later ones win), e.g. `upload_max_filesize=45M`
    pub settings: Vec<String>,
    /// extra environment for PHP, e.g. the app's secret
    pub env: Vec<(String, String)>,
    /// how long PHP may take to report that it listens
    pub start_timeout: Duration,
}

impl ServerOptions {
    /// The layout of an installed app: `<install>\php\php.exe`, `<install>\php\ext\`, `<install>\app.phar`.
    #[must_use]
    pub fn bundled(install_dir: &Path, data: DataDir, config_name: &str, identifier: &str) -> Self {
        let install_dir = crate::data::plain(install_dir);
        let php_dir = install_dir.join("php");

        Self {
            php: php_dir.join(if cfg!(windows) { "php.exe" } else { "php" }),
            extension_dir: Some(php_dir.join("ext")),
            router: install_dir.join("app.phar"),
            docroot: install_dir,
            data,
            config_name: config_name.to_string(),
            cache_id: cache_id(identifier),
            settings: Vec::new(),
            env: Vec::new(),
            start_timeout: Duration::from_secs(15),
        }
    }

    /// `php-server.log` in the writable root's `logs\`.
    #[must_use]
    pub fn log_file(&self) -> PathBuf {
        self.data.logs().join("php-server.log")
    }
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

/// A running PHP server. Dropping it stops PHP.
#[derive(Debug)]
pub struct CliServer {
    child: Child,
    port: u16,
    token: String,
    #[cfg(windows)]
    _job: Option<win32job::Job>,
}

impl CliServer {
    /// Starts PHP and waits until it listens.
    pub fn start(options: &ServerOptions) -> Result<Self, StartError> {
        let log_file = options.log_file();
        let fail = |message: String| StartError { message, log: log_file.clone() };

        if !options.router.is_file() {
            return Err(fail(format!("{} is missing: reinstall the app.", options.router.display())));
        }

        let token = random_hex(32).map_err(|e| fail(format!("random token: {e}")))?;
        let port = free_port().map_err(|e| fail(format!("finding a free port: {e}")))?;

        // keep the previous run's log next to the new one
        if log_file.exists() {
            let _ = fs::rename(&log_file, options.data.logs().join("php-server.previous.log"));
        }
        let log = File::create(&log_file).map_err(|e| fail(format!("creating the log: {e}")))?;
        let log_out = log.try_clone().map_err(|e| fail(format!("log handle: {e}")))?;

        let mut command = command(options, port, &token);
        command.stdin(Stdio::null()).stdout(Stdio::from(log_out)).stderr(Stdio::piped());
        let mut child = command.spawn().map_err(|e| fail(format!("starting {}: {e}", options.php.display())))?;

        #[cfg(windows)]
        let job = match kill_on_close_job(&child) {
            Ok(job) => Some(job),
            Err(e) => {
                let _ = writeln!(io::stderr(), "job object: {e}");
                None
            }
        };

        let ready = child.stderr.take().map(|stderr| watch_stderr(stderr, log));
        let ready = ready.map_or(Ok(false), |rx| rx.recv_timeout(options.start_timeout));
        let server = Self {
            child,
            port,
            token,
            #[cfg(windows)]
            _job: job,
        };

        match ready {
            Ok(true) => Ok(server),
            Ok(false) => {
                let mut server = server;
                let status = server.child.try_wait().ok().flatten();
                Err(fail(match status {
                    Some(status) => format!("PHP stopped right after starting ({status})."),
                    None => "PHP closed its output before it listened.".to_string(),
                }))
            }
            Err(_) => Err(fail(format!("PHP did not start within {} s.", options.start_timeout.as_secs()))),
        }
    }

    #[must_use]
    pub fn port(&self) -> u16 {
        self.port
    }

    /// The window's first URL: it turns the token into the gate cookie, then redirects to `/`.
    #[must_use]
    pub fn login_url(&self) -> String {
        format!("http://127.0.0.1:{}{GATE_LOGIN_PATH}?token={}", self.port, self.token)
    }

    /// Requests `paths` once, so PHP compiles the code while the window is still starting. Best effort.
    pub fn warm_up(&self, paths: &[&str]) {
        for path in paths {
            let _ = self.get(path);
        }
    }

    /// A plain `GET` through the gate, as the window would send it: the raw response.
    pub fn get(&self, path: &str) -> io::Result<String> {
        let mut stream = TcpStream::connect(("127.0.0.1", self.port))?;
        stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        let request = format!(
            "GET {path} HTTP/1.0\r\nHost: 127.0.0.1:{}\r\nCookie: {GATE_COOKIE}={}\r\nConnection: close\r\n\r\n",
            self.port, self.token
        );
        stream.write_all(request.as_bytes())?;
        let mut response = String::new();
        stream.read_to_string(&mut response)?;

        Ok(response)
    }

    /// Stops PHP (also done on drop).
    pub fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for CliServer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn command(options: &ServerOptions, port: u16, token: &str) -> Command {
    let mut command = Command::new(&options.php);
    command.arg("-n");
    if let Some(dir) = &options.extension_dir {
        command.arg("-d").arg(format!("extension_dir={}", dir.display()));
        for name in bundled_extensions(dir) {
            command.arg("-d").arg(format!("extension={name}"));
        }
    }
    for setting in default_settings().iter().chain(&options.settings) {
        command.arg("-d").arg(setting);
    }
    command
        .arg("-d")
        .arg(format!("opcache.cache_id={}", options.cache_id))
        .arg("-S")
        .arg(format!("127.0.0.1:{port}"))
        .arg("-t")
        .arg(&options.docroot)
        .arg(&options.router)
        .current_dir(options.data.base())
        .env("CONFIG", &options.config_name)
        .env_remove("NOIRAPI_ROOT")
        .env("NOIRAPI_DATA", options.data.base())
        .env(GATE_TOKEN_ENV, token);
    for (key, value) in &options.env {
        command.env(key, value);
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }

    command
}

/// The extensions in `dir`, by name (`php_pdo_sqlite.dll` → `pdo_sqlite`), sorted; none if it cannot be read (PHP then
/// starts without them and the app reports what is missing).
#[must_use]
pub fn bundled_extensions(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let file = entry.file_name().to_string_lossy().to_ascii_lowercase();
            file.strip_prefix("php_").and_then(|rest| rest.strip_suffix(".dll")).map(String::from)
        })
        .collect();
    names.sort();

    names
}

/// Copies PHP's stderr into the log; sends `true` once the "Development Server … started" line appears, `false` if
/// stderr closes first (PHP ended).
fn watch_stderr(stderr: impl io::Read + Send + 'static, mut log: File) -> mpsc::Receiver<bool> {
    let (tx, rx) = mpsc::channel::<bool>();
    thread::spawn(move || {
        let mut tx = Some(tx);
        for line in BufReader::new(stderr).lines() {
            let Ok(line) = line else { break };
            let _ = writeln!(log, "{line}");
            if is_ready_line(&line)
                && let Some(tx) = tx.take()
            {
                let _ = tx.send(true);
            }
        }
        if let Some(tx) = tx.take() {
            let _ = tx.send(false);
        }
    });

    rx
}

fn is_ready_line(line: &str) -> bool {
    line.contains("Development Server") && line.contains("started")
}

/// `opcache.cache_id` from an app identifier: letters and digits only.
#[must_use]
pub fn cache_id(identifier: &str) -> String {
    identifier.chars().filter(char::is_ascii_alphanumeric).collect()
}

/// A port the OS says is free right now (bind :0, read it, release it). Never one of Windows' reserved ranges.
fn free_port() -> io::Result<u16> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    drop(listener);

    Ok(port)
}

#[cfg(windows)]
fn kill_on_close_job(child: &Child) -> Result<win32job::Job, String> {
    use std::os::windows::io::AsRawHandle as _;

    let job = win32job::Job::create().map_err(|e| e.to_string())?;
    let mut info = job.query_extended_limit_info().map_err(|e| e.to_string())?;
    info.limit_kill_on_job_close();
    job.set_extended_limit_info(&info).map_err(|e| e.to_string())?;
    job.assign_process(child.as_raw_handle() as isize).map_err(|e| e.to_string())?;

    Ok(job)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_id_keeps_letters_and_digits() {
        assert_eq!(cache_id("org.example.myapp-2"), "orgexamplemyapp2");
    }

    #[test]
    fn ready_line_is_phps_own() {
        assert!(is_ready_line(
            "[Fri Nov 27 12:00:00 2026] PHP 8.5.13 Development Server (http://127.0.0.1:5000) started"
        ));
        assert!(!is_ready_line("PHP Warning:  something"));
    }

    #[test]
    fn app_settings_come_after_the_defaults() {
        let data = DataDir::new(Path::new("/tmp/x"));
        let mut options = ServerOptions::bundled(Path::new("/opt/app"), data, "app.desktop", "com.example.app");
        options.settings.push("memory_limit=1G".to_string());
        let args: Vec<String> =
            command(&options, 5000, "t").get_args().map(|a| a.to_string_lossy().into_owned()).collect();

        let default = args.iter().position(|a| a == "memory_limit=512M").unwrap();
        let app = args.iter().position(|a| a == "memory_limit=1G").unwrap();
        assert!(default < app, "PHP takes the last -d of a setting");
        assert_eq!(args[0], "-n");
        assert!(args.contains(&"opcache.cache_id=comexampleapp".to_string()));
        assert!(args.ends_with(&["-t".into(), "/opt/app".into(), "/opt/app/app.phar".into()]));
    }

    #[test]
    fn loads_every_extension_the_build_bundled() {
        let base = std::env::temp_dir().join(format!("noirapi-shell-php-ext-{}", crate::random_hex(4).unwrap()));
        let ext = base.join("php/ext");
        fs::create_dir_all(&ext).unwrap();
        for file in ["php_zip.dll", "PHP_CURL.DLL", "php_pdo_sqlite.dll", "libsqlite3.dll", "php_x.so", "readme.txt"] {
            fs::write(ext.join(file), "").unwrap();
        }
        assert_eq!(bundled_extensions(&ext), ["curl", "pdo_sqlite", "zip"]);
        assert_eq!(bundled_extensions(&base.join("missing")), Vec::<String>::new());

        let options = ServerOptions::bundled(&base, DataDir::new(&base), "app.desktop", "com.example.app");
        let args: Vec<String> =
            command(&options, 5000, "t").get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        let dir = args.iter().position(|a| a.starts_with("extension_dir=")).unwrap();
        assert_eq!(args[dir + 2], "extension=curl", "right after extension_dir, before the settings");
        assert!(args.contains(&"extension=zip".to_string()));

        fs::remove_dir_all(base).unwrap();
    }
}
