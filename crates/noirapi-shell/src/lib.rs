//! The common desktop shell of noirapi apps.
//!
//! An app is the same PHP code as its hosted version, sealed into one prebuilt `app.phar` next to `php\` in
//! a read-only install dir. Its own Tauri crate (in the app's repo) is a `main.rs` that fills a [`ShellConfig`] and
//! calls [`run`] with `tauri::generate_context!()`, plus `tauri.conf.json` and the icons:
//!
//! ```ignore
//! noirapi_shell::run(
//!     ShellConfig::new("myapp.desktop", include_str!("../../build/build-id"))
//!         .sealed(include_str!("../../build/integrity"))
//!         .setting("upload_max_filesize=45M")
//!         .data_dir("storage")
//!         .warm_up(&["/", "/admin/"]),
//!     tauri::generate_context!(),
//! );
//! ```
//!
//! PHP runs **inside the shell's own process** (`noirapi-shell-php`'s embedded PHP, a few request threads), and the
//! window reaches it through a **custom URI scheme** ([`webview::SCHEME`]: `http://app.localhost/` on Windows): there
//! is no TCP port, so no other program on the PC can reach the app, and no gate is needed.
//!
//! What happens at launch:
//! 0. WebView2 is asked for its version first; without one the person gets a message box (module `alert`) that
//!    names the app and offers Microsoft's setup, and the app ends. A window that cannot be built, or never loads or
//!    paints its first page within [`DRAW_TIMEOUT`], ends the same way, with what to do.
//! 1. On its own thread, before the window is built: the installed files are checked against the list compiled into
//!    the exe ([`ShellConfig::sealed`], `noirapi-shell-php`'s `integrity`), then PHP is loaded (`noirapi.dll`) and
//!    started, so the two start in parallel. A changed or extra file stops the launch before any of it is loaded.
//! 2. The window is built hidden, painted the page colour, shown cloaked (Windows draws nothing of it), and uncloaked
//!    when the loading page (`frontendDist`: a spinner) says it has painted (a request to [`webview::PAINTED_PATH`]),
//!    so WebView2's own start (a blank window, white or dark, for a moment after the page has loaded) is never seen;
//!    at most [`REVEAL_TIMEOUT`] later.
//! 3. The first pages are requested once (warm-up: OPcache compiles while WebView2 is still starting).
//! 4. Once the loading page is on screen, the window goes to the app's `/`; the spinner stays until that page paints
//!    (on Windows the loading page is on the app's own origin for that: [`webview::loading_page`]).
//! 5. Closing the main window ends the app, its document windows with it. On exit PHP stops (best effort: a request
//!    still running is not waited for long).
//!
//! In the window (module [`webview`], each part switchable in [`ShellConfig`] unless said): files dragged in from
//! Explorer reach the page (HTML5 drag and drop, for an upload drop zone; always on); the page colour and the user's
//! colour mode (`data\ui-theme`) from the first frame, so nothing flashes white; documents behind `target=_blank` links
//! (a PDF) in app windows of their own, signed in, without an address bar; downloads shown in Explorer; web links in
//! the PC's browser; no right-click menu and no touchpad back/forward swipe (release builds).
//!
//! Every PHP setting is a `-d` string as before (no php.ini); the writable root is `%LOCALAPPDATA%\<identifier>\`
//! (`NOIRAPI_DATA`); the per-install secret (`data\secret.key`) reaches PHP's `getenv()` under the name the app gives
//! ([`ShellConfig::secret_env`]), never through the process environment. The PHP time zone is the PC's, unless the
//! app fixes one.
//!
//! History:
//! - CREATED 2026-11-27: the window half of the shell; the app supplies names, settings and folders through
//!   [`ShellConfig`]; PHP's time zone is the PC's unless the app fixes one.
//! - CHANGES 2026-11-27: window behaviour (no flash at start, PDF windows, downloads in Explorer, no right-click menu
//!   or swipe navigation) as [`webview`] and `ShellConfig` switches; links outside the app open in the PC's browser
//!   instead of the app window.
//! - CHANGES 2026-11-28: PHP inside the shell and the custom scheme instead of a `php -S` child behind a port and a
//!   cookie gate; [`ShellConfig::threads`]; files dragged from Explorer reach the page as HTML5 drop events.
//! - CHANGES 2026-11-28: the installed files are checked before PHP is loaded ([`ShellConfig::sealed`]); windows go on
//!   screen only once their first page has painted (cloaked until then), so WebView2's blank start is never seen.
//! - CHANGES 2026-11-28: [`ShellConfig::remote_pages`]: the app's sign-in to its hosted service stays in the window.
//! - CHANGES 2026-11-28: a message box instead of a silent exit when WebView2 is missing, will not build the window, or
//!   the window never draws its first page (`alert`, [`DRAW_TIMEOUT`]): the window could not say it.
//! - CHANGES 2026-11-28: no speculation rules in the app's pages ([`webview::NO_PREFETCH_SCRIPT`], no
//!   `Speculation-Rules` header): their prefetch went around the scheme, to whatever server listens on this PC.
//! - CHANGES 2026-11-28: [`ShellConfig::title`]: the windows' title, when it is not the installer's `productName`.
//! - CHANGES 2026-11-28: [`ShellConfig::download_folder`] (Documents for an app whose downloads are its own documents); Explorer opens the folder
//!   of the download with it selected (it opened Documents when the path had a space).
//! - CHANGES 2026-11-28: document windows load their page themselves: WebView2's own new-window navigation went
//!   around the scheme handler, to a server on this PC (nginx's 404 instead of the PDF).
//! - CHANGES 2026-11-30: release builds set `NOIRAPI_RELEASE=1` ([`release_env`]): noirapi keeps Tracy in production
//!   mode there whatever the app's config says; debug builds leave it to the config.
//! - CHANGES 2026-11-29: closing the main window ends the app: a document window still open (perhaps behind other
//!   windows) kept the process running after the main window had gone.
//! - CHANGES 2026-12-22: [`reveal`] asks a window nothing while it holds the lock on the cloaked windows: from its
//!   timer's thread that could wait for the main thread while the main thread waited for the lock, for good.
//! - CHANGES 2026-12-22: closing the app while a service is in a call, or while PHP starts or warms up, stops PHP or
//!   ends the process at once ([`stop`]); it went on to a normal exit with a PHP thread inside a request.
//! - CHANGES 2026-12-23: Windows: the loading page is served on the app's scheme ([`loading_file`]), so the window is
//!   no longer white for a moment between it and the app's first page.
//! - CHANGES 2026-12-23: [`ShellConfig::updates`]: an app that updates itself (`update`).
//! - CHANGES 2026-12-23: [`ShellConfig::single_instance`]: a second start brings the running app's window back (`single`).
//! - CHANGES 2026-12-23: desktop notifications PHP asks for (`X-Noirapi-Notify`, `notify`), in the window's requests and
//!   the services'.
//! - CHANGES 2026-12-24: security review: PHP always gets a service token; a header with letters other than ASCII is sent
//!   with `_` in their place instead of not at all.

mod alert;
// the registry check and the port watch run on Windows only (WebView2), GTK's on Linux; the tests run everywhere
#[cfg_attr(not(windows), allow(dead_code))]
mod guard;
#[cfg(not(windows))]
mod loopback;
mod notify;
mod signin;
#[cfg(windows)]
mod single;
mod update;
pub mod webview;

use std::borrow::Cow;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use noirapi_shell_php::{DataDir, EmbedOptions, Manifest, Php, Services, StartError, integrity, service};
use tauri::http;
use tauri::webview::{DownloadEvent, NewWindowResponse, PageLoadEvent};
use tauri::{
    AppHandle, Manager as _, RunEvent, UriSchemeResponder, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
    WindowEvent, Wry,
};

pub use noirapi_shell_php::{Request, Response, Service};
use webview::Target;
pub use webview::{DocumentWindow, DownloadFolder, PageColors, RemotePages, Rgb, app_url};

/// Labels of the document windows: each needs its own.
static NEXT_WINDOW: AtomicUsize = AtomicUsize::new(1);

