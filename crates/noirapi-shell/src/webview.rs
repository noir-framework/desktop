//! How the app's pages behave in the window: the colours before the first paint, which links stay in the app, where
//! documents and downloads go, and the page script that makes a web page feel like a desktop app.
//!
//! History:
//! - CREATED 2026-11-27: no flash at start, PDFs in an app window, downloads shown in Explorer, no right-click menu,
//!   no touchpad back/forward swipe, in the shell so every app has them.
//! - CHANGES 2026-11-27: the page script writes CSSOM (`style.overscrollBehaviorX`) instead of inserting a `<style>`,
//!   which a strict CSP refuses (e.g. noirapi's `csp: default`).
//! - CHANGES 2026-11-28: the app's pages are the custom scheme (`app_url()`, `http://app.localhost` on Windows) instead
//!   of `http://127.0.0.1:<port>`; `target()` no longer needs the port. The loading page's "painted" signal
//!   ([`PAINTED_PATH`]) and [`BROWSER_ARGS`], so a window goes on screen with its page already drawn.
//! - CHANGES 2026-11-28: [`RemotePages`]: chosen pages of one other origin (an app's sign-in to its hosted service)
//!   stay in the window ([`Target::Remote`]); the rest of that origin still goes to the PC's browser.
//! - CHANGES 2026-11-28: [`NO_PREFETCH_SCRIPT`]: a page's speculation rules are taken out; their prefetch went to the
//!   network, around the scheme, and a server on this PC (nginx) answered the app's `/` in the window.
//! - CHANGES 2026-12-22: [`UPLOAD_SCRIPT`]: a slow copy of a picked file no longer replaces a file picked after it.
//! - CHANGES 2026-12-22: [`UPLOAD_SCRIPT`]: a picked file that cannot be read leaves the input; its form was never sent.
//! - CHANGES 2026-12-22: [`target`]: `https://app.localhost` and its other ports are refused like any other server on
//!   this PC: WebView2 takes https there past the scheme handler, to whatever listens.
//! - CHANGES 2026-12-23: [`loading_page`]: on Windows the loading page is on the app's own origin ([`LOADING_PATH`]):
//!   from Tauri's, the window was white for a moment before the app's first page.
//! - CHANGES 2026-12-24: security review: [`open_outside`] checks the scheme itself, encodes what a command line would
//!   split, and asks Windows, not Explorer, whose command line an address could write switches into; [`is_app_path`] refuses control characters; [`RemotePages`] are https; a `data:` page
//!   gets no window of its own ([`new_window`]).

use std::fmt::Write as _;
use std::path::Path;
use std::sync::OnceLock;

use tauri::Url;

/// An RGB colour (alpha is always opaque).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    #[must_use]
    pub fn color(self) -> tauri::window::Color {
        tauri::window::Color(self.0, self.1, self.2, 0xff)
    }
}

/// The app's page background, light and dark: the loading page's background (it has none of its own) and what the
/// window shows until the first page paints where nothing holds the loading page on screen ([`loading_page`]). Without
/// it WebView2 paints white.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageColors {
    pub light: Rgb,
    pub dark: Rgb,
}

impl Default for PageColors {
    /// the colours the default loading page (`build/templates/frontend/index.html`) was drawn for
    fn default() -> Self {
        Self { light: Rgb(0xf4, 0xf8, 0xfc), dark: Rgb(0x0e, 0x16, 0x21) }
    }
}

impl PageColors {
    #[must_use]
    pub fn for_theme(self, theme: Option<tauri::Theme>) -> Rgb {
        if matches!(theme, Some(tauri::Theme::Dark)) { self.dark } else { self.light }
    }
}

/// WebView2's browser arguments, the same for every window of the app (they share one WebView2 environment): wry's
/// defaults (no mini menu on selected text or in PDFs, no `SmartScreen`) plus no native-occlusion check. Chromium treats a
/// cloaked window as covered and draws nothing in it; without the check the window shown cloaked at launch
/// (`present`) has its page painted before it goes on screen. The cost: a covered window keeps drawing.
pub const BROWSER_ARGS: &str =
    "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,CalculateNativeWinOcclusion";

/// [`BROWSER_ARGS`], plus the browser's debugging port on `127.0.0.1:<port>` when `NOIRAPI_DEVTOOLS_PORT` says so, **in debug builds
/// only**: a shipped app never opens it (anything on the PC could drive the signed-in window through it). For tests
/// that drive the window, e.g. putting files from disk in a file input (the Windows CI). A release build also drops
/// WebView2's own switches for that ([`crate::guard`]).
#[must_use]
pub fn browser_args() -> String {
    devtools_args(cfg!(debug_assertions), std::env::var("NOIRAPI_DEVTOOLS_PORT").ok().as_deref())
}

fn devtools_args(debug: bool, port: Option<&str>) -> String {
    match port.and_then(|port| port.trim().parse::<u16>().ok()) {
        Some(port) if debug && port > 0 => format!("{BROWSER_ARGS} --remote-debugging-port={port}"),
        _ => BROWSER_ARGS.to_string(),
    }
}

/// The path the loading page requests on the app's scheme once it has painted (two animation frames): the shell
/// answers it itself and puts the window on screen.
pub const PAINTED_PATH: &str = "/__noirapi/painted";

/// Windows: the path of the loading page on the app's scheme ([`loading_page`]). The shell answers it, and what is
/// under it, from the app's bundled frontend, not PHP.
pub const LOADING_PATH: &str = "/__noirapi/loading/";

