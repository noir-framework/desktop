//! What the person sees when the window itself cannot be used: a message box that needs nothing of the web view.
//! Each message says what went wrong and what to do, in the app's name, for the web view the window is drawn with
//! ([`Engine`]: WebView2 on Windows, WebKitGTK on Linux).
//!
//! - Windows: the system's own message box.
//! - Linux: a GTK dialog in a process of its own. The exe starts itself again with [`ALERT_ENV`] ([`run_if_asked`],
//!   the first thing [`crate::run`] does), because a message can come from any thread and at a moment when the app's
//!   own GTK is not usable. The text also goes to stderr, for a start without a display.
//! - Elsewhere (macOS, the shell's tests): stderr only.
//!
//! - [`no_webview`]: the web view is missing (or so broken that it reports no version), before any window is built.
//!   On Windows, OK opens Microsoft's WebView2 setup in the PC's browser.
//! - [`no_window`]: the web view is there but the window could not be built with it (a damaged runtime, a policy, a
//!   profile folder it cannot write to), or Tauri itself could not start.
//! - [`not_drawn`]: the window was built but its first page never loaded or painted ([`crate::DRAW_TIMEOUT`]).
//! - [`policy`]: a release build will not start under WebView2 policies that change how its window runs
//!   ([`crate::guard`]).

use std::fmt::Write as _;

/// Microsoft's WebView2 setup (the Evergreen Bootstrapper), the same link the installer uses.
pub const WEBVIEW2_SETUP: &str = "https://go.microsoft.com/fwlink/p/?LinkId=2124703";

/// The web view the window is drawn with: the messages name it and say how to repair it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Engine {
    /// Windows: Microsoft Edge WebView2, installed apart from the app
    WebView2,
    /// Linux: WebKitGTK 4.1, the distribution's package
    WebKitGtk,
    /// macOS: the system's `WebKit`
    WebKit,
}

impl Engine {
    /// This build's.
    pub const CURRENT: Self = if cfg!(windows) {
        Self::WebView2
    } else if cfg!(target_os = "macos") {
        Self::WebKit
    } else {
        Self::WebKitGtk
    };

    fn name(self) -> &'static str {
        match self {
            Self::WebView2 => "Microsoft Edge WebView2",
            Self::WebKitGtk => "WebKitGTK",
            Self::WebKit => "WebKit",
        }
    }
}

/// What to do when the web view is installed but will not work: the same in [`no_window`] and [`not_drawn`].
fn repair(app: &str, engine: Engine) -> String {
    match engine {
        Engine::WebView2 => format!(
            "Restart the PC and start {app} again. If that does not help, repair \"Microsoft Edge WebView2 Runtime\" in \
             Settings > Apps > Installed apps, or install it again from {WEBVIEW2_SETUP}."
        ),
        Engine::WebKitGtk => format!(
            "Restart the PC and start {app} again. If that does not help, reinstall {app} and WebKitGTK, which draws \
             its window (on Debian and Ubuntu: sudo apt install --reinstall libwebkit2gtk-4.1-0)."
        ),
        Engine::WebKit => format!("Restart the Mac and start {app} again. If that does not help, install {app} again."),
    }
}

/// An error from WebView2 as a person reads it: wry's `WebView2 error: WindowsError(Error { code: HRESULT(0x80070002),
/// message: "The system cannot find the file specified." })` becomes `The system cannot find the file specified.
/// (0x80070002)`. Anything else stays as it is.
#[must_use]
pub fn plain_error(error: &str) -> String {
    let between = |start: &str, end: char| {
        error.find(start).and_then(|at| {
            let rest = &error[at + start.len()..];
            rest.find(end).map(|stop| &rest[..stop])
        })
    };
    match (between("message: \"", '"'), between("HRESULT(", ')')) {
        (Some(message), Some(code)) => format!("{} ({code})", message.trim()),
        (Some(message), None) => message.trim().to_string(),
        _ => error.trim().to_string(),
    }
}