/// What an app tells the shell. Built with [`ShellConfig::new`] and the chained setters.
#[derive(Debug, Clone)]
pub struct ShellConfig {
    /// the app's desktop config name (`CONFIG`), prebuilt into the archive
    pub config_name: String,
    /// the archive's build (`build/build-id`, compiled in): `temp\` is emptied when it changes
    pub build_id: String,
    /// the build's files and their SHA-256 (`build/integrity`, compiled in), checked before PHP is loaded; empty: not
    /// checked (a dev build)
    pub integrity: String,
    /// the environment variable that carries the per-install secret to PHP
    pub secret_env: String,
    /// `-d` settings after the shell's defaults (extensions, limits, the app's own)
    pub settings: Vec<String>,
    /// extra environment for PHP
    pub env: Vec<(String, String)>,
    /// the app's folders under `data\`, made at launch (e.g. `storage`)
    pub data_dirs: Vec<String>,
    /// requested once before the window opens the app
    pub warm_up: Vec<String>,
    /// PHP request threads (requests that run at once)
    pub threads: usize,
    /// a fixed PHP time zone; `None`: the PC's
    pub time_zone: Option<String>,
    pub window: WindowSize,
    /// the window's colour before the first page paints, light and dark: the app's page background
    pub page: PageColors,
    /// `target=_blank` links to the app's own pages open in app windows of this size; `None`: refused
    pub documents: Option<DocumentWindow>,
    /// a finished download is shown selected in Explorer
    pub show_downloads: bool,
    /// where downloads are saved ([`ShellConfig::download_folder`])
    pub download_folder: DownloadFolder,
    /// [`webview::PAGE_SCRIPT`] in release builds: no right-click menu outside text fields, no swipe navigation
    pub desktop_pages: bool,
    /// pages of the app's hosted service that stay in the window (its sign-in), [`ShellConfig::remote_pages`]
    pub remote: Option<RemotePages>,
    /// the title of the main window and document windows' first one; `None`: `productName` ([`ShellConfig::title`])
    pub title: Option<String>,
    /// one running copy of the app ([`ShellConfig::single_instance`])
    pub single_instance: bool,
    /// where the app looks for its updates ([`ShellConfig::updates`]); `None`: it does not
    pub updates: Option<update::Updates>,
    /// the app's own threads that call its PHP ([`ShellConfig::service`])
    services: ServiceList,
}

type ServiceFn = Box<dyn FnOnce(Service) + Send>;

/// The services an app added, taken once when PHP has started (a [`ShellConfig`] is cloned, the list is not).
#[derive(Clone, Default)]
struct ServiceList(Arc<Mutex<Vec<(String, ServiceFn)>>>);

impl ServiceList {
    fn names(&self) -> Vec<String> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).iter().map(|(name, _)| name.clone()).collect()
    }

    fn take(&self) -> Vec<(String, ServiceFn)> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl std::fmt::Debug for ServiceList {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.names()).finish()
    }
}

#[derive(Debug, Clone, Copy)]
pub struct WindowSize {
    pub width: f64,
    pub height: f64,
    pub min_width: f64,
    pub min_height: f64,
}

impl Default for WindowSize {
    fn default() -> Self {
        Self { width: 1280.0, height: 860.0, min_width: 900.0, min_height: 600.0 }
    }
}

impl ShellConfig {
    #[must_use]
    pub fn new(config_name: &str, build_id: &str) -> Self {
        Self {
            config_name: config_name.to_string(),
            build_id: build_id.trim().to_string(),
            integrity: String::new(),
            secret_env: "NOIRAPI_SECRET_KEY".to_string(),
            settings: Vec::new(),
            env: Vec::new(),
            data_dirs: Vec::new(),
            warm_up: vec!["/".to_string()],
            threads: 4,
            time_zone: None,
            window: WindowSize::default(),
            page: PageColors::default(),
            documents: Some(DocumentWindow::default()),
            show_downloads: true,
            download_folder: DownloadFolder::Downloads,
            desktop_pages: true,
            remote: None,
            title: None,
            single_instance: false,
            updates: None,
            services: ServiceList::default(),
        }
    }

    /// Runs `service` on a thread of its own once PHP has started (after the warm-up), e.g. an app's connector to
    /// another program on the PC; each call adds one. Its [`Service::call`] runs requests in the app's PHP with the
    /// header `X-Noirapi-Shell` set to a token made at each launch, which PHP also gets as
    /// `getenv('NOIRAPI_SHELL_TOKEN')`: the app serves its internal routes only when they match (`hash_equals`). The
    /// window can never send that header. Successful calls are not written to `php.log`, failed ones (400 and up) are.
    /// On exit [`Service::wait`] returns true and calls answer 503; the shell waits up to [`SERVICE_STOP_TIMEOUT`]
    /// for the threads to return, then stops PHP. Release builds abort on a panic: a service returns errors instead.
    #[must_use]
    pub fn service(self, name: &str, service: impl FnOnce(Service) + Send + 'static) -> Self {
        self.services.0.lock().unwrap_or_else(PoisonError::into_inner).push((name.to_string(), Box::new(service)));
        self
    }

    /// The list of the build's files and their hashes that `build/scripts/build.sh` writes to the app's
    /// `build/integrity`: `.sealed(include_str!("../../build/integrity"))`. Every launch checks the installed files
    /// against it before PHP is loaded and refuses to start when one is missing, changed or not part of the build. An
    /// empty list (a build with `UNSEALED=1`, the dev loop's) is not checked.
    #[must_use]
    pub fn sealed(mut self, list: &str) -> Self {
        list.clone_into(&mut self.integrity);
        self
    }

    /// The app's page background (e.g. Bootstrap's `--bs-body-bg`), light and dark.
    #[must_use]
    pub fn page_colors(mut self, light: Rgb, dark: Rgb) -> Self {
        self.page = PageColors { light, dark };
        self
    }

    /// The size of document windows, or `None` to refuse `target=_blank` links to the app's own pages.
    #[must_use]
    pub fn document_windows(mut self, size: Option<DocumentWindow>) -> Self {
        self.documents = size;
        self
    }

    #[must_use]
    pub fn show_downloads(mut self, show: bool) -> Self {
        self.show_downloads = show;
        self
    }

    /// Where a download (a link the app answers with `Content-Disposition: attachment`) is saved: the user's Downloads
    /// (the default, as a browser does) or Documents, e.g. an app's generated PDFs. Windows' known folders, so a
    /// redirected or `OneDrive` folder is the one used. A name already there gets Windows' " (2)", " (3)"… instead of
    /// replacing that file.
    #[must_use]
    pub fn download_folder(mut self, folder: DownloadFolder) -> Self {
        self.download_folder = folder;
        self
    }

    /// `false` keeps the browser's right-click menu and swipe navigation on the app's pages.
    #[must_use]
    pub fn desktop_pages(mut self, on: bool) -> Self {
        self.desktop_pages = on;
        self
    }

    /// Pages of the app's hosted service that open in the app's window instead of the PC's browser: its sign-in,
    /// e.g. `.remote_pages("https://example.com", &["/", "/users/*", "/oauth/authorize"])`, whose last step sends the
    /// window back to one of the app's own pages (an OAuth redirect to `http://app.localhost/...`). Only the listed
    /// paths (exact, or a prefix ending in `*`); the rest of that origin opens in the browser as any web page. A new
    /// window for one of them opens in the browser too.
    ///
    /// # Panics
    /// When `origin` is not `https://host[:port]` (`http` on this PC) or a path does not start with `/`: a
    /// mistake in the app's code, seen at its first start.
    #[must_use]
    #[allow(clippy::panic)] // the app's own code is wrong: it cannot start with it
    pub fn remote_pages(mut self, origin: &str, paths: &[&str]) -> Self {
        self.remote =
            Some(RemotePages::new(origin, paths).unwrap_or_else(|e| panic!("ShellConfig::remote_pages: {e}")));
        self
    }

    /// The windows' title (the title bar and the taskbar) instead of `productName` (`tauri.conf.json`), which is also
    /// the install folder (`%LOCALAPPDATA%\<productName>\`) and the name in Settings > Apps: e.g. a side-by-side test
    /// install named "Acme (test)" whose windows still say "Acme". A document window starts with it and then takes its
    /// document's title.
    #[must_use]
    pub fn title(mut self, title: &str) -> Self {
        self.title = Some(title.to_string());
        self
    }

