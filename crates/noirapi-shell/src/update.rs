//! An app that updates itself ([`crate::ShellConfig::updates`]), Windows only so far.
//!
//! The shell looks for a newer version some seconds after the first page and every few hours, downloads its installer in
//! the background and checks its signature. It never installs on its own: the app's page shows what it likes and asks.
//!
//! - `GET /__noirapi/update`: the state ([`Status::json`]), read once by a page that loads;
//! - `noirapi:update`, a window event with the same object in `detail`, at every change;
//! - `POST /__noirapi/update/install` with `X-Noirapi-Update: install`: 202, and the app ends, is replaced and starts
//!   again; 409 when nothing is ready. The header and the origin are checked: another site's page must not end the app.
//!
//! What is trusted: only the signature (`tauri-plugin-updater`, minisign) under the public key in the exe. It covers the
//! installer and the version it was signed for, so the unsigned manifest can neither bring other code nor pass an old
//! installer off as a new version (`requireSignedVersion`). Addresses are HTTPS, redirects and the download too; `http`
//! only for an endpoint on this PC, which is compiled in: a test build. A build that does not check its own files
//! (UNSEALED) or a debug build looks at such an endpoint only.
//!
//! The install ends the services and PHP before the installer starts, as closing the app does: it replaces `php\` and
//! `noirapi.dll`. If the installer cannot be started then, the app starts again as it was.
//!
//! History:
//! - CREATED 2026-12-23: an app whose user installed every build by hand.
//! - CHANGES 2026-12-24: a download has a largest size.

use std::sync::{Mutex, PoisonError};

use noirapi_shell_php::embed::Response;
use tauri::{AppHandle, Wry};

use crate::webview;

/// The state, for the pages.
pub const STATUS_PATH: &str = "/__noirapi/update";
/// Installs what is ready.
pub const INSTALL_PATH: &str = "/__noirapi/update/install";
/// The header (and its value) an install request carries: a page of another origin cannot send it unasked.
const INSTALL_HEADER: (&str, &str) = ("X-Noirapi-Update", "install");
/// The manifest's notes go to the page up to this many characters.
const NOTES_MAX: usize = 10_000;

/// The app's update settings.
#[derive(Debug, Clone)]
pub struct Updates {
    /// the manifest's address
    pub endpoint: String,
    /// the content of the `.pub` file of the signing key
    pub public_key: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
enum State {
    /// this build does not look for updates
    Off,
    /// none known
    None,
    Downloading,
    /// downloaded, its signature checked
    Ready,
    Installing,
    /// the install could not start
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Status {
    state: State,
    /// the version found, and what its manifest says about it (not signed: text for the page, never HTML)
    found: Option<(String, Option<String>)>,
}

static STATUS: Mutex<Status> = Mutex::new(Status { state: State::Off, found: None });

impl Status {
    fn json(&self, current: &str) -> serde_json::Value {
        let state = match self.state {
            State::Off => "off",
            State::None => "none",
            State::Downloading => "downloading",
            State::Ready => "ready",
            State::Installing => "installing",
            State::Failed => "failed",
        };
        let notes = self.found.as_ref().and_then(|(_, notes)| notes.as_deref());
        serde_json::json!({
            "state": state,
            "current": current,
            "version": self.found.as_ref().map(|(version, _)| version),
            "notes": notes.map(|notes| notes.chars().take(NOTES_MAX).collect::<String>()),
        })
    }
}

fn now() -> Status {
    STATUS.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

/// The shell's answer to a request for one of the paths above; `None`: not one of them. `header` finds a header.
pub fn answer<'a>(
    handle: &AppHandle<Wry>,
    method: &str,
    path: &str,
    header: impl Fn(&str) -> Option<&'a str>,
) -> Option<Response> {
    let status = match route(method, path, header)? {
        Route::Refused(status) => return Some(Response::text(status, "Refused")),
        Route::Status => 200,
        Route::Install => {
            if install(handle) {
                202
            } else {
                409
            }
        }
    };
    Some(Response {
        status,
        headers: vec![
            ("Content-Type".to_string(), "application/json".to_string()),
            ("Cache-Control".to_string(), "no-store".to_string()),
        ],
        body: now().json(&handle.package_info().version.to_string()).to_string().into_bytes(),
        ..Response::default()
    })
}

#[derive(Debug, PartialEq, Eq)]
enum Route {
    Status,
    Install,
    Refused(u16),
}

fn route<'a>(method: &str, path: &str, header: impl Fn(&str) -> Option<&'a str>) -> Option<Route> {
    let wanted = match path {
        STATUS_PATH => "GET",
        INSTALL_PATH => "POST",
        _ => return None,
    };
    if method != wanted {
        // OPTIONS too: a browser that asks for another origin's page (CORS) gets no permission
        return Some(Route::Refused(405));
    }
    if wanted == "GET" {
        return Some(Route::Status);
    }
    let asked = header(INSTALL_HEADER.0) == Some(INSTALL_HEADER.1);
    let foreign = header("Origin").is_some_and(|origin| !same_origin(origin))
        || header("Sec-Fetch-Site").is_some_and(|site| site != "same-origin");
    Some(if asked && !foreign { Route::Install } else { Route::Refused(403) })
}

/// Whether `origin` (the header) is that of the app's pages.
fn same_origin(origin: &str) -> bool {
    webview::app_url("/").strip_suffix('/') == Some(origin)
}

/// The event's script. JSON is JavaScript: the manifest's text stays a string.
#[cfg_attr(not(windows), allow(dead_code))]
fn event_script(status: &serde_json::Value) -> String {
    format!("window.dispatchEvent(new CustomEvent('noirapi:update', {{ detail: {status} }}));")
}

/// Whether `endpoint` is on this PC: a test build's, which may be plain HTTP.
#[cfg_attr(not(windows), allow(dead_code))]
fn is_local(endpoint: &tauri::Url) -> bool {
    endpoint.scheme() == "http" && matches!(endpoint.host_str(), Some("127.0.0.1" | "localhost"))
}

/// Whether a build may look at `endpoint`: HTTPS for one that checks its files, this PC's for any.
#[cfg_attr(not(windows), allow(dead_code))]
fn allowed(endpoint: &tauri::Url, sealed: bool) -> Result<(), &'static str> {
    if is_local(endpoint) {
        return Ok(());
    }
    if endpoint.scheme() != "https" {
        return Err("its address is not https");
    }
    if sealed { Ok(()) } else { Err("a build that does not check its files looks at a test address only") }
}