/// The main window's first address, the loading page. On Windows it is on the app's own origin: Chromium then keeps
/// it on screen until the app's first page has painted. From another origin (Tauri's `http://tauri.localhost`) the
/// window was blank in between: white for 30-70 ms, whatever its background colour, and with a loading page that takes
/// a little longer to draw the blank came first and the page was never seen (measured 2026-12-23,
/// docs/windows-notes.md). Elsewhere it is Tauri's own.
#[must_use]
pub fn loading_page() -> tauri::WebviewUrl {
    match app_url(LOADING_PATH).parse() {
        Ok(url) if cfg!(windows) => tauri::WebviewUrl::External(url),
        _ => tauri::WebviewUrl::App("index.html".into()),
    }
}

/// The file of the app's bundled frontend that a request on the app's scheme is for ([`LOADING_PATH`]): `index.html`
/// for the loading page itself, `None` for the app's pages.
#[must_use]
pub fn loading_file(path: &str) -> Option<&str> {
    let file = path.strip_prefix(LOADING_PATH)?;
    Some(if file.is_empty() { "index.html" } else { file })
}

/// Whether `url` is the loading page ([`loading_page`]; Tauri's own scheme: `tauri://localhost`, on Windows
/// `http://tauri.localhost/`), not one of the app's pages.
#[must_use]
pub fn is_loading_page(url: &Url) -> bool {
    let host = url.host_str();
    url.scheme() == "tauri"
        || host == Some("tauri.localhost")
        || (host == Some(APP_HOST) && url.path().starts_with(LOADING_PATH))
}

/// Size of the windows that documents (a PDF behind a `target=_blank` link) open in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DocumentWindow {
    pub width: f64,
    pub height: f64,
}

impl Default for DocumentWindow {
    fn default() -> Self {
        Self { width: 960.0, height: 1040.0 }
    }
}

/// The file in `data\` where the app writes the colour mode its user picked, so the window has it before PHP is up.
pub const UI_THEME_FILE: &str = "ui-theme";

/// The colour mode the app wrote to `data\ui-theme`: `light`, `dark`, or `None` (`auto`, no file yet: Windows' own).
/// The window theme also sets WebView2's `prefers-color-scheme`, which the loading page and an app's auto mode follow.
#[must_use]
pub fn ui_theme(data: &Path) -> Option<tauri::Theme> {
    parse_theme(&std::fs::read_to_string(data.join(UI_THEME_FILE)).ok()?)
}

fn parse_theme(text: &str) -> Option<tauri::Theme> {
    match text.trim() {
        "light" => Some(tauri::Theme::Light),
        "dark" => Some(tauri::Theme::Dark),
        _ => None,
    }
}

/// Where a link the page follows (or opens in a new window) belongs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// the app itself (its pages on the custom scheme) or the shell's own loading page: stays in the app
    App,
    /// one of [`RemotePages`] (an app's sign-in to its hosted service): stays in the window it was followed in; a new
    /// window for it goes to the PC's browser
    Remote,
    /// a web page or an e-mail address: the PC's browser or mail program
    Outside,
    /// anything else (`file:`, `javascript:`, a server on this PC, …): refused
    Refused,
}

/// The custom URI scheme the app's pages are served on (`noirapi-shell`'s scheme handler, PHP inside the shell).
pub const SCHEME: &str = "app";
/// The host the app's pages have on Windows, where WebView2 sees a custom scheme as `http://<scheme>.localhost`.
pub const APP_HOST: &str = "app.localhost";

/// Linux: the origin the app's pages are served on (`crate::loopback`, `http://127.0.0.1:<port>`), set once at start.
/// WebKitGTK keeps no cookies for a custom scheme, follows no redirect from one and crashes on a request body with a
/// file in it, so on Linux the window talks HTTP to the shell over loopback instead.
static LOOPBACK: OnceLock<Url> = OnceLock::new();

/// Sets the app's loopback origin (Linux), before any window loads an app page. Later calls change nothing.
pub fn set_loopback(origin: Url) {
    let _ = LOOPBACK.set(origin);
}

/// Whether `url` is on the app's loopback origin, when it has one.
fn is_loopback(url: &Url) -> bool {
    LOOPBACK.get().is_some_and(|origin| same_origin(url, origin))
}

/// Linux: `http://app.localhost/<path>` (the app's address on Windows, e.g. an OAuth `redirect_uri` registered once
/// for both) as the same path on the loopback origin; `None` for any other URL, or on Windows. Nothing serves
/// `app.localhost` on Linux: followed as it is, it would reach whatever listens on port 80.
#[must_use]
pub fn on_loopback(url: &Url) -> Option<Url> {
    LOOPBACK.get().and_then(|origin| rebase(url, origin))
}

/// `url` on `origin` when it is one of the app's Windows addresses (`http(s)://app.localhost`).
fn rebase(url: &Url, origin: &Url) -> Option<Url> {
    if !matches!(url.scheme(), "http" | "https") || url.host_str() != Some(APP_HOST) {
        return None;
    }
    let mut on = origin.clone();
    on.set_path(url.path());
    on.set_query(url.query());
    on.set_fragment(url.fragment());
    Some(on)
}

/// The same scheme, host and port.
fn same_origin(url: &Url, origin: &Url) -> bool {
    url.scheme() == origin.scheme() && url.host_str() == origin.host_str() && url.port() == origin.port()
}

/// The address of one of the app's pages: `http://app.localhost<path>` on Windows; on Linux the loopback origin
/// (`http://127.0.0.1:<port><path>`), or `app://localhost<path>` before it is set (the tests).
#[must_use]
pub fn app_url(path: &str) -> String {
    if cfg!(windows) {
        return format!("http://{APP_HOST}{path}");
    }
    match LOOPBACK.get() {
        Some(origin) => format!("{}{path}", origin.as_str().trim_end_matches('/')),
        None => format!("{SCHEME}://localhost{path}"),
    }
}