    /// `true`: starting the app while it runs brings its window back instead of starting a second copy. For an app
    /// whose copies would get in each other's way: they share the data folder, and each runs the services and the
    /// pages' timers. Off by default. Per identifier (`tauri.conf.json`), so a test build with its own runs beside the
    /// installed app. A start while the app is still closing waits for it. Windows only so far.
    #[must_use]
    pub fn single_instance(mut self, on: bool) -> Self {
        self.single_instance = on;
        self
    }

    /// The app looks for a newer version of itself at `endpoint` (an HTTPS address of a static JSON manifest), downloads
    /// it in the background and tells its pages, which decide when to install it (README, "Updates"). `public_key`: the
    /// content of the `.pub` file of the key `build.sh` signs the installer with. Off by default. Windows only so far.
    #[must_use]
    pub fn updates(mut self, endpoint: &str, public_key: &str) -> Self {
        self.updates = Some(update::Updates { endpoint: endpoint.to_string(), public_key: public_key.to_string() });
        self
    }

    #[must_use]
    pub fn secret_env(mut self, name: &str) -> Self {
        name.clone_into(&mut self.secret_env);
        self
    }

    /// One `-d` setting, e.g. `upload_max_filesize=45M`. Extensions need none: the shell loads every DLL in `php\ext\`.
    #[must_use]
    pub fn setting(mut self, setting: &str) -> Self {
        self.settings.push(setting.to_string());
        self
    }

    #[must_use]
    pub fn env(mut self, key: &str, value: &str) -> Self {
        self.env.push((key.to_string(), value.to_string()));
        self
    }

    #[must_use]
    pub fn data_dir(mut self, dir: &str) -> Self {
        self.data_dirs.push(dir.to_string());
        self
    }

    #[must_use]
    pub fn warm_up(mut self, paths: &[&str]) -> Self {
        self.warm_up = paths.iter().map(ToString::to_string).collect();
        self
    }

    /// How many PHP requests run at once (default 4). Each thread holds PHP's per-request memory while it works.
    #[must_use]
    pub fn threads(mut self, threads: usize) -> Self {
        self.threads = threads.max(1);
        self
    }

    #[must_use]
    pub fn time_zone(mut self, zone: &str) -> Self {
        self.time_zone = Some(zone.to_string());
        self
    }

    #[must_use]
    pub fn window(mut self, window: WindowSize) -> Self {
        self.window = window;
        self
    }

    /// `date.timezone`: the app's fixed one, else the PC's (Windows' zone as an IANA name), else none (PHP's UTC).
    fn time_zone_setting(&self) -> Option<String> {
        self.time_zone
            .clone()
            .or_else(|| iana_time_zone::get_timezone().ok())
            .map(|zone| format!("date.timezone={zone}"))
    }
}

/// The running PHP (from its start, its warm-up included), stopped on exit.
#[derive(Default)]
struct PhpState(Mutex<Option<Arc<Php>>>);

