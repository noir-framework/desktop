//! Desktop notifications an app's PHP asks for: work that ends while the user looks at another program ("Sync
//! finished, 12 new statements").
//!
//! PHP answers any request with `X-Noirapi-Notify`, a query string (`http_build_query()`, so any text is safe in it):
//!
//! ```php
//! header('X-Noirapi-Notify: ' . http_build_query([
//!     'title' => 'Sync finished',          // needed
//!     'body'  => '12 new statements',      // optional
//!     'open'  => '/statements?new=1',      // optional: where a click takes the window
//! ]));
//! ```
//!
//! - The window's requests and a service's ([`crate::ShellConfig::service`]) alike: most such work runs in a service.
//!   `header(…, false)` adds a second notification to the same answer. The header never reaches the page.
//! - **Not while the app is in front**: the user sees the page then, which says it itself. PHP need not know.
//! - A click brings the main window back, minimised or not, and takes it to `open`: a path of the app, nothing else.
//!   Without `open` the window stays on its page. The page there may keep its place, e.g. with an edit not saved yet:
//!
//!   ```js
//!   addEventListener('noirapi:open', (event) => {
//!       if (unsaved) {
//!           event.preventDefault();        // the window stays
//!           offer(event.detail.path);      // the app's own way to say it, e.g. a link
//!       }
//!   });
//!   ```
//! - The window comes on top but without the keyboard: Windows keeps the focus on
//!   the notification, and gives it only to an app with a COM activator registered (`docs/windows-notes.md`).
//! - A bad header (no title, an `open` that is no path of the app) is a line in `php.log`; the answer goes on as it is.
//!   `php.log` never holds a notification's text.
//!
//! Windows shows them under the app's name and icon, which it finds by the app's identifier: the installer writes it
//! into the Start menu shortcut. A build run without being installed has none, and Windows drops its notifications.
//! Clicks are reported to the running process, so nothing happens for one left over after the app has closed.
//! Elsewhere than on Windows `php.log` notes the notification and nothing is shown (the ports are not finished).
//!
//! History:
//! - CREATED 2026-12-23: for an app whose sync ends while its window is minimised.

use noirapi_shell_php::Response;
use noirapi_shell_php::embed::note;
use tauri::{AppHandle, Url, Wry};

/// The header with a notification.
pub const HEADER: &str = "X-Noirapi-Notify";
/// What fits in Windows' box, and more: longer texts are cut.
const TITLE_CHARS: usize = 120;
const BODY_CHARS: usize = 400;

/// A notification PHP asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Notice {
    title: String,
    body: String,
    /// the app's path a click opens
    open: Option<String>,
}

/// Shows the notifications in `response`, if PHP asked for any, and takes their headers out of it. Returns at once.
pub fn answer(handle: &AppHandle<Wry>, response: &mut Response) {
    for notice in take(response) {
        match notice {
            Ok(notice) => show(handle, notice),
            Err(why) => note(&format!("notification: {why}")),
        }
    }
}

/// Takes the notifications out of `response`; one that cannot be shown comes back as `Err`, for `php.log`.
fn take(response: &mut Response) -> Vec<Result<Notice, String>> {
    let (ours, rest) = std::mem::take(&mut response.headers)
        .into_iter()
        .partition::<Vec<_>, _>(|(name, _)| name.eq_ignore_ascii_case(HEADER));
    response.headers = rest;

    ours.iter().map(|(_, value)| parse(value)).collect()
}

fn parse(value: &str) -> Result<Notice, String> {
    let url = Url::parse(&format!("http://app.invalid/?{value}")).map_err(|e| format!("{HEADER}: {e}"))?;
    let field = |name: &str| url.query_pairs().find(|(key, _)| key == name).map(|(_, value)| value.into_owned());

    let title = text(&field("title").unwrap_or_default(), TITLE_CHARS);
    if title.is_empty() {
        return Err(format!("{HEADER} has no title"));
    }
    let open = field("open").filter(|path| !path.is_empty());
    if open.as_deref().is_some_and(|path| !crate::webview::is_app_path(path)) {
        return Err(format!("{HEADER}: open must be a path of the app, e.g. /statements"));
    }

    Ok(Notice { title, body: text(&field("body").unwrap_or_default(), BODY_CHARS), open })
}