/// Whether `path` is a path of the app (`/…`, with or without a query) and can lead nowhere else: not `//host/…`, no
/// backslash, which a browser reads as a slash, and no control character: a browser leaves tabs and line breaks out of
/// an address, so `/<tab>/host` is `//host` to it.
#[must_use]
pub fn is_app_path(path: &str) -> bool {
    path.starts_with('/') && !path.starts_with("//") && !path.contains(|c: char| c == '\\' || c.is_control())
}

/// `url`'s place: the app's own pages (the custom scheme: `http://app.localhost`, `app://localhost`; on Linux the
/// loopback origin) and the loading page, the app's bundled frontend (`tauri://localhost`, `http://tauri.localhost` on
/// Windows), stay in the app; no other TCP port of this PC is ever the app.
#[must_use]
pub fn target(url: &Url) -> Target {
    let host = url.host_str();
    if is_loopback(url) {
        return Target::App;
    }
    match url.scheme() {
        "http" if url.port().is_none() && (host == Some(APP_HOST) || host == Some("tauri.localhost")) => Target::App,
        SCHEME | "tauri" if host == Some("localhost") => Target::App,
        "about" | "data" | "blob" => Target::App,
        "http" | "https" if host.is_some_and(|host| !is_this_pc(host)) => Target::Outside,
        "mailto" => Target::Outside,
        _ => Target::Refused,
    }
}

/// [`target`], with an app's [`RemotePages`] first: they stay in the window, even on a server on this PC (a
/// development server).
#[must_use]
pub fn target_with(url: &Url, remote: Option<&RemotePages>) -> Target {
    if remote.is_some_and(|pages| pages.contains(url)) { Target::Remote } else { target(url) }
}

/// Where a link that asks for a new window belongs: as [`target_with`], but a `data:` page gets none. Browsers refuse to
/// open one from a link, as whoever wrote the link wrote the page too; the shell opens the window itself, so that
/// check is not made there, and the page would look like the app's.
#[must_use]
pub fn new_window(url: &Url, remote: Option<&RemotePages>) -> Target {
    if url.scheme() == "data" { Target::Refused } else { target_with(url, remote) }
}

/// Pages of one other origin that stay in the app's window instead of going to the PC's browser
/// (`ShellConfig::remote_pages`): an app's sign-in to its hosted service, whose last step sends the window back to the
/// app's own page. Only the listed paths: the rest of that origin is an ordinary web page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemotePages {
    /// scheme, host and port, e.g. `https://example.com` (no path)
    origin: Url,
    /// exact paths, or prefixes ending in `*` (`/users/*`)
    paths: Vec<String>,
}

impl RemotePages {
    /// `origin`: `https://host[:port]`, nothing after the host; `paths`: exact (`/`, `/oauth/authorize`) or a prefix
    /// ending in `*` (`/users/*`). `http` only for a development server on this PC: anyone on the network could put
    /// their own page in place of one that comes over it, in the app's window, without an address to see.
    ///
    /// # Errors
    /// The origin is not an https address of a host alone (or http on this PC), or a path does not start with `/`.
    pub fn new(origin: &str, paths: &[&str]) -> Result<Self, String> {
        let url: Url = origin.parse().map_err(|e| format!("remote origin {origin}: {e}"))?;
        if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() || url.path() != "/" {
            return Err(format!(
                "remote origin {origin}: an http(s) address of a host alone, e.g. https://example.com"
            ));
        }
        if url.scheme() == "http" && !url.host_str().is_some_and(is_this_pc) {
            return Err(format!("remote origin {origin}: https, or a server on this PC"));
        }
        if let Some(bad) = paths.iter().find(|path| !path.starts_with('/')) {
            return Err(format!("remote page {bad}: a path starting with /"));
        }

        Ok(Self { origin: url, paths: paths.iter().map(ToString::to_string).collect() })
    }

    /// The origin, as `scheme://host[:port]` (no trailing slash).
    #[must_use]
    pub fn origin(&self) -> String {
        self.origin.as_str().trim_end_matches('/').to_string()
    }

    /// Whether `url` is one of these pages: the same scheme, host and port, and a listed path.
    #[must_use]
    pub fn contains(&self, url: &Url) -> bool {
        let same = url.scheme() == self.origin.scheme()
            && url.host_str() == self.origin.host_str()
            && url.port_or_known_default() == self.origin.port_or_known_default();
        same && self.paths.iter().any(|path| match path.strip_suffix('*') {
            Some(prefix) => url.path().starts_with(prefix),
            None => url.path() == path,
        })
    }
}

/// A host name for this PC itself (another local server is not the app's, and not a web page either).
fn is_this_pc(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "[::1]" | "0.0.0.0")
        || host.ends_with(".localhost")
        || host.starts_with("127.")
}

/// Hands a web address or `mailto:` to the system (the default browser or mail program): `ShellExecuteEx` on Windows, `open`
/// on macOS, `xdg-open` on Linux. Only http(s) and mailto, whatever the caller checked: the system would start a program
/// for a `file:` address, and hand others to whatever is registered for them.
pub fn open_outside(url: &Url) {
    let Some(address) = outside_address(url) else { return };
    #[cfg(windows)]
    shell_open(&address);
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(address).spawn();
    #[cfg(all(not(windows), not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(address).spawn();
}