impl PhpState {
    fn get(&self) -> Option<Arc<Php>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

/// How long the shell waits on exit for PHP to finish the requests it is running.
const STOP_TIMEOUT: Duration = Duration::from_secs(3);

/// How long the shell waits on exit for the app's services ([`ShellConfig::service`]) to return, before it stops PHP.
pub const SERVICE_STOP_TIMEOUT: Duration = Duration::from_secs(2);

/// The services of this launch, once PHP has started.
#[derive(Default)]
struct ServicesState(Mutex<Option<Services>>);

/// Set when the app begins to end: a start still under way ([`start_php`]) warms nothing more up and starts no
/// service. Read under [`ServicesState`]'s lock before the services start, so none starts after they were stopped.
static EXITING: AtomicBool = AtomicBool::new(false);

/// How long a window stays unseen at most while its first page loads ([`present`]).
pub const REVEAL_TIMEOUT: Duration = Duration::from_secs(3);

/// How long the main window may take to load or paint its first page (the loading page: local, a few ms) before the
/// shell says WebView2 does not work and ends the app ([`alert`]'s `not_drawn`).
pub const DRAW_TIMEOUT: Duration = Duration::from_secs(20);

/// Whether the main window has loaded or painted a page ([`DRAW_TIMEOUT`]).
static MAIN_DRAWN: AtomicBool = AtomicBool::new(false);

/// The app's [`RemotePages`] ([`ShellConfig::remote_pages`]), for every window's navigation ([`follow`]).
static REMOTE: OnceLock<Option<RemotePages>> = OnceLock::new();

/// The windows' title ([`ShellConfig::title`], else `productName`), for document windows too.
static TITLE: OnceLock<String> = OnceLock::new();

/// When [`run`] began: `php.log` tells how long PHP and the first page took from there ([`startup_note`]).
static LAUNCHED: OnceLock<Instant> = OnceLock::new();

/// Seconds since [`LAUNCHED`].
fn since_launch() -> f64 {
    LAUNCHED.get().map_or(0.0, |launched| launched.elapsed().as_secs_f64())
}

/// A start slower than this gets a hint in `php.log` ([`startup_note`]).
const SLOW_START_SECS: f64 = 20.0;

/// `php.log`'s line once PHP is up: how long after launch. On Linux a slow one names the usual cause: a desktop
/// portal that is installed but never answers holds every GTK application about 25 s as it starts (GTK waits D-Bus's
/// default timeout for it, in `g_application_register`), ours as any other.
fn startup_note(secs: f64, linux: bool) -> String {
    let mut note = format!("startup: PHP up {secs:.1} s after launch");
    if linux && secs >= SLOW_START_SECS {
        note.push_str(
            " (slow: a desktop portal that never answers holds every GTK app ~25 s; docs/linux-notes.md, \"A start that takes 25 s\")",
        );
    }
    note
}

/// The variables a release build removed ([`guard::drop_env`]), for `php.log` once it is open.
static DROPPED: OnceLock<Vec<String>> = OnceLock::new();

/// [`ShellConfig::title`] when the app set one, else `productName`.
fn window_title(config: &ShellConfig, product_name: &str) -> String {
    config.title.clone().filter(|title| !title.trim().is_empty()).unwrap_or_else(|| product_name.to_string())
}

/// Starts the app: PHP, the window, and PHP's end with the shell. Returns when the app exits; ends the process with a
/// message box instead when WebView2 cannot show the window ([`alert`]). Call it first thing in `main()`, before
/// starting a thread: a release build removes WebView2's own variables from the environment here.
pub fn run(config: ShellConfig, mut context: tauri::Context<Wry>) {
    // Linux: this process may be the app's own message box, started by alert::show
    #[cfg(target_os = "linux")]
    if let Some(code) = alert::run_if_asked() {
        std::process::exit(code);
    }
    let _ = LAUNCHED.set(Instant::now());
    // first: WebView2 reads them when it starts, and the version check below already loads it
    let _ = DROPPED.set(guard::drop_env());
    #[cfg(windows)]
    guard::no_memory_in_crash_reports();
    let name = context.package_info().name.clone();
    // WebView2's policies in the registry pass it switches the process cannot take away (guard)
    #[cfg(windows)]
    if !cfg!(debug_assertions) {
        let exe =
            std::env::current_exe().ok().and_then(|exe| exe.file_name().map(|n| n.to_string_lossy().into_owned()));
        let refusing = guard::refusing(&guard::policies(), &exe.unwrap_or_default(), &context.config().identifier);
        if !refusing.is_empty() {
            alert_and_end(|| alert::policy(&name, &refusing));
        }
    }
    // before anything starts: without a WebView2 that reports a version, no window can be built (Tauri's own message
    // for that comes later, without the app's name, and its error would end the app without a word)
    match tauri::webview_version() {
        Ok(version) if !version.trim().is_empty() => {}
        Ok(_) => alert_and_end(|| alert::no_webview(&name, "no version")),
        Err(e) => alert_and_end(|| alert::no_webview(&name, &e.to_string())),
    }
    // Linux: WebKitGTK ends the app without a word (g_error) when it cannot start its processes: look first
    #[cfg(target_os = "linux")]
    if let Some(problem) = webview::webkit_helpers_problem_here() {
        alert_and_end(|| alert::no_webview(&name, &problem));
    }

    let _ = REMOTE.set(config.remote.clone());
    let _ = TITLE.set(window_title(&config, &name));
    let window = config.window;
    let app_name = name.clone();
    #[cfg(windows)]
    let single = config.single_instance;
    let builder = with_plugins(&config, &mut context);
    let built = builder
        .manage(PhpState::default())
        .manage(ServicesState::default())
        .register_asynchronous_uri_scheme_protocol(webview::SCHEME, |ctx, request, responder| {
            serve(ctx.app_handle(), ctx.webview_label(), request, responder);
        })
        .setup(move |app| {
            // PHP first: it starts while WebView2 is still being created
            let handle = app.handle().clone();
            let behaviour = config.clone();
            thread::spawn(move || open_when_ready(&handle, &config));

            // the colour mode the user picked in the app, else Windows' own (None)
            let data = app.path().app_local_data_dir().ok().map(|base| DataDir::new(&base).data());
            let theme = data.as_deref().and_then(webview::ui_theme);
            let title = TITLE.get().cloned().unwrap_or_else(|| app.package_info().name.clone());
            // GTK's inspector would open in any window, the file picker's too (guard)
            #[cfg(target_os = "linux")]
            if !cfg!(debug_assertions) {
                guard::block_gtk_inspector();
            }
            let builder = WebviewWindowBuilder::new(app, "main", webview::loading_page())
                .title(title)
                .inner_size(window.width, window.height)
                .min_inner_size(window.min_width, window.min_height)
                .center();
            let behaviour = Behaviour::new(&behaviour, theme);
            // WebView2 is there but will not work: a damaged runtime, a policy, a profile folder it cannot write to
            let main = match app_window(builder, app.handle(), "main", behaviour).build() {
                Ok(main) => main,
                Err(e) => alert_and_end(|| alert::no_window(&app_name, &e.to_string())),
            };
            paint(&main, behaviour.page);
            present(&main);
            watch_first_page(app_name.clone());
            // PHP was ready first (a slow machine builds the window later): its first page now, off the main thread
            let ready = FIRST_PAGE.lock().unwrap_or_else(PoisonError::into_inner).window();
            if let Some(started) = ready {
                let handle = app.handle().clone();
                thread::spawn(move || open_first_page(&handle, started));
            }

            Ok(())
        })
        .build(context);

    let app = match built {
        Ok(app) => app,
        Err(e) => alert_and_end(|| alert::no_window(&name, &e.to_string())),
    };

    app.run(move |handle, event| match event {
        // the main window has gone: the app ends, and its document windows close with it. Tauri ends only once every
        // window is closed, so a PDF still open, perhaps behind other windows, kept a process with no main window.
        RunEvent::WindowEvent { label, event: WindowEvent::Destroyed, .. } if label == "main" => {
            noirapi_shell_php::embed::note("exit: the main window closed");
            handle.exit(0);
        }
        RunEvent::Exit => {
            #[cfg(windows)]
            if single {
                single::ending(&handle.config().identifier);
            }
            // the window was closed while an update was being installed: that thread ends the process
            #[cfg(windows)]
            while update::installing() {
                thread::sleep(Duration::from_millis(50));
            }
            if !shut_down(handle) {
                end_now(0);
            }
            noirapi_shell_php::embed::note("exit: done");
        }
        _ => {}
    });
}

/// Tauri's builder with the plugins the app's options ask for. The single instance first: a second start ends in it.
#[cfg(windows)]
fn with_plugins(config: &ShellConfig, context: &mut tauri::Context<Wry>) -> tauri::Builder<Wry> {
    let mut builder = tauri::Builder::default();
    if config.single_instance {
        builder = single::once(builder, &context.config().identifier);
    }
    match &config.updates {
        Some(updates) => update::plugin(builder, context, updates),
        None => builder,
    }
}

#[cfg(not(windows))]
fn with_plugins(_config: &ShellConfig, _context: &mut tauri::Context<Wry>) -> tauri::Builder<Wry> {
    tauri::Builder::default()
}

/// Shows a message box ([`alert`]), then ends the process at once ([`end_now`]: PHP may be starting on its thread).
fn alert_and_end(alert: impl FnOnce()) -> ! {
    alert();
    end_now(1)
}

/// Ends the app with [`alert`]'s `not_drawn` when the main window has neither loaded nor painted a page within
/// [`DRAW_TIMEOUT`]: WebView2 was built but does not render (its processes crashed or hang). Any page counts, so an
/// app's own loading page without the painted signal, or one showing a start error, is not taken for that.
fn watch_first_page(app: String) {
    thread::spawn(move || {
        thread::sleep(DRAW_TIMEOUT);
        if !MAIN_DRAWN.load(Ordering::SeqCst) {
            noirapi_shell_php::embed::note("window: no page loaded or painted; WebView2 does not render");
            alert_and_end(|| alert::not_drawn(&app));
        }
    });
}

/// Ends the services and PHP. `false`: PHP was not up or did not stop in time, and only [`end_now`] ends the process
/// safely.
fn shut_down(handle: &AppHandle) -> bool {
    EXITING.store(true, Ordering::SeqCst);
    let services = handle.state::<ServicesState>().0.lock().unwrap_or_else(PoisonError::into_inner).take();
    if let Some(services) = services {
        noirapi_shell_php::embed::note("exit: stopping the services");
        services.stop(SERVICE_STOP_TIMEOUT);
    }
    noirapi_shell_php::embed::note("exit: stopping PHP");
    let php = handle.state::<PhpState>().0.lock().unwrap_or_else(PoisonError::into_inner).take();
    stop(php)
}

/// Stops PHP: it shuts down once its threads finish their requests. A request that is still running after
/// [`STOP_TIMEOUT`], the window's or a service's, is not waited for: the process ends at once ([`end_now`]). So it does
/// when PHP is not up: it may be starting on its thread this moment.
fn stop(php: Option<Arc<Php>>) -> bool {
    let Some(php) = php else {
        noirapi_shell_php::embed::note("exit: PHP was not up; ending the process");
        return false;
    };
    let (done, wait) = mpsc::channel();
    thread::spawn(move || {
        drop(sole(php));
        let _ = done.send(());
    });
    if wait.recv_timeout(STOP_TIMEOUT).is_err() {
        noirapi_shell_php::embed::note("exit: PHP did not stop in time; ending the process");
        return false;
    }
    true
}

/// What `shared` holds, once nobody else holds it too: a service in a call, or the warm-up, keeps PHP until its answer
/// is there. Dropping one reference among several would stop nothing.
fn sole<T>(mut shared: Arc<T>) -> T {
    loop {
        match Arc::try_unwrap(shared) {
            Ok(inner) => return inner,
            Err(still) => shared = still,
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// Ends the process without the DLL unload code a normal exit runs: with a PHP thread still inside a request, that
/// code could wait forever on a lock the thread holds (`php8ts.dll`, the extensions), leaving a windowless process.
#[cfg(windows)]
#[allow(unsafe_code)]
fn end_now(code: u32) -> ! {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut std::ffi::c_void;
        fn TerminateProcess(process: *mut std::ffi::c_void, code: u32) -> i32;
    }
    // SAFETY: the pseudo-handle of this process and an exit code; nothing is read or written. The data PHP wrote is
    // already on disk (SQLite commits per request); what a request still running had not committed is lost either way.
    unsafe {
        TerminateProcess(GetCurrentProcess(), code);
    }
    std::process::exit(i32::try_from(code).unwrap_or(1))
}

#[cfg(not(windows))]
fn end_now(code: u32) -> ! {
    std::process::exit(i32::try_from(code).unwrap_or(1))
}

/// One request on the app's scheme: handed to a PHP thread, answered from there; the loading page (Windows) and its
/// "painted" signal are the shell's own.
fn serve(handle: &AppHandle, webview: &str, request: http::Request<Vec<u8>>, responder: UriSchemeResponder) {
    // the loading page has painted (webview::PAINTED_PATH): its window goes on screen. Answered by the shell, not PHP.
    if request.uri().path() == webview::PAINTED_PATH {
        if webview == "main" {
            MAIN_DRAWN.store(true, Ordering::SeqCst);
        }
        if let Some(window) = handle.get_webview_window(webview) {
            reveal(&window);
        }
        responder.respond(to_http(Response { status: 204, ..Response::default() }));
        return;
    }
    // before PHP is up, and when it does not start
    if let Some(file) = webview::loading_file(request.uri().path()) {
        responder.respond(loading_file(handle, file));
        return;
    }
    let header = |name: &str| request.headers().get(name).and_then(|value| value.to_str().ok());
    if let Some(response) = update::answer(handle, request.method().as_str(), request.uri().path(), header) {
        responder.respond(to_http(response));
        return;
    }
    let Some(php) = handle.state::<PhpState>().get() else {
        responder.respond(to_http(Response::text(503, "The app is starting.")));
        return;
    };
    let (handle, label) = (handle.clone(), webview.to_string());
    php.submit(from_http(request), move |mut response| {
        sign_in(&handle, &label, &mut response);
        notify::answer(&handle, &mut response);
        responder.respond(to_http(response));
    });
}

/// The loading page or a file of its (the app's `frontendDist`, compiled into the exe), as Tauri would serve it on its
/// own origin. Not kept by the browser: an update of the app may bring another one.
fn loading_file(handle: &AppHandle, file: &str) -> http::Response<Cow<'static, [u8]>> {
    let Some(asset) = handle.asset_resolver().get_for_scheme(file.to_string(), false) else {
        return to_http(Response::text(404, "Not found."));
    };
    let mut headers =
        vec![("Content-Type".to_string(), asset.mime_type), ("Cache-Control".to_string(), "no-store".to_string())];
    headers.extend(asset.csp_header.map(|csp| ("Content-Security-Policy".to_string(), csp)));
    to_http(Response { status: 200, headers, body: asset.bytes, ..Response::default() })
}

/// A sign-in in the browser that PHP asked for ([`signin`]): started for the window `label`; a request it cannot
/// start is a 500, and why goes to `php.log`.
fn sign_in(handle: &AppHandle, label: &str, response: &mut Response) {
    match signin::take(response, cfg!(debug_assertions)) {
        None => {}
        Some(Ok(start)) => {
            if let Err(e) = signin::begin(handle, label, start) {
                noirapi_shell_php::embed::note(&format!("sign-in: {e}"));
                *response = Response::text(500, &format!("The app's sign-in could not start: {e}"));
            }
        }
        Some(Err(why)) => noirapi_shell_php::embed::note(&format!("sign-in: {why}")),
    }
}

/// What the window sent, for PHP: the method, the path and query (the scheme and host are the app's own), the
/// headers and the body.
fn from_http(request: http::Request<Vec<u8>>) -> Request {
    let (parts, body) = request.into_parts();
    let uri = parts.uri.path_and_query().map_or_else(|| "/".to_string(), ToString::to_string);
    let headers = parts
        .headers
        .iter()
        .map(|(name, value)| (name.as_str().to_string(), String::from_utf8_lossy(value.as_bytes()).into_owned()))
        .collect();

    Request { method: parts.method.as_str().to_string(), uri, headers, body }
}

/// The value of PHP's header `name` as the window takes it: visible ASCII, spaces and tabs. Anything else becomes `_`, with
/// a line in `php.log`; in a `Location` it is percent-encoded, which is the same address. The header stays: without its `Content-Disposition: attachment; filename="отчёт.html"` a file
/// would open as a page of the app, and without its `Content-Security-Policy` a page has none.
fn header_value<'a>(name: &str, value: &'a str) -> Cow<'a, str> {
    let sendable = |c: char| c == '\t' || c == ' ' || c.is_ascii_graphic();
    if value.chars().all(sendable) {
        return Cow::Borrowed(value);
    }
    if name.eq_ignore_ascii_case("Location") {
        let encoded = value.bytes().fold(String::with_capacity(value.len()), |mut out, b| {
            if b.is_ascii_graphic() {
                out.push(char::from(b));
            } else {
                let _ = write!(out, "%{b:02X}");
            }
            out
        });
        return Cow::Owned(encoded);
    }
    noirapi_shell_php::embed::note(&format!("header {name}: characters other than ASCII are sent as _"));