/// `value` without what XML has no way to write (control characters, but line breaks stay), cut to `max` characters.
fn text(value: &str, max: usize) -> String {
    let written = |c: &char| *c == '\n' || !(c.is_control() || matches!(c, '\u{fffe}' | '\u{ffff}'));
    let clean: String = value.trim().chars().filter(written).collect();
    if clean.chars().count() <= max {
        return clean;
    }

    clean.chars().take(max - 1).chain(['…']).collect()
}

/// Windows' description of the notification.
#[cfg_attr(not(windows), allow(dead_code))]
fn xml(notice: &Notice) -> String {
    let escape = |text: &str| text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let title = escape(&notice.title);
    let body = if notice.body.is_empty() { String::new() } else { format!("<text>{}</text>", escape(&notice.body)) };

    format!(r#"<toast><visual><binding template="ToastGeneric"><text>{title}</text>{body}</binding></visual></toast>"#)
}

/// Asks the page before the window leaves it for `path`: `noirapi:open`, which it may cancel.
#[cfg_attr(not(windows), allow(dead_code))]
fn open_script(path: &str) -> String {
    let path = serde_json::Value::from(path);
    format!(
        "(() => {{ const path = {path}; if (window.dispatchEvent(new CustomEvent('noirapi:open', \
         {{ cancelable: true, detail: {{ path }} }}))) {{ location.assign(path); }} }})();"
    )
}

/// A click: the main window comes back, on `open` when there is one.
#[cfg_attr(not(windows), allow(dead_code))]
fn clicked(handle: &AppHandle<Wry>, open: Option<String>) {
    use tauri::Manager as _;

    note("notification: clicked");
    let app = handle.clone();
    let _ = handle.run_on_main_thread(move || {
        let Some(window) = app.get_webview_window("main") else { return };
        let _ = window.unminimize();
        // on top of the other programs' windows: Windows refuses set_focus here (the notification keeps the focus), and
        // a window that was only behind another one would stay there
        let _ = window.set_always_on_top(true);
        let _ = window.set_always_on_top(false);
        let _ = window.set_focus();
        let Some(path) = open else { return };
        // the app's page may keep its place; another site's (the hosted sign-in) is not asked
        let ours = window.url().is_ok_and(|url| crate::webview::target(&url) == crate::webview::Target::App);
        if ours && window.eval(open_script(&path)).is_ok() {
            return;
        }
        if let Ok(url) = crate::webview::app_url(&path).parse() {
            let _ = window.navigate(url);
        }
    });
}

#[cfg(not(windows))]
fn show(_handle: &AppHandle<Wry>, _notice: Notice) {
    note("notification: not shown, only Windows has them so far");
}

/// On a thread of its own: the first one of a start takes Windows a moment, and PHP's answer does not wait for it.
#[cfg(windows)]
fn show(handle: &AppHandle<Wry>, notice: Notice) {
    if in_front() {
        note("notification: not shown, the app is in front");
        return;
    }
    let handle = handle.clone();
    std::thread::spawn(move || match toast(&handle, &notice) {
        Ok(()) => note("notification: given to Windows"),
        Err(e) => note(&format!("notification: not shown: {e}")),
    });
}

/// Whether the window in front is one of the app's (the main one, a document, a file dialog).
#[cfg(windows)]
#[allow(unsafe_code)]
fn in_front() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

    let mut process = 0;
    // SAFETY: no window in front is a null handle, for which GetWindowThreadProcessId writes nothing; `process` lives
    // for the call
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &raw mut process) };

    process == std::process::id()
}