/// Opens `address` with the program Windows has for its scheme. Not `explorer <address>`: Explorer reads its command line
/// by rules of its own, commas between its switches and the paths to open, and an address may hold them all.
#[cfg(windows)]
#[allow(unsafe_code)]
fn shell_open(address: &str) {
    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
    };
    use windows_sys::Win32::UI::Shell::{SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW};
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let file: Vec<u16> = address.encode_utf16().chain(std::iter::once(0)).collect();
    // on a thread of its own, with the COM a program's shell extension may need: the window does not wait for the browser
    std::thread::spawn(move || {
        let verb: Vec<u16> = "open\0".encode_utf16().collect();
        // SAFETY: this new thread's own COM, ended below when it began
        let com =
            unsafe { CoInitializeEx(std::ptr::null(), (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32) };
        let mut info = SHELLEXECUTEINFOW {
            cbSize: u32::try_from(size_of::<SHELLEXECUTEINFOW>()).unwrap_or(0),
            // NOASYNC: done with the strings and this thread when it returns
            fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
            lpVerb: verb.as_ptr(),
            lpFile: file.as_ptr(),
            nShow: SW_SHOWNORMAL,
            ..Default::default()
        };
        // SAFETY: the struct has its size set, and its two strings are NUL-terminated and outlive the call
        if unsafe { ShellExecuteExW(&raw mut info) } == 0 {
            let e = std::io::Error::last_os_error();
            noirapi_shell_php::embed::note(&format!("link: Windows did not open it: {e}"));
        }
        if com >= 0 {
            // SAFETY: CoInitializeEx succeeded on this thread
            unsafe { CoUninitialize() };
        }
    });
}

/// `url` as one argument that no program reads as more than an address; `None` for a scheme that is not the web's or
/// mail's. A page writes the address, and `Url` leaves quotes, spaces and backslashes in a `mailto:` as they are: a
/// quote would end the argument in the command line Windows builds for the mail program. They go percent-encoded, which
/// it reads as the same text.
fn outside_address(url: &Url) -> Option<String> {
    if !matches!(url.scheme(), "http" | "https" | "mailto") {
        return None;
    }
    let mut address = String::with_capacity(url.as_str().len());
    for c in url.as_str().chars() {
        match c {
            '"' | '\'' | '\\' | '<' | '>' | '|' | '^' | '`' | ' ' => {
                let _ = write!(address, "%{:02X}", u32::from(c));
            }
            // Url has encoded these already
            c if c.is_control() => return None,
            c => address.push(c),
        }
    }

    Some(address)
}

/// Where WebKitGTK 4.1 keeps the processes it starts for a window, by distribution: Debian and Ubuntu (x64, arm64),
/// Fedora and openSUSE, Arch. The first that exists is the system's.
pub const WEBKIT_HELPER_DIRS: [&str; 4] = [
    "/usr/lib/x86_64-linux-gnu/webkit2gtk-4.1",
    "/usr/lib/aarch64-linux-gnu/webkit2gtk-4.1",
    "/usr/libexec/webkit2gtk-4.1",
    "/usr/lib/webkit2gtk-4.1",
];

/// The processes WebKitGTK starts for every window: without either it ends the app at once (`g_error`, a trap), so
/// the shell looks first ([`webkit_helpers_problem`]).
pub const WEBKIT_HELPERS: [&str; 2] = ["WebKitWebProcess", "WebKitNetworkProcess"];

/// Why WebKitGTK could not start its processes, for the message ([`crate::alert::no_webview`]); `None` when they are
/// there and can run, or when none of [`WEBKIT_HELPER_DIRS`] exists (an unknown layout: the web view's own error then).
/// `executable` is `None` for a missing file.
pub fn webkit_helpers_problem(
    dirs: &[&str],
    is_dir: impl Fn(&Path) -> bool,
    executable: impl Fn(&Path) -> Option<bool>,
) -> Option<String> {
    let dir = dirs.iter().map(Path::new).find(|dir| is_dir(dir))?;
    WEBKIT_HELPERS.iter().find_map(|helper| {
        let path = dir.join(helper);
        match executable(&path) {
            Some(true) => None,
            Some(false) => Some(format!("{} cannot be run (it is not executable).", path.display())),
            None => Some(format!("{} is missing.", path.display())),
        }
    })
}

/// [`webkit_helpers_problem`] on this system.
#[cfg(target_os = "linux")]
#[must_use]
pub fn webkit_helpers_problem_here() -> Option<String> {
    use std::os::unix::fs::PermissionsExt;
    webkit_helpers_problem(&WEBKIT_HELPER_DIRS, Path::is_dir, |path| {
        std::fs::metadata(path).ok().map(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
    })
}

/// Where downloads are saved ([`crate::ShellConfig::download_folder`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DownloadFolder {
    /// the user's Downloads, as a browser does
    #[default]
    Downloads,
    /// the user's Documents (an app's own documents: reports, exports)
    Documents,
}

/// `name` in `dir`, or the first free `name (2).ext`, `name (3).ext`…, as Windows names a copy; `exists` says whether
/// a path is taken.
pub fn free_path(dir: &Path, name: &std::ffi::OsStr, exists: impl Fn(&Path) -> bool) -> std::path::PathBuf {
    let first = dir.join(name);
    if !exists(&first) {
        return first;
    }
    let name = Path::new(name);
    let stem = name.file_stem().unwrap_or_default().to_string_lossy();
    let ext = name.extension().map(|ext| format!(".{}", ext.to_string_lossy())).unwrap_or_default();
    // Windows stops long before this many copies of one name
    (2..10_000).map(|n| dir.join(format!("{stem} ({n}){ext}"))).find(|path| !exists(path)).unwrap_or(first)
}