    Cow::Owned(value.chars().map(|c| if sendable(c) { c } else { '_' }).collect())
}

/// PHP's answer for the window; a header WebView2 would refuse (not a valid name or value) is left out, and so is
/// `Speculation-Rules` ([`webview::NO_PREFETCH_SCRIPT`]: their prefetch would not come back here).
fn to_http(response: Response) -> http::Response<Cow<'static, [u8]>> {
    // WebView2 takes an answer's bytes in memory: a file body (spooled or handed over) is read once, here
    let response = response.in_memory();
    let mut builder = http::Response::builder().status(response.status);
    for (name, value) in &response.headers {
        if name.eq_ignore_ascii_case("speculation-rules") {
            continue;
        }
        let value = header_value(name, value);
        if let (Ok(name), Ok(value)) =
            (http::HeaderName::from_bytes(name.as_bytes()), http::HeaderValue::from_str(&value))
        {
            builder = builder.header(name, value);
        }
    }

    builder.body(Cow::Owned(response.body)).unwrap_or_else(|_| {
        let mut fallback = http::Response::new(Cow::Borrowed(&b"Bad response"[..]));
        *fallback.status_mut() = http::StatusCode::INTERNAL_SERVER_ERROR;
        fallback
    })
}

/// What every window of the app does (from [`ShellConfig`]): copied into the windows' handlers.
#[derive(Debug, Clone, Copy)]
struct Behaviour {
    page: PageColors,
    documents: Option<DocumentWindow>,
    show_downloads: bool,
    download_folder: DownloadFolder,
    desktop_pages: bool,
    theme: Option<tauri::Theme>,
}

impl Behaviour {
    fn new(config: &ShellConfig, theme: Option<tauri::Theme>) -> Self {
        Self {
            page: config.page,
            documents: config.documents,
            show_downloads: config.show_downloads,
            download_folder: config.download_folder,
            desktop_pages: config.desktop_pages,
            theme,
        }
    }
}

/// A window of the app (the main one, a document): the theme, the page script, and where links, new windows and
/// downloads go.
fn app_window<'a, M: tauri::Manager<Wry>>(
    builder: WebviewWindowBuilder<'a, Wry, M>,
    handle: &AppHandle,
    label: &str,
    behaviour: Behaviour,
) -> WebviewWindowBuilder<'a, Wry, M> {
    // the page gets files dragged in from Explorer as HTML5 drop events (an upload drop zone): on Windows Tauri's own
    // handler would take them instead. A file dropped anywhere else would navigate to file:, which follow() refuses.
    // built hidden, on screen once its first page has loaded (present, reveal): WebView2 starting up is a blank window
    let mut builder = builder
        .theme(behaviour.theme)
        .additional_browser_args(&webview::browser_args())
        .visible(false)
        .on_page_load(|window, payload| {
            if payload.event() == PageLoadEvent::Finished && window.label() == "main" {
                MAIN_DRAWN.store(true, Ordering::SeqCst);
            }
            // not for the loading page: it says when it has painted (serve), which is later. WebView2's first frame
            // comes well after a page has loaded.
            if payload.event() == PageLoadEvent::Finished && !webview::is_loading_page(payload.url()) {
                reveal(&window);
            }
        })
        .disable_drag_drop_handler()
        .initialization_script(webview::NO_PREFETCH_SCRIPT);
    // WebView2 drops the file parts of a request body: files go as copies in memory (webview::UPLOAD_SCRIPT)
    if cfg!(windows) {
        builder = builder.initialization_script(webview::UPLOAD_SCRIPT);
    }
    if behaviour.desktop_pages && !cfg!(debug_assertions) {
        builder = builder.initialization_script(webview::PAGE_SCRIPT);
    }
    let pages = handle.clone();
    let opener = handle.clone();
    let label = label.to_string();
    builder = builder.on_navigation(move |url| {
        // Linux: the app's Windows address, on the loopback origin instead (the window is sent there)
        if let Some(to) = webview::on_loopback(url) {
            let (handle, label) = (pages.clone(), label.clone());
            let _ = pages.run_on_main_thread(move || {
                if let Some(window) = handle.get_webview_window(&label) {
                    let _ = window.navigate(to);
                }
            });
            return false;
        }
        follow(&pages, url)
    });
    builder = builder.on_new_window(move |url, _features| {
        let url = webview::on_loopback(&url).unwrap_or(url);
        match webview::new_window(&url, remote()) {
            // the shell opens the document window itself, once this callback has returned (a WebView2 window built
            // inside one of its own events can deadlock). Handing WebView2 a window (NewWindowResponse::Create) let
            // WebView2 load the link there itself, around the scheme handler: to whatever server listens on this PC
            // (nginx's 404 instead of a PDF).
            Target::App => {
                let handle = opener.clone();
                let _ = opener.run_on_main_thread(move || {
                    let _ = document_window(&handle, url, behaviour);
                });
                NewWindowResponse::Deny
            }
            // a page of the hosted service in a window of its own: the browser's, as any web page
            Target::Remote | Target::Outside => {
                webview::open_outside(&url);
                NewWindowResponse::Deny
            }
            Target::Refused => NewWindowResponse::Deny,
        }
    });
    // Linux: always, so the shell picks the folder (wry falls back to the current directory, the read-only install
    // folder, when the desktop has no XDG download folder configured)
    if behaviour.show_downloads || behaviour.download_folder != DownloadFolder::Downloads || cfg!(not(windows)) {
        builder = builder.on_download(move |webview, event| downloads(&webview, event, behaviour));
    }

    builder
}