/// The text of [`no_webview`].
#[must_use]
pub fn no_webview_text(app: &str, detail: &str, engine: Engine) -> String {
    let mut text = match engine {
        Engine::WebView2 => format!(
            "{app} needs Microsoft Edge WebView2 Runtime to show its window, and it is missing or damaged on this PC."
        ),
        Engine::WebKitGtk => {
            format!("{app} needs WebKitGTK 4.1 to show its window, and it is missing or damaged on this PC.")
        }
        Engine::WebKit => format!("{app} could not use the system's WebKit to show its window."),
    };
    let detail = plain_error(detail);
    if !detail.is_empty() {
        let _ = write!(text, "\n\n{detail}");
    }
    let _ = match engine {
        Engine::WebView2 => write!(
            text,
            "\n\nChoose OK to download Microsoft's WebView2 setup in your browser. Run it, then start {app} again."
        ),
        Engine::WebKitGtk => write!(
            text,
            "\n\nInstall it, or install it again, with the system's package manager (on Debian and Ubuntu: \
             sudo apt install --reinstall libwebkit2gtk-4.1-0), then start {app} again."
        ),
        Engine::WebKit => write!(text, "\n\nRestart the Mac and start {app} again."),
    };

    text
}

/// The text of [`no_window`].
#[must_use]
pub fn no_window_text(app: &str, error: &str, engine: Engine) -> String {
    format!(
        "{app} could not open its window: {} did not start.\n\n{}\n\n{}",
        engine.name(),
        plain_error(error),
        repair(app, engine)
    )
}

/// The text of [`not_drawn`].
#[must_use]
pub fn not_drawn_text(app: &str, engine: Engine) -> String {
    format!(
        "{app} could not show its window: {} did not draw the page.\n\n{} {app} will now close.",
        engine.name(),
        repair(app, engine)
    )
}

/// The text of [`policy`]: `found` are the registry values, one per line.
#[cfg_attr(not(windows), allow(dead_code))]
#[must_use]
pub fn policy_text(app: &str, found: &[String]) -> String {
    format!(
        "{app} will not start: a Microsoft Edge WebView2 policy on this PC changes how {app}'s window runs.\n\n{}\n\n\
         Ask the administrator of this PC to remove it, then start {app} again.",
        found.join("\n")
    )
}

/// The web view is missing: says so; on Windows, OK opens Microsoft's setup in the PC's browser.
pub fn no_webview(app: &str, detail: &str) {
    let text = no_webview_text(app, detail, Engine::CURRENT);
    if Engine::CURRENT != Engine::WebView2 {
        show(app, &text, Buttons::Ok);
    } else if show(app, &text, Buttons::OkCancel) {
        if let Ok(url) = WEBVIEW2_SETUP.parse() {
            crate::webview::open_outside(&url);
        }
    }
}

/// The window could not be built.
pub fn no_window(app: &str, error: &str) {
    show(app, &no_window_text(app, error, Engine::CURRENT), Buttons::Ok);
}

/// WebView2's policies would change the window (a debugging port, another browser or profile folder).
#[cfg(windows)]
pub fn policy(app: &str, found: &[String]) {
    show(app, &policy_text(app, found), Buttons::Ok);
}

/// The window never drew its first page.
pub fn not_drawn(app: &str) {
    show(app, &not_drawn_text(app, Engine::CURRENT), Buttons::Ok);
}

#[derive(Clone, Copy)]
enum Buttons {
    Ok,
    OkCancel,
}