/// Shows a finished download selected in Explorer (macOS: Finder; Linux: the file manager). `/select,"<path>"` as Explorer reads it: Rust would quote the
/// whole argument (`"/select,C:\…"`) when the path has a space, and Explorer then opened Documents instead.
pub fn show_download(path: &Path) {
    #[cfg(windows)]
    let _ = {
        use std::os::windows::process::CommandExt as _;
        std::process::Command::new("explorer").raw_arg(format!("/select,\"{}\"", path.display())).spawn()
    };
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg("-R").arg(path).spawn();
    // Linux: the desktop's file manager with the file selected (FileManager1, as GNOME Files, Dolphin and Nemo
    // offer it), else its folder in whatever opens folders; on a thread, as it waits for D-Bus
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        let path = path.to_path_buf();
        std::thread::spawn(move || {
            let uri = Url::from_file_path(&path).map(String::from).unwrap_or_default();
            let shown = std::process::Command::new("dbus-send")
                .args(["--session", "--print-reply", "--dest=org.freedesktop.FileManager1", "--type=method_call"])
                .args(["/org/freedesktop/FileManager1", "org.freedesktop.FileManager1.ShowItems"])
                .arg(format!("array:string:{uri}"))
                .arg("string:")
                .output()
                .is_ok_and(|out| out.status.success());
            if !shown && let Some(folder) = path.parent() {
                let _ = std::process::Command::new("xdg-open").arg(folder).spawn();
            }
        });
    }
}

/// Runs at the start of every page in the app's windows (Tauri initialization script; it needs no IPC, so the app's
/// pages still have none), in release builds only, so a debug build keeps the context menu with Inspect:
/// - no right-click menu (Back, Reload, Save as, Print…), except in text fields, which keep cut, copy and paste;
/// - no back/forward on a two-finger touchpad swipe: that is Chromium's overscroll history navigation, which
///   `overscroll-behavior-x: none` stops (wry already turns off the touch-screen swipe);
/// - `<html data-desktop>`, for an app's own desktop-only CSS.
///
/// It adds nothing that a page's Content Security Policy governs (no `<style>`, no inline style markup, no
/// `<script>`): WebView2 runs the script itself whatever the CSP says, but an element it inserted would be refused
/// under noirapi's strict CSP (`style-src 'self' 'nonce-…'`). Listeners, attributes and CSSOM writes
/// (`element.style.x = …`) are allowed.
pub const PAGE_SCRIPT: &str = r#"(() => {
    const editable = (node) => node instanceof Element
        && node.closest('input, textarea, select, [contenteditable]:not([contenteditable="false"])');
    document.addEventListener('contextmenu', (event) => {
        if (!editable(event.target)) {
            event.preventDefault();
        }
    }, true);
    const desktop = () => {
        const root = document.documentElement;
        if (root) {
            root.style.overscrollBehaviorX = 'none';
            root.setAttribute('data-desktop', '');
        }
        if (document.body) {
            document.body.style.overscrollBehaviorX = 'none';
        }
    };
    desktop();
    document.addEventListener('DOMContentLoaded', desktop, { once: true });
})();"#;

/// Runs at the start of every page in the app's windows, debug builds too: a page's speculation rules
/// (`<script type="speculationrules">`, e.g. prefetch while the pointer rests on a link) are taken out before the page
/// has them. WebView2 sends such a prefetch to the network, not to the app's scheme handler, and Chromium resolves
/// every `*.localhost` to this PC (no `--host-resolver-rules` mapping changes that): a server there answers instead of
/// the app. With a web server on port 80 of the PC (a local nginx), a link to `/` showed "Welcome to nginx!" in the window.
/// The parser runs the observer's callback before it runs a `</script>` it has just read, so the rules never apply; a
/// script that inserts some later has them taken out before any prefetch starts. The `Speculation-Rules` header is
/// left out of the app's responses (`to_http`). In the app's window nothing is lost: its pages come from PHP inside
/// the shell, in milliseconds.
pub const NO_PREFETCH_SCRIPT: &str = r"(() => {
    const rules = (node) => node.nodeName === 'SCRIPT' && node.type.trim().toLowerCase() === 'speculationrules';
    new MutationObserver((changes) => {
        for (const change of changes) {
            for (const node of change.addedNodes) {
                if (rules(node)) {
                    node.remove();
                }
            }
        }
    }).observe(document, { childList: true, subtree: true });
})();";