/// A document (`target=_blank` to the app's own page, e.g. a PDF) in an app window: built here, so it has no browser
/// address bar. It loads its page itself, through the app's scheme, as the main window does; it shares the main
/// window's WebView2 environment and profile (the same browser arguments and data folder), so it is signed in.
/// WebView2's PDF viewer gives zoom, print and save. The window takes the document's title. `None` when documents are
/// off.
fn document_window(handle: &AppHandle, url: tauri::Url, behaviour: Behaviour) -> Option<WebviewWindow<Wry>> {
    let size = behaviour.documents?;
    let label = format!("doc-{}", NEXT_WINDOW.fetch_add(1, Ordering::Relaxed));
    let builder = WebviewWindowBuilder::new(handle, &label, WebviewUrl::External(url))
        .title(TITLE.get().cloned().unwrap_or_else(|| handle.package_info().name.clone()))
        .inner_size(size.width, size.height)
        .center()
        .on_document_title_changed(|window, title| {
            let _ = window.set_title(&title);
        });
    let window = app_window(builder, handle, &label, behaviour)
        .build()
        .inspect_err(|e| noirapi_shell_php::embed::note(&format!("window: a document window did not open: {e}")))
        .ok()?;
    paint(&window, behaviour.page);
    present(&window);

    Some(window)
}

/// Whether the window may follow `url`: the app's pages and its [`RemotePages`] yes; a web page or e-mail address goes
/// to the PC's browser or mail program instead; anything else is refused.
fn follow(_handle: &AppHandle, url: &tauri::Url) -> bool {
    match webview::target_with(url, remote()) {
        Target::App | Target::Remote => true,
        Target::Outside => {
            webview::open_outside(url);
            false
        }
        Target::Refused => false,
    }
}

/// The app's [`RemotePages`], if it has any.
fn remote() -> Option<&'static RemotePages> {
    REMOTE.get().and_then(Option::as_ref)
}

/// A download goes to the app's [`DownloadFolder`] (WebView2 names it, in Downloads; for Documents the shell moves
/// that name there, with " (2)"… when it is taken) and, once finished, is shown selected in Explorer.
fn downloads(webview: &tauri::Webview<Wry>, event: DownloadEvent<'_>, behaviour: Behaviour) -> bool {
    let documents = behaviour.download_folder == DownloadFolder::Documents;
    match event {
        // Windows' Downloads: WebView2's own choice stands
        DownloadEvent::Requested { destination, .. } if documents || cfg!(not(windows)) => {
            let path = webview.path();
            let known = if documents { path.document_dir() } else { path.download_dir() };
            // the XDG folder, else ~/Documents or ~/Downloads (made if missing)
            let dir = known.ok().or_else(|| {
                path.home_dir().ok().map(|home| home.join(if documents { "Documents" } else { "Downloads" }))
            });
            if let (Some(dir), Some(name)) = (dir, destination.file_name()) {
                let _ = std::fs::create_dir_all(&dir);
                *destination = webview::free_path(&dir, name, std::path::Path::exists);
            }
        }
        DownloadEvent::Finished { path: Some(path), success: true, .. } if behaviour.show_downloads => {
            webview::show_download(&path);
        }
        _ => {}
    }
    true
}

/// The page colour for the window's actual theme (the user's, or Windows'), instead of WebView2's white.
fn paint(window: &WebviewWindow<Wry>, page: PageColors) {
    let _ = window.set_background_color(Some(page.for_theme(window.theme().ok()).color()));
}

/// The windows shown but still cloaked ([`present`]), by label.
static CLOAKED: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Whether the main window is on screen ([`reveal`]): the app's first page waits for it ([`open_when_ready`]).
static MAIN_ON_SCREEN: AtomicBool = AtomicBool::new(false);

/// Puts a window built hidden ([`app_window`]) on screen without it being seen yet. On Windows it is shown *cloaked*:
/// shown, so its WebView2 renders the page (a hidden window's renders nothing, and showing it then shows WebView2's
/// blank start for a moment), but not drawn until [`reveal`]. Elsewhere it stays hidden until [`reveal`]. Either way it
/// appears after [`REVEAL_TIMEOUT`] at the latest.
fn present(window: &WebviewWindow<Wry>) {
    if cloak(window, true) {
        CLOAKED.lock().unwrap_or_else(PoisonError::into_inner).push(window.label().to_string());
        let _ = window.show();
    }
    let window = window.clone();
    thread::spawn(move || {
        thread::sleep(REVEAL_TIMEOUT);
        reveal(&window);
    });
}

/// Puts a window [`present`]ed on screen when its first page has painted (the loading page's signal) or loaded (any
/// other page): uncloaks it, or shows it. Later calls do nothing.
fn reveal(window: &WebviewWindow<Wry>) {
    if window.label() == "main" {
        MAIN_ON_SCREEN.store(true, Ordering::SeqCst);
    }
    if take_label(&CLOAKED, window.label()) {
        cloak(window, false);
    } else if window.is_visible().ok() == Some(false) {
        let _ = window.show();
    }
}

/// Puts a window the user asked for on top, minimised or behind other programs' windows, and gives it the keyboard if
/// Windows allows it: after a click on a notification it does not (`docs/windows-notes.md`), and a window that was
/// only behind another one would then stay there; always-on-top, set and taken off again, needs no such right.
fn bring_back(window: &WebviewWindow<Wry>) {
    let _ = window.unminimize();
    let _ = window.set_always_on_top(true);
    let _ = window.set_always_on_top(false);
    let _ = window.set_focus();
}

/// Takes `label` out of `labels`: whether it was there. The lock is free again on return: off the main thread, asking
/// a window anything (`is_visible`) waits for the main thread, which may itself be waiting for this lock.
fn take_label(labels: &Mutex<Vec<String>>, label: &str) -> bool {
    let mut labels = labels.lock().unwrap_or_else(PoisonError::into_inner);
    let at = labels.iter().position(|other| other == label);
    if let Some(at) = at {
        labels.remove(at);
    }

    at.is_some()
}

/// Cloaks or uncloaks a window (DWM): a cloaked window counts as shown but is not drawn. `false` if that failed.
#[cfg(windows)]
#[allow(unsafe_code)]
fn cloak(window: &WebviewWindow<Wry>, on: bool) -> bool {
    use std::ffi::c_void;

    const DWMWA_CLOAK: u32 = 13;
    #[link(name = "dwmapi")]
    unsafe extern "system" {
        fn DwmSetWindowAttribute(window: *mut c_void, attribute: u32, value: *const c_void, size: u32) -> i32;
    }

    let Ok(hwnd) = window.hwnd() else { return false };
    let value = i32::from(on);
    // SAFETY: a window of this process and a BOOL that lives for the call; DWM copies it
    unsafe { DwmSetWindowAttribute(hwnd.0, DWMWA_CLOAK, (&raw const value).cast(), 4) == 0 }
}

/// No cloaking outside Windows: [`present`] leaves the window hidden instead.
#[cfg(not(windows))]
fn cloak(_window: &WebviewWindow<Wry>, _on: bool) -> bool {
    false
}