/// An error message box above every window, without an owner (there may be no window); `true` when OK was chosen.
#[cfg(windows)]
#[allow(unsafe_code)]
fn show(title: &str, text: &str, buttons: Buttons) -> bool {
    use std::ffi::c_void;

    const MB_OK: u32 = 0x0;
    const MB_OKCANCEL: u32 = 0x1;
    const MB_ICONERROR: u32 = 0x10;
    const MB_SETFOREGROUND: u32 = 0x1_0000;
    const MB_TOPMOST: u32 = 0x4_0000;
    const IDOK: i32 = 1;
    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBoxW(owner: *mut c_void, text: *const u16, caption: *const u16, kind: u32) -> i32;
    }

    let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let (text, title) = (wide(text), wide(title));
    let kind = match buttons {
        Buttons::Ok => MB_OK,
        Buttons::OkCancel => MB_OKCANCEL,
    } | MB_ICONERROR
        | MB_SETFOREGROUND
        | MB_TOPMOST;
    // SAFETY: two NUL-terminated UTF-16 strings that outlive the call, and no owner window
    unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), kind) == IDOK }
}

/// The variable that starts the exe as a message box instead of the app (Linux, [`run_if_asked`]): JSON with `title`,
/// `text` and `ok_cancel`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub const ALERT_ENV: &str = "NOIRAPI_ALERT";

/// [`ALERT_ENV`]'s value for a message box.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn alert_spec(title: &str, text: &str, buttons: Buttons) -> String {
    serde_json::json!({ "title": title, "text": text, "ok_cancel": matches!(buttons, Buttons::OkCancel) }).to_string()
}

/// The title, text and whether there is a Cancel button, from [`ALERT_ENV`]'s value; `None` when it is not one.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_alert_spec(spec: &str) -> Option<(String, String, bool)> {
    let spec: serde_json::Value = serde_json::from_str(spec).ok()?;
    let title = spec.get("title")?.as_str()?.to_string();
    let text = spec.get("text")?.as_str()?.to_string();
    Some((title, text, spec.get("ok_cancel").and_then(serde_json::Value::as_bool).unwrap_or(false)))
}

/// Linux: the exe started again to show the message ([`run_if_asked`]); waits for it. `true` when OK was chosen. The
/// text goes to stderr as well (a start from a terminal, or one without a display).
#[cfg(target_os = "linux")]
fn show(title: &str, text: &str, buttons: Buttons) -> bool {
    eprintln!("{title}: {text}");
    let Ok(exe) = std::env::current_exe() else { return false };
    std::process::Command::new(exe)
        .env(ALERT_ENV, alert_spec(title, text, buttons))
        .status()
        .is_ok_and(|status| status.code() == Some(0))
}

/// Linux: when this process was started as a message box ([`ALERT_ENV`]), shows it as a GTK dialog and returns the exit
/// code: 0 for OK, 1 for Cancel or a closed dialog, 2 when GTK cannot start (no display). `None` for the app's own
/// start. The first thing [`crate::run`] does.
#[cfg(target_os = "linux")]
#[must_use]
pub fn run_if_asked() -> Option<i32> {
    use gtk::prelude::*;

    let (title, text, ok_cancel) = parse_alert_spec(&std::env::var(ALERT_ENV).ok()?)?;
    if gtk::init().is_err() {
        return Some(2);
    }
    let buttons = if ok_cancel { gtk::ButtonsType::OkCancel } else { gtk::ButtonsType::Ok };
    let dialog =
        gtk::MessageDialog::new(None::<&gtk::Window>, gtk::DialogFlags::MODAL, gtk::MessageType::Error, buttons, &text);
    dialog.set_title(&title);
    // Return is OK, as in Windows' message box (GTK has no default of its own: Return pressed the focused Cancel)
    dialog.set_default_response(gtk::ResponseType::Ok);
    dialog.set_keep_above(true);
    dialog.set_position(gtk::WindowPosition::Center);
    // the commands it names (sudo apt …) can be copied
    if let Ok(area) = dialog.message_area().downcast::<gtk::Box>() {
        for child in area.children() {
            if let Ok(label) = child.downcast::<gtk::Label>() {
                label.set_selectable(true);
            }
        }
    }
    let response = dialog.run();
    dialog.close();
    // 0: OK; 1: Cancel, or the dialog closed
    Some(i32::from(response != gtk::ResponseType::Ok))
}