/// Runs at the start of every page in the app's windows on Windows, debug builds too: files the page sends become copies
/// in memory first. WebView2 hands the shell's scheme handler a request body without the parts that point at a file
/// on disk, so a file the user picked or dropped reached PHP empty (0 bytes), through a form and through `fetch` or
/// XHR alike, while the same bytes built in memory arrived whole (found 2026-11-29 in a real app; WebView2 157).
/// - a file input's files are replaced by copies as soon as they are picked or dropped (`change`), so a plain form
///   submit sends the copies; a submit while a copy is still being made waits for it (`submit` event and
///   `form.submit()`). A copy that ends after the user has picked another file, or the form was reset, is dropped,
///   and a file that cannot be read is taken out of the input;
/// - a `FormData`, `File` or `Blob` body given to `fetch` or `XMLHttpRequest.send` is copied before it goes, and so is
///   a `Request` with a body.
///
/// Copies are kept in a `WeakSet`, so nothing is copied twice. A big file costs its size in memory until it is sent.
/// It adds no elements, so a strict CSP is no obstacle.
pub const UPLOAD_SCRIPT: &str = r"(() => {
    const copies = new WeakSet();
    const copied = (blob) => !(blob instanceof Blob) || copies.has(blob);
    const copy = async (blob) => {
        if (copied(blob)) {
            return blob;
        }
        const bytes = await blob.arrayBuffer();
        const made = blob instanceof File
            ? new File([bytes], blob.name, { type: blob.type, lastModified: blob.lastModified })
            : new Blob([bytes], { type: blob.type });
        copies.add(made);
        return made;
    };
    const formCopy = async (form) => {
        const made = new FormData();
        for (const [name, value] of form.entries()) {
            if (value instanceof File) {
                made.append(name, await copy(value), value.name);
            } else {
                made.append(name, value);
            }
        }
        return made;
    };
    const needsCopy = (body) => body instanceof FormData
        ? [...body.values()].some((value) => !copied(value))
        : !copied(body);
    const bodyCopy = (body) => body instanceof FormData ? formCopy(body) : copy(body);

    const fetchFirst = window.fetch;
    window.fetch = async function (input, init) {
        if (init && init.body != null && needsCopy(init.body)) {
            init = { ...init, body: await bodyCopy(init.body) };
        } else if (input instanceof Request && input.body !== null && !(init && 'body' in init)) {
            input = new Request(input, { body: await input.clone().arrayBuffer() });
        }
        return fetchFirst.call(this, input, init);
    };

    const sendFirst = XMLHttpRequest.prototype.send;
    XMLHttpRequest.prototype.send = function (body) {
        if (body != null && (body instanceof FormData || body instanceof Blob) && needsCopy(body)) {
            bodyCopy(body).then((made) => sendFirst.call(this, made), () => sendFirst.call(this, body));
            return;
        }
        return sendFirst.call(this, body);
    };

    const pending = new Set();
    // the copies go into the input only while it still holds the files they were made of: a big file's copy can end
    // after the user has picked another file or the form was reset
    const holds = (input, files) => input.files.length === files.length
        && files.every((file, i) => input.files[i] === file);
    const copyInput = (input) => {
        const picked = [...(input.files ?? [])];
        if (picked.every(copied)) {
            return null;
        }
        const work = Promise.all(picked.map(copy)).then((files) => {
            if (!holds(input, picked)) {
                return;
            }
            const list = new DataTransfer();
            files.forEach((file) => list.items.add(file));
            input.files = list.files;
            [...input.files].forEach((file) => copies.add(file));
        }).catch((error) => {
            // deleted or locked meanwhile: it could only be sent empty. The input is emptied, and the page told, so the
            // form answers as with no file chosen
            console.error('A picked file cannot be read:', error);
            if (holds(input, picked)) {
                input.value = '';
                input.dispatchEvent(new Event('change', { bubbles: true }));
            }
        }).finally(() => pending.delete(work));
        pending.add(work);
        return work;
    };
    const fileInput = (node) => node instanceof HTMLInputElement && node.type === 'file';
    document.addEventListener('change', (event) => {
        if (fileInput(event.target)) {
            copyInput(event.target);
        }
    }, true);
    // a form sent before its files are copies: copy them, then send it again
    const ready = (form) => {
        const work = [...form.elements].filter(fileInput).map(copyInput).filter(Boolean);
        return work.length === 0 && pending.size === 0 ? null : Promise.all([...work, ...pending]);
    };
    document.addEventListener('submit', (event) => {
        const form = event.target;
        const waiting = form instanceof HTMLFormElement ? ready(form) : null;
        if (waiting) {
            event.preventDefault();
            event.stopImmediatePropagation();
            const submitter = event.submitter;
            waiting.then(() => form.requestSubmit(submitter && submitter.form === form ? submitter : undefined));
        }
    }, true);
    const submitFirst = HTMLFormElement.prototype.submit;
    HTMLFormElement.prototype.submit = function () {
        const waiting = ready(this);
        if (waiting) {
            // again from the start: another file may have been picked meanwhile
            waiting.then(() => HTMLFormElement.prototype.submit.call(this));
            return;
        }
        return submitFirst.call(this);
    };
})();";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn webkit_helpers_that_are_missing_or_cannot_run_are_named_and_an_unknown_layout_is_left_alone() {
        let dirs = ["/a/webkit2gtk-4.1", "/b/webkit2gtk-4.1"];
        let only_b = |dir: &Path| dir == Path::new("/b/webkit2gtk-4.1");
        let all_fine = |_: &Path| Some(true);
        assert_eq!(webkit_helpers_problem(&dirs, only_b, all_fine), None);
        let web_not_executable = |path: &Path| Some(path != Path::new("/b/webkit2gtk-4.1/WebKitWebProcess"));
        assert_eq!(
            webkit_helpers_problem(&dirs, only_b, web_not_executable).as_deref(),
            Some("/b/webkit2gtk-4.1/WebKitWebProcess cannot be run (it is not executable).")
        );
        let network_missing =
            |path: &Path| (path != Path::new("/b/webkit2gtk-4.1/WebKitNetworkProcess")).then_some(true);
        assert_eq!(
            webkit_helpers_problem(&dirs, only_b, network_missing).as_deref(),
            Some("/b/webkit2gtk-4.1/WebKitNetworkProcess is missing.")
        );
        assert_eq!(webkit_helpers_problem(&dirs, |_: &Path| false, |_: &Path| None), None, "an unknown layout");
    }

    #[test]
    fn devtools_open_only_in_debug_builds_and_only_when_asked() {
        assert_eq!(devtools_args(true, Some("9333")), format!("{BROWSER_ARGS} --remote-debugging-port=9333"));
        assert_eq!(devtools_args(false, Some("9333")), BROWSER_ARGS, "never in a release build");
        assert_eq!(devtools_args(true, None), BROWSER_ARGS);
        assert_eq!(devtools_args(true, Some("x --bad")), BROWSER_ARGS, "a port, nothing else");
        assert_eq!(devtools_args(true, Some("0")), BROWSER_ARGS);
    }

    #[test]
    fn files_are_sent_as_copies_in_memory() {
        for hook in [
            "window.fetch = async function",
            "XMLHttpRequest.prototype.send = function",
            "document.addEventListener('change'",
            "document.addEventListener('submit'",
            "HTMLFormElement.prototype.submit = function",
            "input.files = list.files",
            "if (!holds(input, picked))",
        ] {
            assert!(UPLOAD_SCRIPT.contains(hook), "{hook}");
        }
        for refused in ["createElement(", "innerHTML", "insertAdjacentHTML"] {
            assert!(!UPLOAD_SCRIPT.contains(refused), "{refused}");
        }
    }

    #[test]
    fn speculation_rules_are_taken_out_wherever_they_are_added() {
        assert!(NO_PREFETCH_SCRIPT.contains("=== 'speculationrules'"));
        assert!(NO_PREFETCH_SCRIPT.contains(".observe(document, { childList: true, subtree: true })"));
        assert!(NO_PREFETCH_SCRIPT.contains("node.remove()"));
    }

    #[test]
    fn the_loading_page_is_told_from_the_apps_pages() {
        assert!(is_loading_page(&"http://tauri.localhost/".parse().unwrap()));
        assert!(is_loading_page(&"tauri://localhost/index.html".parse().unwrap()));
        assert!(is_loading_page(&"http://app.localhost/__noirapi/loading/".parse().unwrap()));
        assert!(!is_loading_page(&"http://app.localhost/?next=/__noirapi/loading/".parse().unwrap()));
        assert!(!is_loading_page(&"http://app.localhost/".parse().unwrap()));
        assert!(!is_loading_page(&"https://example.com/".parse().unwrap()));
    }

    #[test]
    fn the_page_script_adds_nothing_a_strict_csp_refuses() {
        for refused in [
            "createElement('style')",
            "createElement('script')",
            "innerHTML",
            "insertAdjacentHTML",
            "setAttribute('style'",
        ] {
            assert!(!PAGE_SCRIPT.contains(refused), "{refused}");
        }
        assert!(PAGE_SCRIPT.contains("style.overscrollBehaviorX = 'none'"));
    }

    fn url(text: &str) -> Url {
        text.parse().unwrap_or_else(|e| panic!("{text}: {e}"))
    }

    #[test]
    fn the_apps_own_pages_and_loading_page_stay_in_the_app() {
        assert_eq!(target(&url("http://app.localhost/reports/1.pdf")), Target::App);
        assert_eq!(target(&url("app://localhost/admin/")), Target::App);
        assert_eq!(target(&url("http://tauri.localhost/index.html")), Target::App);
        assert_eq!(target(&url("tauri://localhost/index.html")), Target::App);
    }

    #[test]
    fn a_server_on_this_pc_is_refused() {
        assert_eq!(target(&url("http://127.0.0.1:8123/")), Target::Refused, "the app has no port any more");
        assert_eq!(target(&url("http://localhost:8123/")), Target::Refused);
        assert_eq!(target(&url("http://[::1]:8123/")), Target::Refused);
        assert_eq!(target(&url("http://127.0.0.2/")), Target::Refused);
        assert_eq!(target(&url("http://admin.localhost/")), Target::Refused);
        assert_eq!(target(&url("https://app.localhost/")), Target::Refused, "not the scheme's: a server on this PC");
        assert_eq!(target(&url("http://app.localhost:8080/")), Target::Refused, "another port");
        assert_eq!(target(&url("app://elsewhere/")), Target::Refused);
    }

    #[test]
    fn remote_pages_stay_in_the_window_and_the_rest_of_that_origin_goes_out() {
        let pages = RemotePages::new("https://hosted.example", &["/", "/users/*", "/oauth/authorize"]).unwrap();
        let remote = Some(&pages);
        assert_eq!(target_with(&url("https://hosted.example/"), remote), Target::Remote);
        assert_eq!(target_with(&url("https://hosted.example/users/login2fa"), remote), Target::Remote);
        assert_eq!(target_with(&url("https://hosted.example/oauth/authorize?client_id=x"), remote), Target::Remote);
        assert_eq!(target_with(&url("https://hosted.example/admin/"), remote), Target::Outside);
        assert_eq!(target_with(&url("http://hosted.example/"), remote), Target::Outside, "another scheme");
        assert_eq!(target_with(&url("https://hosted.example:8443/"), remote), Target::Outside, "another port");
        assert_eq!(target_with(&url("https://other.example/"), remote), Target::Outside);
        assert_eq!(target_with(&url("http://app.localhost/remote/callback"), remote), Target::App);
        assert_eq!(pages.origin(), "https://hosted.example");

        // a development server on this PC, when it is the configured origin; other ports stay refused
        let dev = RemotePages::new("http://localhost:8080", &["/oauth/authorize"]).unwrap();
        assert_eq!(target_with(&url("http://localhost:8080/oauth/authorize"), Some(&dev)), Target::Remote);
        assert_eq!(target_with(&url("http://localhost:8081/oauth/authorize"), Some(&dev)), Target::Refused);

        assert!(RemotePages::new("https://hosted.example/path", &["/"]).is_err());
        assert!(RemotePages::new("file:///c:/", &["/"]).is_err());
        assert!(RemotePages::new("http://hosted.example", &["/"]).is_err(), "anyone on the way could change it");
        assert!(RemotePages::new("https://hosted.example", &["users"]).is_err());
    }

    #[test]
    fn a_taken_name_gets_windows_copy_number() {
        let dir = Path::new("/docs");
        let taken = ["/docs/report 1.pdf", "/docs/report 1 (2).pdf", "/docs/notes"];
        let exists = |path: &Path| taken.iter().any(|t| Path::new(t) == path);
        assert_eq!(free_path(dir, "new.pdf".as_ref(), exists), Path::new("/docs/new.pdf"));
        assert_eq!(free_path(dir, "report 1.pdf".as_ref(), exists), Path::new("/docs/report 1 (3).pdf"));
        assert_eq!(free_path(dir, "notes".as_ref(), exists), Path::new("/docs/notes (2)"));
    }

    #[test]
    fn the_windows_address_is_the_loopback_origin_on_linux() {
        let origin = url("http://127.0.0.1:50000");
        assert_eq!(
            rebase(&url("http://app.localhost/remote/callback?code=x&state=y#f"), &origin),
            Some(url("http://127.0.0.1:50000/remote/callback?code=x&state=y#f"))
        );
        assert_eq!(rebase(&url("http://admin.localhost/"), &origin), None);
        assert_eq!(rebase(&url("https://example.com/"), &origin), None);
    }

    #[test]
    fn only_the_apps_own_loopback_port_is_the_app() {
        let origin = url("http://127.0.0.1:50000");
        assert!(same_origin(&url("http://127.0.0.1:50000/reports?a=1"), &origin));
        assert!(!same_origin(&url("http://127.0.0.1:50001/"), &origin), "another server on this PC");
        assert!(!same_origin(&url("http://localhost:50000/"), &origin), "another host name");
        assert!(!same_origin(&url("https://127.0.0.1:50000/"), &origin));
    }

    #[test]
    fn app_urls_are_the_schemes() {
        let expected = if cfg!(windows) { "http://app.localhost/admin/" } else { "app://localhost/admin/" };
        assert_eq!(app_url("/admin/"), expected);
        assert_eq!(target(&url(&app_url("/"))), Target::App);
    }

    #[test]
    fn an_app_path_leads_nowhere_else() {
        assert!(is_app_path("/") && is_app_path("/statements?new=1"));
        for other in [
            "",
            "statements",
            "//example.com",
            "/\\example.com",
            "https://example.com/",
            "/\t/example.com",
            "/\n/example.com",
            "/a\r\nSet-Cookie: x",
        ] {
            assert!(!is_app_path(other), "{other:?}");
        }
        // why: this is what a browser makes of it
        let page = url("http://app.localhost/");
        assert_eq!(page.join("/\t/example.com").unwrap().host_str(), Some("example.com"));
    }

    #[test]
    fn the_system_gets_one_web_or_mail_address_and_nothing_else() {
        let same = |text: &str| assert_eq!(outside_address(&url(text)).as_deref(), Some(text));
        same("https://example.com/help?a=1,2&b=%20c#part");
        same("mailto:office@example.com?subject=Hello%20there&body=a%0Ab");
        assert_eq!(
            outside_address(&url(r#"mailto:a" /select,"C:\x y.exe"#)).as_deref(),
            Some("mailto:a%22%20/select,%22C:%5Cx%20y.exe"),
            "nothing that ends the argument in the mail program's command line"
        );
        for refused in
            ["file:///c:/windows/system32/calc.exe", "ms-settings:", "javascript:alert(1)", "app://localhost/"]
        {
            assert_eq!(outside_address(&url(refused)), None, "{refused}");
        }
    }

    #[test]
    fn a_data_page_gets_no_window_of_its_own() {
        assert_eq!(new_window(&url("data:text/html,<h1>Sign in</h1>"), None), Target::Refused);
        assert_eq!(new_window(&url("blob:http://app.localhost/1b9d"), None), Target::App, "a PDF the page made");
        assert_eq!(new_window(&url("https://example.com/"), None), Target::Outside);
    }

    #[test]
    fn web_pages_and_mail_go_outside() {
        assert_eq!(target(&url("https://example.com/help")), Target::Outside);
        assert_eq!(target(&url("http://example.com/")), Target::Outside);
        assert_eq!(target(&url("mailto:office@example.com")), Target::Outside);
    }

    #[test]
    fn the_loading_page_and_its_files_come_from_the_bundled_frontend() {
        assert_eq!(loading_file("/__noirapi/loading/"), Some("index.html"));
        assert_eq!(loading_file("/__noirapi/loading/img/logo.svg"), Some("img/logo.svg"));
        assert_eq!(loading_file("/"), None);
        assert_eq!(loading_file(PAINTED_PATH), None);
        assert_eq!(loading_file("/docs/__noirapi/loading/"), None);
    }

    #[test]
    fn the_theme_file_says_light_dark_or_nothing() {
        assert_eq!(parse_theme("dark\n"), Some(tauri::Theme::Dark));
        assert_eq!(parse_theme(" light "), Some(tauri::Theme::Light));
        assert_eq!(parse_theme("auto"), None);
        assert_eq!(parse_theme(""), None);
        assert_eq!(ui_theme(Path::new("/nonexistent-noirapi-dir")), None);
    }

    #[test]
    fn the_page_colour_follows_the_theme() {
        let colors = PageColors::default();
        assert_eq!(colors.for_theme(Some(tauri::Theme::Dark)), Rgb(0x0e, 0x16, 0x21));
        assert_eq!(colors.for_theme(Some(tauri::Theme::Light)), Rgb(0xf4, 0xf8, 0xfc));
        assert_eq!(colors.for_theme(None), Rgb(0xf4, 0xf8, 0xfc));
    }
}
