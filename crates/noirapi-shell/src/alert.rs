//! What the person sees when the window itself cannot be used: Windows' own message box, which needs nothing of
//! WebView2. Each message says what went wrong and what to do, in the app's name.
//!
//! - [`no_webview`]: WebView2 is missing (or its install is broken so far that it reports no version), before any
//!   window is built. OK opens Microsoft's WebView2 setup in the PC's browser.
//! - [`no_window`]: WebView2 is there but the window could not be built with it (a damaged runtime, a policy, a profile
//!   folder it cannot write to), or Tauri itself could not start.
//! - [`not_drawn`]: the window was built but its first page never loaded or painted ([`crate::DRAW_TIMEOUT`]).
//! - [`policy`]: a release build will not start under WebView2 policies that change how its window runs
//!   ([`crate::guard`]).

use std::fmt::Write as _;

/// Microsoft's WebView2 setup (the Evergreen Bootstrapper), the same link the installer uses.
pub const WEBVIEW2_SETUP: &str = "https://go.microsoft.com/fwlink/p/?LinkId=2124703";

/// What to do when WebView2 is installed but will not work: the same in [`no_window`] and [`not_drawn`].
fn repair(app: &str) -> String {
    format!(
        "Restart the PC and start {app} again. If that does not help, repair \"Microsoft Edge WebView2 Runtime\" in \
         Settings > Apps > Installed apps, or install it again from {WEBVIEW2_SETUP}."
    )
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
pub fn no_webview_text(app: &str, detail: &str) -> String {
    let mut text = format!(
        "{app} needs Microsoft Edge WebView2 Runtime to show its window, and it is missing or damaged on this PC."
    );
    let detail = plain_error(detail);
    if !detail.is_empty() {
        let _ = write!(text, "\n\n{detail}");
    }
    let _ = write!(
        text,
        "\n\nChoose OK to download Microsoft's WebView2 setup in your browser. Run it, then start {app} again."
    );

    text
}

/// The text of [`no_window`].
#[must_use]
pub fn no_window_text(app: &str, error: &str) -> String {
    format!(
        "{app} could not open its window: Microsoft Edge WebView2 did not start.\n\n{}\n\n{}",
        plain_error(error),
        repair(app)
    )
}

/// The text of [`not_drawn`].
#[must_use]
pub fn not_drawn_text(app: &str) -> String {
    format!(
        "{app} could not show its window: Microsoft Edge WebView2 did not draw the page.\n\n{} {app} will now close.",
        repair(app)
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

/// WebView2 is missing: says so, and OK opens Microsoft's setup in the PC's browser.
pub fn no_webview(app: &str, detail: &str) {
    if show(app, &no_webview_text(app, detail), Buttons::OkCancel) {
        if let Ok(url) = WEBVIEW2_SETUP.parse() {
            crate::webview::open_outside(&url);
        }
    }
}

/// The window could not be built.
pub fn no_window(app: &str, error: &str) {
    show(app, &no_window_text(app, error), Buttons::Ok);
}

/// WebView2's policies would change the window (a debugging port, another browser or profile folder).
#[cfg(windows)]
pub fn policy(app: &str, found: &[String]) {
    show(app, &policy_text(app, found), Buttons::Ok);
}

/// The window never drew its first page.
pub fn not_drawn(app: &str) {
    show(app, &not_drawn_text(app), Buttons::Ok);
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

/// No message box outside Windows (the shell's tests run on Linux): the text goes to stderr.
#[cfg(not(windows))]
fn show(title: &str, text: &str, _buttons: Buttons) -> bool {
    eprintln!("{title}: {text}");
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_messages_name_the_app_and_say_what_to_do() {
        let missing = no_webview_text("My App", "no version found");
        assert!(missing.starts_with("My App needs Microsoft Edge WebView2 Runtime"));
        assert!(missing.contains("on this PC.\n\nno version found\n\nChoose OK"));
        assert!(missing.contains("then start My App again"));
        assert!(no_webview_text("My App", "").contains("on this PC.\n\nChoose OK"));

        let failed = no_window_text(
            "My App",
            r#"runtime error: failed to create webview: WebView2 error: WindowsError(Error { code: HRESULT(0x80080005), message: "Server execution failed" })"#,
        );
        assert!(failed.contains("\n\nServer execution failed (0x80080005)\n\n"));
        assert!(failed.contains(WEBVIEW2_SETUP));

        assert!(not_drawn_text("My App").ends_with("My App will now close."));

        let policy =
            policy_text("My App", &["HKEY_CURRENT_USER\\…\\AdditionalBrowserArguments: myapp.exe = --x".to_string()]);
        assert!(policy.starts_with("My App will not start: a Microsoft Edge WebView2 policy"));
        assert!(policy.contains("\n\nHKEY_CURRENT_USER\\…\\AdditionalBrowserArguments: myapp.exe = --x\n\n"));
        assert!(policy.ends_with("then start My App again."));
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