/// No message box elsewhere (macOS for now): the text goes to stderr.
#[cfg(not(any(windows, target_os = "linux")))]
fn show(title: &str, text: &str, _buttons: Buttons) -> bool {
    eprintln!("{title}: {text}");
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_messages_name_the_app_and_say_what_to_do() {
        let missing = no_webview_text("My App", "no version found", Engine::WebView2);
        assert!(missing.starts_with("My App needs Microsoft Edge WebView2 Runtime"));
        assert!(missing.contains("on this PC.\n\nno version found\n\nChoose OK"));
        assert!(missing.contains("then start My App again"));
        assert!(no_webview_text("My App", "", Engine::WebView2).contains("on this PC.\n\nChoose OK"));

        let failed = no_window_text(
            "My App",
            r#"runtime error: failed to create webview: WebView2 error: WindowsError(Error { code: HRESULT(0x80080005), message: "Server execution failed" })"#,
            Engine::WebView2,
        );
        assert!(failed.contains("\n\nServer execution failed (0x80080005)\n\n"));
        assert!(failed.contains(WEBVIEW2_SETUP));

        assert!(not_drawn_text("My App", Engine::WebView2).ends_with("My App will now close."));

        let policy =
            policy_text("My App", &["HKEY_CURRENT_USER\\…\\AdditionalBrowserArguments: myapp.exe = --x".to_string()]);
        assert!(policy.starts_with("My App will not start: a Microsoft Edge WebView2 policy"));
        assert!(policy.contains("\n\nHKEY_CURRENT_USER\\…\\AdditionalBrowserArguments: myapp.exe = --x\n\n"));
        assert!(policy.ends_with("then start My App again."));
    }

    #[test]
    fn on_linux_the_messages_name_webkitgtk_and_the_package_not_webview2() {
        let missing = no_webview_text("My App", "", Engine::WebKitGtk);
        assert!(missing.starts_with("My App needs WebKitGTK 4.1 to show its window"));
        assert!(missing.contains("sudo apt install --reinstall libwebkit2gtk-4.1-0"));
        let failed = no_window_text("My App", "Failed to create GL context", Engine::WebKitGtk);
        assert!(failed.starts_with("My App could not open its window: WebKitGTK did not start."));
        assert!(failed.contains("\n\nFailed to create GL context\n\n"));
        assert!(failed.contains("sudo apt install --reinstall libwebkit2gtk-4.1-0"));
        assert!(not_drawn_text("My App", Engine::WebKitGtk).contains("WebKitGTK did not draw the page"));
        for text in [missing, failed, not_drawn_text("My App", Engine::WebKitGtk)] {
            assert!(!text.contains("WebView2") && !text.contains("Settings > Apps"), "{text}");
        }
        assert!(!not_drawn_text("My App", Engine::WebKit).contains("WebView2"));
    }

    #[test]
    fn a_message_box_travels_to_the_exe_and_back_whole() {
        let spec = alert_spec("My App", "Line one\n\n\"quoted\" and ünïcode", Buttons::OkCancel);
        assert_eq!(
            parse_alert_spec(&spec),
            Some(("My App".to_string(), "Line one\n\n\"quoted\" and ünïcode".to_string(), true))
        );
        assert_eq!(parse_alert_spec(&alert_spec("A", "B", Buttons::Ok)).map(|(_, _, cancel)| cancel), Some(false));
        assert_eq!(parse_alert_spec("not json"), None);
        assert_eq!(parse_alert_spec(r#"{"title":"only a title"}"#), None);
    }

    #[test]
    fn errors_read_as_sentences() {
        assert_eq!(
            plain_error(
                r#"WebView2 error: WindowsError(Error { code: HRESULT(0x80070002), message: "The system cannot find the file specified." })"#
            ),
            "The system cannot find the file specified. (0x80070002)"
        );
        assert_eq!(plain_error("something else "), "something else");
        assert_eq!(plain_error(""), "");
    }
}
