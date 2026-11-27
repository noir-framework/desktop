//! The common desktop shell of noirapi apps.
//!
//! An app is the same PHP code as its hosted version, sealed into one signed, prebuilt `app.phar` next to `php\` in
//! a read-only install dir. Its own Tauri crate (in the app's repo) is a `main.rs` that fills a [`ShellConfig`] and
//! calls [`run`] with `tauri::generate_context!()`, plus `tauri.conf.json` and the icons:
//!
//! ```ignore
//! noirapi_shell::run(
//!     ShellConfig::new("myapp.desktop", include_str!("../../build/build-id"))
//!         .setting("upload_max_filesize=45M")
//!         .data_dir("storage")
//!         .warm_up(&["/", "/admin/"]),
//!     tauri::generate_context!(),
//! );
//! ```
//!
//! What happens at launch:
//! 1. PHP starts first (`noirapi-shell-php`), before the window is built, so the two start in parallel.
//! 2. The window shows the app's loading page (`frontendDist`) until PHP reports that it listens.
//! 3. The first pages are requested once (warm-up: OPcache compiles while WebView2 is still starting).
//! 4. The window goes to the gate URL, which sets the per-launch cookie, then to `/`.
//! 5. On exit (or a crash: the Job Object) PHP ends with the shell.
//!
//! In the window (module [`webview`], each part switchable in [`ShellConfig`]): the page colour and the user's colour
//! mode (`data\ui-theme`) from the first frame, so nothing flashes white; documents behind `target=_blank` links (a
//! PDF) in app windows of their own, signed in, without an address bar; downloads shown in Explorer; web links in the
//! PC's browser; no right-click menu and no touchpad back/forward swipe (release builds).
//!
//! Every PHP setting is on the command line (`-n -d …`); the writable root is `%LOCALAPPDATA%\<identifier>\`
//! (`NOIRAPI_DATA`); the per-install secret (`data\secret.key`) reaches PHP in the environment variable the app
//! names ([`ShellConfig::secret_env`]). The PHP time zone is the PC's, unless the app fixes one.
//!
//! History:
//! - CREATED 2026-11-27 from an earlier app's `desktop/src-tauri/src/lib.rs` (the window half), for the common shell
//!   (`the plan`, step S0): the app supplies names, settings and folders through [`ShellConfig`]; the PC's time zone
//!   replaces an earlier app's hard-coded `Europe/Paris` (its PLAN §8.1).
//! - CHANGES 2026-11-27: an earlier app's window work since the extraction (no flash at start, PDF windows, downloads
//!   in Explorer, no right-click menu or swipe navigation) as [`webview`] and `ShellConfig` switches; links outside
//!   the app open in the PC's browser instead of the app window.

pub mod webview;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use noirapi_shell_php::{CliServer, DataDir, ServerOptions, StartError};
use tauri::webview::{DownloadEvent, NewWindowResponse};
use tauri::{AppHandle, Manager as _, RunEvent, WebviewUrl, WebviewWindow, WebviewWindowBuilder, Wry};

use webview::Target;
pub use webview::{DocumentWindow, PageColors, Rgb};

/// Labels of the document windows: each needs its own.
static NEXT_WINDOW: AtomicUsize = AtomicUsize::new(1);