#[cfg(windows)]
fn toast(handle: &AppHandle<Wry>, notice: &Notice) -> windows::core::Result<()> {
    use std::sync::{Mutex, PoisonError};

    use windows::Data::Xml::Dom::XmlDocument;
    use windows::Foundation::TypedEventHandler;
    use windows::UI::Notifications::{NotificationSetting, ToastNotification, ToastNotificationManager};
    use windows::core::HSTRING;

    /// The last ones shown: Windows reports a click only while the process holds the notification.
    static SHOWN: Mutex<Vec<ToastNotification>> = Mutex::new(Vec::new());
    const KEPT: usize = 20;

    let xml_document = XmlDocument::new()?;
    xml_document.LoadXml(&HSTRING::from(xml(notice)))?;
    let toast = ToastNotification::CreateToastNotification(&xml_document)?;
    let (app, open) = (handle.clone(), notice.open.clone());
    toast.Activated(&TypedEventHandler::new(move |_, _| {
        clicked(&app, open.clone());
        Ok(())
    }))?;
    toast.Failed(&TypedEventHandler::new(|_, _| {
        note("notification: Windows did not show it (is the app installed, with its Start menu shortcut?)");
        Ok(())
    }))?;

    let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(&handle.config().identifier))?;
    // an error here says nothing: Windows has no setting yet for an app that never showed one
    if notifier.Setting().is_ok_and(|setting| setting != NotificationSetting::Enabled) {
        note("notification: turned off for this app in Windows (Settings > System > Notifications)");
    }
    notifier.Show(&toast)?;
    let mut shown = SHOWN.lock().unwrap_or_else(PoisonError::into_inner);
    if shown.len() == KEPT {
        shown.remove(0);
    }
    shown.push(toast);

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response(headers: &[(&str, &str)]) -> Response {
        Response {
            status: 200,
            headers: headers.iter().map(|(name, value)| ((*name).to_string(), (*value).to_string())).collect(),
            body: b"page".to_vec(),
            ..Response::default()
        }
    }

    #[test]
    fn a_notification_is_taken_out_of_the_answer_and_the_rest_stays() {
        // as http_build_query() writes it
        let mut answer = response(&[
            ("Content-Type", "text/html"),
            (
                "x-noirapi-notify",
                "title=Sync+finished&body=12+new%3A+A+%26+B%0A%D0%BE%D1%82%D1%87%D1%91%D1%82&open=%2Fstatements%3Fnew%3D1",
            ),
            ("X-Noirapi-Notify", "title=Second"),
        ]);
        let notices: Vec<Notice> = take(&mut answer).into_iter().map(Result::unwrap).collect();
        assert_eq!(notices[0].title, "Sync finished");
        assert_eq!(notices[0].body, "12 new: A & B\nотчёт");
        assert_eq!(notices[0].open.as_deref(), Some("/statements?new=1"));
        assert_eq!(notices[1], Notice { title: "Second".into(), body: String::new(), open: None });
        assert_eq!(answer.headers, [("Content-Type".to_string(), "text/html".to_string())]);
        assert_eq!((answer.status, answer.body.as_slice()), (200, &b"page"[..]));
        assert!(take(&mut answer).is_empty(), "once");
    }

    #[test]
    fn a_notification_needs_a_title_and_opens_only_the_apps_own_paths() {
        for bad in [
            "",
            "body=x",
            "title=+%00+",
            "title=x&open=https%3A%2F%2Fexample.com",
            "title=x&open=%2F%2Fexample.com",
            "title=x&open=%2F%5Cexample.com",
            "title=x&open=statements",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        assert_eq!(parse("title=x&open=").unwrap().open, None);
    }

    #[test]
    fn the_page_is_asked_before_the_window_leaves_it() {
        let script = open_script("/a?q=\"'</script>");
        assert_eq!(
            script,
            r#"(() => { const path = "/a?q=\"'</script>"; if (window.dispatchEvent(new CustomEvent('noirapi:open', { cancelable: true, detail: { path } }))) { location.assign(path); } })();"#
        );
    }

    #[test]
    fn its_text_is_text_in_the_xml_and_long_texts_are_cut() {
        let notice = parse("title=%3Cb%3EA+%26+B%3C%2Fb%3E%07&body=").unwrap();
        assert_eq!(
            xml(&notice),
            r#"<toast><visual><binding template="ToastGeneric"><text>&lt;b&gt;A &amp; B&lt;/b&gt;</text></binding></visual></toast>"#
        );
        let long = parse(&format!("title={}&body={}", "ж".repeat(500), "x".repeat(BODY_CHARS))).unwrap();
        assert_eq!(long.title.chars().count(), TITLE_CHARS);
        assert!(long.title.ends_with('…'));
        assert_eq!(long.body.len(), BODY_CHARS, "just fits: not cut");
    }
}