/// Starts PHP, then sends the window to the app once the loading page is on screen (so the spinner is always the
/// first thing seen, however quick PHP was), or shows why it could not start.
fn open_when_ready(handle: &AppHandle, config: &ShellConfig) {
    let result = start_php(handle, config);
    // php.log is open now and GTK up: code GTK loaded from outside the system's and the app's folders (the user's
    // settings.ini modules) ends a release build (guard); a debug build notes it
    #[cfg(target_os = "linux")]
    {
        let mut own: Vec<String> = Vec::new();
        let exe_dir = std::env::current_exe().ok().and_then(|exe| exe.parent().map(std::path::Path::to_path_buf));
        for dir in [exe_dir, handle.path().resource_dir().ok()].into_iter().flatten() {
            own.push(format!("{}/", dir.display().to_string().trim_end_matches('/')));
        }
        guard::watch_code(own, |files| {
            let files = files.join(", ");
            if cfg!(debug_assertions) {
                noirapi_shell_php::embed::note(&format!("guard: code from outside the system's folders: {files}"));
            } else {
                noirapi_shell_php::embed::note(&format!("exit: code from outside the system's folders: {files}"));
                end_now(1);
            }
        });
    }
    // php.log is open now, and WebView2's browser still starting: whatever opened it, a debugging port ends a release
    // build (guard); a debug build notes it (NOIRAPI_DEVTOOLS_PORT)
    #[cfg(windows)]
    guard::watch_port(|port| {
        if cfg!(debug_assertions) {
            noirapi_shell_php::embed::note(&format!(
                "webview: a debugging port listens: {} (process {})",
                port.port, port.pid
            ));
        } else {
            noirapi_shell_php::embed::note(&format!(
                "exit: a debugging port opened: {} (process {})",
                port.port, port.pid
            ));
            end_now(1);
        }
    });

    // the window opens the first page if it is built yet; else the window does once it is (FIRST_PAGE)
    let ready = FIRST_PAGE.lock().unwrap_or_else(PoisonError::into_inner).php(result);
    if let Some(started) = ready {
        open_first_page(handle, started);
    }

    #[cfg(windows)]
    if let Some(updates) = config.updates.clone() {
        update::start(handle, updates, !config.integrity.trim().is_empty());
    }
}

/// What PHP's start gave: the window's first URL, or why PHP did not come up.
type Started = Result<String, StartError>;

/// PHP's start ([`open_when_ready`], on its own thread) and the main window (built in `setup`, on the main thread)
/// finish in either order; the second of them opens the first page ([`open_first_page`]). No timeout: a window built
/// long after PHP was ready (a slow machine: a GitHub Linux runner without a GPU took over 3 s) still gets it. With a
/// timeout the window, sent nowhere, stayed on the loading page for good.
static FIRST_PAGE: Mutex<Handoff<Started>> = Mutex::new(Handoff::Waiting);

/// Two things that finish in either order, and the result that comes with the first one ([`FIRST_PAGE`]).
#[derive(Debug, PartialEq, Eq)]
enum Handoff<T> {
    Waiting,
    /// PHP came first, with its result
    Php(T),
    /// the window came first
    Window,
    Done,
}

impl<T> Handoff<T> {
    /// PHP is ready: its result back to use now when the window is there, else kept for the window.
    fn php(&mut self, result: T) -> Option<T> {
        match std::mem::replace(self, Self::Done) {
            Self::Window => Some(result),
            Self::Waiting => {
                *self = Self::Php(result);
                None
            }
            done => {
                *self = done;
                None
            }
        }
    }

    /// The window is built: PHP's result when PHP came first, else nothing yet (PHP brings it).
    fn window(&mut self) -> Option<T> {
        match std::mem::replace(self, Self::Done) {
            Self::Php(result) => Some(result),
            Self::Waiting => {
                *self = Self::Window;
                None
            }
            done => {
                *self = done;
                None
            }
        }
    }
}

/// Sends the main window to the app's first page, or shows PHP's error in it. The window exists by now
/// ([`FIRST_PAGE`]); it goes on screen when the loading page has painted, so this waits for that if PHP was quicker (at
/// most [`REVEAL_TIMEOUT`]: the window is on screen by then anyway). Not on the main thread: it waits.
fn open_first_page(handle: &AppHandle, started: Started) {
    let waiting = Instant::now();
    while !MAIN_ON_SCREEN.load(Ordering::SeqCst) && waiting.elapsed() < REVEAL_TIMEOUT {
        thread::sleep(Duration::from_millis(10));
    }

    // in php.log: a window that stays on the loading page shows here whether the shell sent it on (never the URL:
    // on Linux it carries the start's token)
    let painted = if MAIN_ON_SCREEN.load(Ordering::SeqCst) { "painted" } else { "not painted yet" };
    match started {
        Ok(url) => match (handle.get_webview_window("main"), url.parse()) {
            (Some(window), Ok(url)) => {
                noirapi_shell_php::embed::note(&format!(
                    "window: to the app's first page {:.1} s after launch (the loading page {painted})",
                    since_launch()
                ));
                if let Err(e) = window.navigate(url) {
                    noirapi_shell_php::embed::note(&format!("window: the first page did not open: {e}"));
                }
            }
            (_, Err(e)) => show_error(handle, &format!("bad URL {url}: {e}"), ""),
            (None, _) => noirapi_shell_php::embed::note("window: no main window to open the first page in"),
        },
        Err(e) => show_error(handle, &e.message, &e.log.display().to_string()),
    }
}

/// What tells the app's PHP it runs in a release build: `NOIRAPI_RELEASE=1`, so noirapi keeps Tracy in production
/// mode whatever the app's config says (`dev`, `dev_ips`). Every request in the window comes from 127.0.0.1, so a
/// `dev_ips` entry left in a shipped config would show the user Tracy's bar and full error pages. Errors are still
/// logged to `logs\`. Debug builds set nothing: the config decides, as in development. It goes before the app's own
/// [`ShellConfig::env`]: `getenv()` answers the first of a name, so an app cannot switch it off in a release build.
fn release_env(debug: bool) -> Option<(String, String)> {
    (!debug).then(|| ("NOIRAPI_RELEASE".to_string(), "1".to_string()))
}

/// Checks the installed files, prepares the writable root, starts PHP, warms the first pages; returns the window's
/// first URL.
fn start_php(handle: &AppHandle, config: &ShellConfig) -> Result<String, StartError> {
    let early = |message: String| StartError { message, log: std::path::PathBuf::new() };
    let install_dir = handle.path().resource_dir().map_err(|e| early(format!("resource dir: {e}")))?;
    let checked = check_files(&install_dir, &config.integrity, &handle.package_info().name).map_err(early)?;
    let base = handle.path().app_local_data_dir().map_err(|e| early(format!("local data dir: {e}")))?;
    let data = DataDir::new(&base);

    let dirs: Vec<&str> = config.data_dirs.iter().map(String::as_str).collect();
    data.prepare(&config.build_id, &dirs).map_err(|e| early(format!("preparing {}: {e}", data.base().display())))?;
    let secret = data.secret().map_err(|e| early(format!("secret.key: {e}")))?;

    let mut options = EmbedOptions::bundled(&install_dir, data, &config.config_name);
    options.threads = config.threads;
    options.settings.extend(config.time_zone_setting());
    options.settings.extend(config.settings.iter().cloned());
    options.env.push((config.secret_env.clone(), secret));
    // before the app's own: getenv() answers the first of a name (sapi.c), so an app cannot switch it off
    options.env.extend(release_env(cfg!(debug_assertions)));
    options.env.extend(config.env.iter().cloned());
    let services = config.services.take();
    // always, not only for an app with services: PHP that compares a missing token with a missing header finds them equal
    let token = noirapi_shell_php::random_hex(32).map_err(|e| early(format!("service token: {e}")))?;
    options.env.push((service::TOKEN_ENV.to_string(), token.clone()));

    // Linux: the window reaches PHP over HTTP on loopback (loopback.rs), not the custom scheme
    #[cfg(not(windows))]
    let loopback = {
        let loopback =
            loopback::start(handle, &handle.config().identifier, &handle.package_info().name).map_err(early)?;
        webview::set_loopback(loopback.origin.clone());
        options.host = "127.0.0.1".to_string();
        options.port = loopback.origin.port().unwrap_or(80);
        loopback
    };

    let php = Php::start(&options)?;
    noirapi_shell_php::embed::note(&startup_note(since_launch(), cfg!(target_os = "linux")));
    noirapi_shell_php::embed::note(&checked);
    if config.single_instance && cfg!(not(windows)) {
        noirapi_shell_php::embed::note("single instance: only on Windows so far");
    }
    if config.updates.is_some() && cfg!(not(windows)) {
        noirapi_shell_php::embed::note("update: only on Windows so far");
    }
    if let Some(dropped) = DROPPED.get().filter(|dropped| !dropped.is_empty()) {
        noirapi_shell_php::embed::note(&format!("webview: a release build ignores {}", dropped.join(", ")));
    }
    // known from here on, so that closing the window during the warm-up stops PHP too
    let php = Arc::new(php);
    *handle.state::<PhpState>().0.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&php));
    for path in &config.warm_up {
        if EXITING.load(Ordering::SeqCst) {
            break;
        }
        php.warm_up(&[path]);
    }

    let state = handle.state::<ServicesState>();
    let mut state = state.0.lock().unwrap_or_else(PoisonError::into_inner);
    if !services.is_empty() && !EXITING.load(Ordering::SeqCst) {
        let notifier = handle.clone();
        let running = Services::new(&php, &token, move |response| notify::answer(&notifier, response));
        for (name, service) in services {
            noirapi_shell_php::embed::note(&format!("service {name}: starting"));
            running.spawn(&name, service);
        }
        *state = Some(running);
    }
    drop(state);

    #[cfg(not(windows))]
    return Ok(loopback.entry("/"));
    #[cfg(windows)]
    Ok(app_url("/"))
}