#[cfg(windows)]
pub use windows::{installing, plugin, start};

#[cfg(windows)]
use windows::install;

#[cfg(not(windows))]
fn install(_handle: &AppHandle<Wry>) -> bool {
    false
}

#[cfg(windows)]
mod windows {
    use std::cell::Cell;
    use std::future::Future as _;
    use std::pin::pin;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Mutex, PoisonError};
    use std::task::Poll;
    use std::thread;
    use std::time::Duration;

    use noirapi_shell_php::embed::note;
    use tauri::{AppHandle, Manager as _, Wry};
    use tauri_plugin_updater::{Update, UpdaterExt as _};

    use super::{STATUS, State, Status, Updates, allowed, event_script, is_local, now};
    use crate::webview;

    /// After the first page, whose own requests come first.
    const FIRST_CHECK: Duration = Duration::from_secs(10);
    /// An app that stays open for days.
    const EVERY: Duration = Duration::from_hours(4);
    /// A server that does not answer, or stops sending.
    const NETWORK_TIMEOUT: Duration = Duration::from_secs(30);
    /// No installer of an app comes near this. The signature is checked only once all of it is in memory, so whoever has
    /// the server, without the key, could fill the PC's memory otherwise.
    const MOST_BYTES: usize = 512 * 1024 * 1024;
    /// The 202 reaches the page before its window goes.
    const ANSWER_FIRST: Duration = Duration::from_millis(300);
    /// Longest between PHP's end and the process's: Windows starting the installer (a virus scanner reads it first).
    const START_TIMEOUT: Duration = Duration::from_secs(60);

    /// The installer that is ready, its signature checked.
    static READY: Mutex<Option<(Update, Vec<u8>)>> = Mutex::new(None);
    /// The app has been shut down for the installer.
    static DOWN: AtomicBool = AtomicBool::new(false);
    static INSTALLING: AtomicBool = AtomicBool::new(false);

    /// The updater plugin with the app's settings. Its commands are not open to any page (no capability names them).
    pub fn plugin(
        builder: tauri::Builder<Wry>,
        context: &mut tauri::Context<Wry>,
        updates: &Updates,
    ) -> tauri::Builder<Wry> {
        let local = updates.endpoint.parse().is_ok_and(|endpoint| is_local(&endpoint));
        context.config_mut().plugins.0.insert(
            "updater".to_string(),
            serde_json::json!({
                "endpoints": [],
                "pubkey": updates.public_key.trim(),
                "requireSignedVersion": true,
                "dangerousInsecureTransportProtocol": local,
                "windows": { "installMode": "passive" },
            }),
        );
        builder.plugin(tauri_plugin_updater::Builder::new().build())
    }

    /// Looks for updates from now on, on its own thread.
    pub fn start(handle: &AppHandle<Wry>, updates: Updates, sealed: bool) {
        let handle = handle.clone();
        thread::spawn(move || {
            let endpoint: tauri::Url = match updates.endpoint.parse() {
                Ok(endpoint) => endpoint,
                Err(e) => return note(&format!("update: off, its address is wrong: {e}")),
            };
            if let Err(why) = allowed(&endpoint, sealed && !cfg!(debug_assertions)) {
                return note(&format!("update: off, {why}"));
            }
            change(&handle, |status| status.state = State::None);
            thread::sleep(FIRST_CHECK);
            loop {
                if let Err(e) = look(&handle, &endpoint) {
                    note(&format!("update: {e}; the next try is in {} hours", EVERY.as_secs() / 3600));
                    // a version that was ready stays ready
                    let ready = READY.lock().unwrap_or_else(PoisonError::into_inner).is_some();
                    if !ready && !INSTALLING.load(Ordering::SeqCst) {
                        change(&handle, |status| *status = Status { state: State::None, found: None });
                    }
                }
                thread::sleep(EVERY);
            }
        });
    }

    fn look(handle: &AppHandle<Wry>, endpoint: &tauri::Url) -> Result<(), String> {
        let https_only = !is_local(endpoint);
        let app = handle.clone();
        let updater = handle
            .updater_builder()
            .endpoints(vec![endpoint.clone()])
            .map_err(|e| e.to_string())?
            .configure_client(move |client| {
                client.https_only(https_only).connect_timeout(NETWORK_TIMEOUT).read_timeout(NETWORK_TIMEOUT)
            })
            .on_before_exit(move || shut_down(&app))
            .build()
            .map_err(|e| e.to_string())?;
        let found = tauri::async_runtime::block_on(updater.check()).map_err(|e| format!("the check failed: {e}"))?;
        let Some(update) = found else {
            note("update: none");
            return Ok(());
        };
        let ready = now().state == State::Ready && now().found.is_some_and(|(version, _)| version == update.version);
        if ready || INSTALLING.load(Ordering::SeqCst) {
            return Ok(());
        }

        note(&format!("update: {} found, downloading", update.version));
        *READY.lock().unwrap_or_else(PoisonError::into_inner) = None;
        let found = Some((update.version.clone(), update.body.clone()));
        change(handle, |status| *status = Status { state: State::Downloading, found });
        // checks the signature, and the version in it, too
        let installer = download(&update).map_err(|e| format!("{} was not downloaded: {e}", update.version))?;
        note(&format!("update: {} is ready, {} bytes, its signature is right", update.version, installer.len()));
        *READY.lock().unwrap_or_else(PoisonError::into_inner) = Some((update, installer));
        change(handle, |status| status.state = State::Ready);
        Ok(())
    }

    /// The installer, its signature checked; given up past [`MOST_BYTES`].
    fn download(update: &Update) -> Result<Vec<u8>, String> {
        let had = Cell::new(0usize);
        let mut download = pin!(update.download(|bytes, _| had.set(had.get().saturating_add(bytes)), || {}));
        tauri::async_runtime::block_on(std::future::poll_fn(|context| match download.as_mut().poll(context) {
            Poll::Ready(result) => Poll::Ready(result.map_err(|e| e.to_string())),
            Poll::Pending if had.get() > MOST_BYTES => Poll::Ready(Err(format!("more than {MOST_BYTES} bytes"))),
            Poll::Pending => Poll::Pending,
        }))
    }

    /// Changes the state and tells the app's pages.
    fn change(handle: &AppHandle<Wry>, how: impl FnOnce(&mut Status)) {
        how(&mut STATUS.lock().unwrap_or_else(PoisonError::into_inner));
        let script = event_script(&now().json(&handle.package_info().version.to_string()));
        let app = handle.clone();
        // not waited for: the main thread may be waiting for the install (the app's exit)
        let _ = handle.run_on_main_thread(move || {
            for window in app.webview_windows().into_values() {
                if window.url().is_ok_and(|url| webview::target(&url) == webview::Target::App) {
                    let _ = window.eval(&script);
                }
            }
        });
    }

    /// Whether an install has begun: the app's own exit leaves the process to it.
    pub fn installing() -> bool {
        INSTALLING.load(Ordering::SeqCst)
    }

    /// Begins the install of what is ready; `false`: nothing is.
    pub fn install(handle: &AppHandle<Wry>) -> bool {
        let Some((update, installer)) = READY.lock().unwrap_or_else(PoisonError::into_inner).take() else {
            return false;
        };
        INSTALLING.store(true, Ordering::SeqCst);
        STATUS.lock().unwrap_or_else(PoisonError::into_inner).state = State::Installing;
        let handle = handle.clone();
        thread::spawn(move || {
            thread::sleep(ANSWER_FIRST);
            change(&handle, |_| {});
            note(&format!("update: installing {}", update.version));
            // ends the process when the installer has started, and returns only if it has not
            let failed = match update.install(&installer) {
                Ok(()) => "the installer did not start".to_string(),
                Err(e) => e.to_string(),
            };
            note(&format!("update: {} was not installed: {failed}", update.version));
            if DOWN.load(Ordering::SeqCst) {
                note("update: starting the app again");
                if let Ok(exe) = std::env::current_exe() {
                    let _ = std::process::Command::new(exe).spawn();
                }
                crate::end_now(1);
            }
            *READY.lock().unwrap_or_else(PoisonError::into_inner) = Some((update, installer));
            INSTALLING.store(false, Ordering::SeqCst);
            change(&handle, |status| status.state = State::Failed);
        });
        true
    }

    /// The updater's last step before it starts the installer and ends the process.
    fn shut_down(handle: &AppHandle<Wry>) {
        DOWN.store(true, Ordering::SeqCst);
        // the app that starts next waits until this process has gone (single)
        crate::single::ending(&handle.config().identifier);
        // the process's normal end may wait for a lock a PHP request holds: then it ends the hard way
        thread::spawn(|| {
            thread::sleep(START_TIMEOUT);
            note("update: the process did not end by itself; ending it");
            crate::end_now(0);
        });
        for window in handle.webview_windows().into_values() {
            let _ = window.hide();
        }
        crate::shut_down(handle);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(method: &str, path: &str, headers: &[(&str, &'static str)]) -> Option<Route> {
        route(method, path, |name| headers.iter().find(|(key, _)| *key == name).map(|(_, value)| *value))
    }

    #[test]
    fn only_the_apps_own_page_starts_an_install() {
        let asked = ("X-Noirapi-Update", "install");
        assert_eq!(ask("POST", INSTALL_PATH, &[asked]), Some(Route::Install));
        assert_eq!(ask("POST", INSTALL_PATH, &[asked, ("Sec-Fetch-Site", "same-origin")]), Some(Route::Install));
        assert_eq!(ask("POST", INSTALL_PATH, &[]), Some(Route::Refused(403)), "a form of another site");
        assert_eq!(ask("POST", INSTALL_PATH, &[asked, ("Origin", "https://example.com")]), Some(Route::Refused(403)));
        assert_eq!(ask("POST", INSTALL_PATH, &[asked, ("Origin", "null")]), Some(Route::Refused(403)));
        assert_eq!(ask("POST", INSTALL_PATH, &[asked, ("Sec-Fetch-Site", "cross-site")]), Some(Route::Refused(403)));
        assert_eq!(ask("GET", INSTALL_PATH, &[asked]), Some(Route::Refused(405)), "a link");
        assert_eq!(ask("OPTIONS", INSTALL_PATH, &[]), Some(Route::Refused(405)), "no CORS permission");
        assert_eq!(ask("GET", STATUS_PATH, &[]), Some(Route::Status));
        assert_eq!(ask("GET", "/__noirapi/updates", &[]), None, "PHP's");
    }

    #[test]
    fn a_released_build_looks_at_https_only() {
        let allowed = |url: &str, sealed| allowed(&url.parse().unwrap(), sealed).is_ok();
        assert!(allowed("https://example.com/update.json", true));
        assert!(!allowed("https://example.com/update.json", false), "UNSEALED or debug");
        assert!(!allowed("http://example.com/update.json", true));
        assert!(!allowed("http://127.0.0.1.example.com/update.json", true));
        assert!(allowed("http://127.0.0.1:8123/update.json", true), "a test build");
        assert!(allowed("http://localhost:8123/update.json", false));
        assert!(!allowed("file:///c:/update.json", true));
    }

    #[test]
    fn the_page_gets_the_manifests_text_as_text() {
        let status =
            Status { state: State::Ready, found: Some(("0.1.2".to_string(), Some("</script>'\"\n".to_string()))) };
        let json = status.json("0.1.1");
        assert_eq!(json["state"], "ready");
        assert_eq!((&json["current"], &json["version"]), (&"0.1.1".into(), &"0.1.2".into()));
        assert_eq!(
            event_script(&json),
            r#"window.dispatchEvent(new CustomEvent('noirapi:update', { detail: {"current":"0.1.1","notes":"</script>'\"\n","state":"ready","version":"0.1.2"} }));"#
        );
        let none = Status { state: State::None, found: None }.json("0.1.1");
        assert!(none["version"].is_null() && none["notes"].is_null());
        let long = Status { state: State::Ready, found: Some((String::new(), Some("я".repeat(NOTES_MAX + 5)))) };
        assert_eq!(long.json("")["notes"].as_str().unwrap().chars().count(), NOTES_MAX);
    }
}
