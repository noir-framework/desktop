//! How the app's pages behave in the window: the colours before the first paint, which links stay in the app, where
//! documents and downloads go, and the page script that makes a web page feel like a desktop app.
//!
//! History:
//! - CREATED 2026-11-27 from an earlier app's `desktop/src-tauri/src/lib.rs` (its commits e98c26a..ae454ec: no flash at
//!   start, PDFs in an app window, downloads shown in Explorer) and its `htdocs/share/js/theme.js` / `site.css` (no
//!   right-click menu, no touchpad back/forward swipe), moved into the shell so every app has them.
//! - CHANGES 2026-11-27: the page script writes CSSOM (`style.overscrollBehaviorX`) instead of inserting a `<style>`,
//!   which a strict CSP refuses (an earlier app serves noirapi's `csp: default`).

use std::path::Path;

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

/// The app's page background, light and dark: what the window shows before the loading page paints and between it
/// and the app's first page (a new origin, so no view transition covers that gap). Without it WebView2 paints white.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageColors {
    pub light: Rgb,
    pub dark: Rgb,
}

impl Default for PageColors {
    /// the default loading page's own (`build/templates/frontend/index.html`, `--bg`)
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
    /// the app itself (its PHP server) or the shell's own loading page: stays in the app
    App,
    /// a web page or an e-mail address: the PC's browser or mail program
    Outside,
    /// anything else (`file:`, `javascript:`, another port on this PC, …): refused
    Refused,
}

/// `url`'s place: the app's own server is `http://127.0.0.1:<port>` (`port` is `None` until PHP is up, when nothing
/// of the app can be open yet); the loading page is the app's bundled frontend (`tauri://localhost`,
/// `http://tauri.localhost` on Windows).
#[must_use]
pub fn target(url: &Url, port: Option<u16>) -> Target {
    let host = url.host_str();
    match url.scheme() {
        "http" if host == Some("127.0.0.1") && port.is_some() && url.port() == port => Target::App,
        "http" | "https" if host == Some("tauri.localhost") => Target::App,
        "tauri" if host == Some("localhost") => Target::App,
        "about" | "data" | "blob" => Target::App,
        "http" | "https" if host.is_some_and(|host| !is_this_pc(host)) => Target::Outside,
        "mailto" => Target::Outside,
        _ => Target::Refused,
    }
}

/// A host name for this PC itself (another local server is not the app's, and not a web page either).
fn is_this_pc(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "[::1]" | "0.0.0.0")
        || host.ends_with(".localhost")
        || host.starts_with("127.")
}

/// Hands a web address or `mailto:` to Windows (the default browser or mail program). Only [`Target::Outside`] URLs
/// get here: http(s) or mailto, checked by [`target`].
pub fn open_outside(url: &Url) {
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer").arg(url.as_str()).spawn();
    #[cfg(not(windows))]
    let _ = std::process::Command::new("xdg-open").arg(url.as_str()).spawn();
}

/// Shows a finished download selected in Explorer (it is saved in Downloads, as in a browser).
pub fn show_download(path: &Path) {
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer").arg(format!("/select,{}", path.display())).spawn();
    #[cfg(not(windows))]
    let _ = path;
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

#[cfg(test)]
mod tests {
    use super::*;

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
    fn the_apps_own_server_and_loading_page_stay_in_the_app() {
        assert_eq!(target(&url("http://127.0.0.1:8123/invoices/1.pdf"), Some(8123)), Target::App);
        assert_eq!(target(&url("http://tauri.localhost/index.html"), Some(8123)), Target::App);
        assert_eq!(target(&url("tauri://localhost/index.html"), None), Target::App);
        assert_eq!(target(&url("about:blank"), None), Target::App);
    }

    #[test]
    fn another_port_or_before_php_is_up_is_refused() {
        assert_eq!(target(&url("http://127.0.0.1:9999/"), Some(8123)), Target::Refused);
        assert_eq!(target(&url("http://127.0.0.1:8123/"), None), Target::Refused);
        assert_eq!(target(&url("http://localhost:8123/"), Some(8123)), Target::Refused);
        assert_eq!(target(&url("https://127.0.0.1:8123/"), Some(8123)), Target::Refused);
        assert_eq!(target(&url("file:///C:/Windows/notepad.exe"), Some(8123)), Target::Refused);
        assert_eq!(target(&url("javascript:alert(1)"), Some(8123)), Target::Refused);
        assert_eq!(target(&url("http://[::1]:8123/"), Some(8123)), Target::Refused);
        assert_eq!(target(&url("http://127.0.0.2/"), Some(8123)), Target::Refused);
        assert_eq!(target(&url("http://admin.localhost/"), Some(8123)), Target::Refused);
    }

    #[test]
    fn web_pages_and_mail_go_outside() {
        assert_eq!(target(&url("https://example.com/help"), Some(8123)), Target::Outside);
        assert_eq!(target(&url("http://example.com/"), Some(8123)), Target::Outside);
        assert_eq!(target(&url("mailto:office@example.com"), Some(8123)), Target::Outside);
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