/// The installed files against the build's list ([`ShellConfig::sealed`]), before anything of PHP is loaded. The
/// checked files stay open, so unchangeable, until the process ends. Returns the line for `php.log`; an error is the
/// message for the person.
fn check_files(install_dir: &std::path::Path, list: &str, app: &str) -> Result<String, String> {
    let damaged = |e: String| format!("{app}'s files have been changed or damaged ({e}). Reinstall {app}.");
    let started = Instant::now();
    let Some(manifest) = Manifest::parse(list).map_err(damaged)? else {
        return Ok("integrity: not sealed (a dev build): the installed files were not checked".to_string());
    };
    let sealed = integrity::check(install_dir, &manifest).map_err(damaged)?;
    let line = format!("integrity: {} files checked in {} ms", sealed.files(), started.elapsed().as_millis());
    // held open until the process ends: nobody can swap a checked file under PHP
    std::mem::forget(sealed);

    Ok(line)
}

/// The loading page shows the error: at once when loaded, else when it finishes loading (`window.__startupError`).
fn show_error(handle: &AppHandle, message: &str, log: &str) {
    let Some(window) = handle.get_webview_window("main") else {
        return;
    };

    let args = format!(
        "{}, {}",
        serde_json::to_string(message).unwrap_or_default(),
        serde_json::to_string(log).unwrap_or_default()
    );
    let _ = window.eval(format!("window.__startupError = [{args}]; window.showError && window.showError({args});"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn php_log_tells_the_start_time_and_names_the_portal_only_for_a_slow_linux_start() {
        assert_eq!(startup_note(0.84, true), "startup: PHP up 0.8 s after launch");
        assert_eq!(startup_note(25.3, false), "startup: PHP up 25.3 s after launch", "Windows: no GTK, no portal");
        let slow = startup_note(25.3, true);
        assert!(slow.starts_with("startup: PHP up 25.3 s after launch (slow: a desktop portal"));
        assert!(slow.contains("docs/linux-notes.md"));
    }

    #[test]
    fn a_header_with_other_letters_is_sent_not_dropped() {
        let answer = |name: &str, value: &str| {
            to_http(Response {
                status: 200,
                headers: vec![(name.to_string(), value.to_string())],
                ..Response::default()
            })
        };
        let file = answer("Content-Disposition", "attachment; filename=\"отчёт 1.html\"");
        assert_eq!(file.headers()["content-disposition"], "attachment; filename=\"_____ 1.html\"");
        let csp = answer("Content-Security-Policy", "default-src 'self'\u{a0}; script-src 'none'");
        assert_eq!(csp.headers()["content-security-policy"], "default-src 'self'_; script-src 'none'");
        assert_eq!(
            answer("Location", "/клиент?a=1").headers()["location"],
            "/%D0%BA%D0%BB%D0%B8%D0%B5%D0%BD%D1%82?a=1"
        );
        assert_eq!(answer("X-Plain", "as\tit is").headers()["x-plain"], "as\tit is");
    }

    #[test]
    fn a_cloaked_window_is_taken_once_and_the_lock_is_free_again() {
        let cloaked = Mutex::new(vec!["main".to_string(), "doc-1".to_string()]);
        assert!(take_label(&cloaked, "main"));
        assert!(cloaked.try_lock().is_ok(), "free while the window is asked: the main thread may want it");
        assert!(!take_label(&cloaked, "main"), "once");
        assert_eq!(*cloaked.lock().unwrap(), ["doc-1"]);
    }

    #[test]
    fn php_is_stopped_only_when_nobody_else_holds_it() {
        let php = Arc::new("php");
        let service = Arc::clone(&php);
        let (done, wait) = mpsc::channel();
        thread::spawn(move || done.send(sole(php)));
        assert!(wait.recv_timeout(Duration::from_millis(200)).is_err(), "a service's call still holds it");
        drop(service);
        assert_eq!(wait.recv_timeout(Duration::from_secs(5)), Ok("php"));
    }

    #[test]
    fn the_first_page_opens_once_both_php_and_the_window_are_there_in_either_order() {
        // PHP first, the window later (a slow machine): the window takes PHP's result
        let mut handoff = Handoff::Waiting;
        assert_eq!(handoff.php("url"), None);
        assert_eq!(handoff.window(), Some("url"));
        assert_eq!(handoff, Handoff::Done);
        assert_eq!(handoff.window(), None, "once");

        // the window first: PHP opens it with its own result
        let mut handoff = Handoff::Waiting;
        assert_eq!(handoff.window(), None);
        assert_eq!(handoff.php("url"), Some("url"));
        assert_eq!(handoff, Handoff::Done);
        assert_eq!(handoff.php("again"), None, "once");
    }

    #[test]
    fn the_window_gets_no_speculation_rules_header() {
        let response = Response {
            status: 200,
            headers: vec![
                ("Content-Type".to_string(), "text/html".to_string()),
                ("Speculation-Rules".to_string(), "\"/rules.json\"".to_string()),
            ],
            ..Response::default()
        };
        let http = to_http(response);
        assert_eq!(http.headers().get("content-type").map(|v| v.to_str().unwrap()), Some("text/html"));
        assert!(http.headers().get("speculation-rules").is_none());
    }

    #[test]
    fn release_builds_lock_tracy_in_production_and_debug_builds_leave_it_to_the_config() {
        assert_eq!(release_env(false), Some(("NOIRAPI_RELEASE".to_string(), "1".to_string())));
        assert_eq!(release_env(true), None);
    }

    #[test]
    fn a_fixed_time_zone_wins_over_the_pcs() {
        let config = ShellConfig::new("app.desktop", "b\n").time_zone("America/Chicago");
        assert_eq!(config.time_zone_setting().as_deref(), Some("date.timezone=America/Chicago"));
        assert_eq!(config.build_id, "b");
    }

    #[test]
    fn setters_collect_in_order() {
        let config = ShellConfig::new("app.desktop", "b")
            .setting("upload_max_filesize=45M")
            .setting("post_max_size=46M")
            .data_dir("storage")
            .env("A", "1")
            .secret_env("APP_SECRET_KEY")
            .warm_up(&["/", "/login"]);
        assert_eq!(config.settings, ["upload_max_filesize=45M", "post_max_size=46M"]);
        assert_eq!(config.data_dirs, ["storage"]);
        assert_eq!(config.env, [("A".to_string(), "1".to_string())]);
        assert_eq!(config.secret_env, "APP_SECRET_KEY");
        assert_eq!(config.warm_up, ["/", "/login"]);
    }

    #[test]
    fn the_window_title_is_the_apps_own_else_the_product_name() {
        let config = ShellConfig::new("app.desktop", "b");
        assert_eq!(window_title(&config, "Acme (test)"), "Acme (test)", "no title set: productName");
        assert_eq!(window_title(&config.clone().title("Acme"), "Acme (test)"), "Acme");
        assert_eq!(window_title(&config.title("  "), "Acme (test)"), "Acme (test)", "a blank title is no title");
    }
}