/// What an app tells the shell. Built with [`ShellConfig::new`] and the chained setters.
#[derive(Debug, Clone)]
pub struct ShellConfig {
    /// the app's desktop config name (`CONFIG`), prebuilt into the archive
    pub config_name: String,
    /// the archive's build (`build/build-id`, compiled in): `temp\` is emptied when it changes
    pub build_id: String,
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
    /// a fixed PHP time zone; `None`: the PC's
    pub time_zone: Option<String>,
    pub window: WindowSize,
    /// the window's colour before the first page paints, light and dark: the app's page background
    pub page: PageColors,
    /// `target=_blank` links to the app's own pages open in app windows of this size; `None`: refused
    pub documents: Option<DocumentWindow>,
    /// a finished download is shown selected in Explorer
    pub show_downloads: bool,
    /// [`webview::PAGE_SCRIPT`] in release builds: no right-click menu outside text fields, no swipe navigation
    pub desktop_pages: bool,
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
            secret_env: "NOIRAPI_SECRET_KEY".to_string(),
            settings: Vec::new(),
            env: Vec::new(),
            data_dirs: Vec::new(),
            warm_up: vec!["/".to_string()],
            time_zone: None,
            window: WindowSize::default(),
            page: PageColors::default(),
            documents: Some(DocumentWindow::default()),
            show_downloads: true,
            desktop_pages: true,
        }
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

    /// `false` keeps the browser's right-click menu and swipe navigation on the app's pages.
    #[must_use]
    pub fn desktop_pages(mut self, on: bool) -> Self {
        self.desktop_pages = on;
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

/// The running PHP, stopped on exit.
#[derive(Default)]
struct PhpState(Mutex<Option<CliServer>>);

/// Starts the app: PHP, the window, and PHP's end with the shell. Returns when the app exits.
pub fn run(config: ShellConfig, context: tauri::Context<Wry>) {
    let window = config.window;
    let built = tauri::Builder::default()
        .manage(PhpState::default())
        .setup(move |app| {
            // PHP first: it starts while WebView2 is still being created
            let handle = app.handle().clone();
            let behaviour = config.clone();
            thread::spawn(move || open_when_ready(&handle, &config));

            // the colour mode the user picked in the app, else Windows' own (None)
            let data = app.path().app_local_data_dir().ok().map(|base| DataDir::new(&base).data());
            let theme = data.as_deref().and_then(webview::ui_theme);
            let title = app.package_info().name.clone();
            let builder = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                .title(title)
                .inner_size(window.width, window.height)
                .min_inner_size(window.min_width, window.min_height)
                .center();
            let behaviour = Behaviour::new(&behaviour, theme);
            let main = app_window(builder, app.handle(), behaviour).build()?;
            paint(&main, behaviour.page);

            Ok(())
        })
        .build(context);

    let app = match built {
        Ok(app) => app,
        Err(e) => {
            eprintln!("error while building the desktop app: {e}");
            std::process::exit(1);
        }
    };

    app.run(|handle, event| {
        if let RunEvent::Exit = event {
            let state = handle.state::<PhpState>();
            // dropping the server stops PHP
            drop(state.0.lock().unwrap_or_else(PoisonError::into_inner).take());
        }
    });
}

/// What every window of the app does (from [`ShellConfig`]): copied into the windows' handlers.
#[derive(Debug, Clone, Copy)]
struct Behaviour {
    page: PageColors,
    documents: Option<DocumentWindow>,
    show_downloads: bool,
    desktop_pages: bool,
    theme: Option<tauri::Theme>,
}

impl Behaviour {
    fn new(config: &ShellConfig, theme: Option<tauri::Theme>) -> Self {
        Self {
            page: config.page,
            documents: config.documents,
            show_downloads: config.show_downloads,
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
    behaviour: Behaviour,
) -> WebviewWindowBuilder<'a, Wry, M> {
    let mut builder = builder.theme(behaviour.theme);
    if behaviour.desktop_pages && !cfg!(debug_assertions) {
        builder = builder.initialization_script(webview::PAGE_SCRIPT);
    }
    let pages = handle.clone();
    let opener = handle.clone();
    builder =
        builder.on_navigation(move |url| follow(&pages, url)).on_new_window(
            move |url, features| match webview::target(&url, app_port(&opener)) {
                Target::App => document_window(&opener, url, features, behaviour)
                    .map_or(NewWindowResponse::Deny, |window| NewWindowResponse::Create { window }),
                Target::Outside => {
                    webview::open_outside(&url);
                    NewWindowResponse::Deny
                }
                Target::Refused => NewWindowResponse::Deny,
            },
        );
    if behaviour.show_downloads {
        builder = builder.on_download(downloads);
    }

    builder
}

/// A document (`target=_blank` to the app's own page, e.g. a PDF) in an app window: built here, so it has no browser
/// address bar, and in the opener's WebView2 environment (`window_features`), so it shares the session. WebView2's PDF
/// viewer gives zoom, print and save. The window takes the document's title. `None` when documents are off.
fn document_window(
    handle: &AppHandle,
    url: tauri::Url,
    features: tauri::webview::NewWindowFeatures,
    behaviour: Behaviour,
) -> Option<WebviewWindow<Wry>> {
    let size = behaviour.documents?;
    let label = format!("doc-{}", NEXT_WINDOW.fetch_add(1, Ordering::Relaxed));
    let builder = WebviewWindowBuilder::new(handle, label, WebviewUrl::External(url))
        .window_features(features)
        .title(handle.package_info().name.clone())
        .inner_size(size.width, size.height)
        .center()
        .on_document_title_changed(|window, title| {
            let _ = window.set_title(&title);
        });
    let window = app_window(builder, handle, behaviour).build().ok()?;
    paint(&window, behaviour.page);

    Some(window)
}

/// Whether the window may follow `url`: the app's pages yes; a web page or e-mail address goes to the PC's browser or
/// mail program instead; anything else is refused.
fn follow(handle: &AppHandle, url: &tauri::Url) -> bool {
    match webview::target(url, app_port(handle)) {
        Target::App => true,
        Target::Outside => {
            webview::open_outside(url);
            false
        }
        Target::Refused => false,
    }
}

/// A finished download (saved in Downloads, as in a browser) is shown in Explorer.
fn downloads(_webview: tauri::Webview<Wry>, event: DownloadEvent<'_>) -> bool {
    if let DownloadEvent::Finished { path: Some(path), success: true, .. } = event {
        webview::show_download(&path);
    }
    true
}

/// The page colour for the window's actual theme (the user's, or Windows'), instead of WebView2's white.
fn paint(window: &WebviewWindow<Wry>, page: PageColors) {
    let _ = window.set_background_color(Some(page.for_theme(window.theme().ok()).color()));
}

/// The port of the app's PHP server, once it is up.
fn app_port(handle: &AppHandle) -> Option<u16> {
    handle.state::<PhpState>().0.lock().unwrap_or_else(PoisonError::into_inner).as_ref().map(CliServer::port)
}

/// Starts PHP, then sends the window to the app, or shows why it could not start.
fn open_when_ready(handle: &AppHandle, config: &ShellConfig) {
    let result = start_php(handle, config);

    // the window is built right after this thread starts; wait for it if PHP was quicker
    for _ in 0..200 {
        if handle.get_webview_window("main").is_some() {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }

    match result {
        Ok(url) => match (handle.get_webview_window("main"), url.parse()) {
            (Some(window), Ok(url)) => {
                let _ = window.navigate(url);
            }
            (_, Err(e)) => show_error(handle, &format!("bad URL {url}: {e}"), ""),
            (None, _) => {}
        },
        Err(e) => show_error(handle, &e.message, &e.log.display().to_string()),
    }
}

/// Prepares the writable root, starts PHP, warms the first pages; returns the window's first URL.
fn start_php(handle: &AppHandle, config: &ShellConfig) -> Result<String, StartError> {
    let early = |message: String| StartError { message, log: std::path::PathBuf::new() };
    let install_dir = handle.path().resource_dir().map_err(|e| early(format!("resource dir: {e}")))?;
    let base = handle.path().app_local_data_dir().map_err(|e| early(format!("local data dir: {e}")))?;
    let data = DataDir::new(&base);

    let dirs: Vec<&str> = config.data_dirs.iter().map(String::as_str).collect();
    data.prepare(&config.build_id, &dirs).map_err(|e| early(format!("preparing {}: {e}", data.base().display())))?;
    let secret = data.secret().map_err(|e| early(format!("secret.key: {e}")))?;

    let mut options = ServerOptions::bundled(&install_dir, data, &config.config_name, &handle.config().identifier);
    options.settings.extend(config.time_zone_setting());
    options.settings.extend(config.settings.iter().cloned());
    options.env.push((config.secret_env.clone(), secret));
    options.env.extend(config.env.iter().cloned());

    let server = CliServer::start(&options)?;
    let paths: Vec<&str> = config.warm_up.iter().map(String::as_str).collect();
    server.warm_up(&paths);
    let url = server.login_url();

    *handle.state::<PhpState>().0.lock().unwrap_or_else(PoisonError::into_inner) = Some(server);

    Ok(url)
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
}
