//! A release build keeps debuggers out of its window. WebView2's developer tools open through a debugging port that its own
//! switches turn on (`--remote-debugging-port`), and those switches reach it from the environment and from the
//! registry, not only from the app. Three layers, in release builds only (a debug build keeps every switch, and
//! `NOIRAPI_DEVTOOLS_PORT` opens the port there: `webview::browser_args`):
//!
//! 1. [`drop_env`]: WebView2's variables (`WEBVIEW2_*`), and the inspector server of `WebKitGTK` on Linux, leave
//!    the process before the web view starts.
//! 2. [`policies`]: WebView2's policies in the registry (`Software\Policies\Microsoft\Edge\WebView2`, HKLM and HKCU),
//!    which a process cannot take away from it, keep the app from starting, with a message naming the key.
//! 3. [`watch_port`]: whatever opened it, a debugging port ends the app. Chromium writes `DevToolsActivePort` into the
//!    profile once its port listens, so the file's appearance is the signal.

use std::ffi::OsString;
use std::path::Path;
use std::thread;
use std::time::Duration;

/// Where WebView2 reads its policies, under `HKEY_LOCAL_MACHINE` and `HKEY_CURRENT_USER`: one key per setting, one
/// value per app (its app user model id, its exe's name, or `*` for every app), the setting's value as data.
pub const POLICY_KEY: &str = r"Software\Policies\Microsoft\Edge\WebView2";

/// The policies that refuse a start: arguments for the browser (the debugging port), another browser altogether, and
/// another profile folder, where [`watch_port`] would not look.
pub const POLICY_SETTINGS: [&str; 3] = ["AdditionalBrowserArguments", "BrowserExecutableFolder", "UserDataFolder"];

/// The file Chromium writes into its profile (WebView2's user data folder) while its debugging port listens.
pub const ACTIVE_PORT_FILE: &str = "DevToolsActivePort";

/// How often [`watch_port`] looks.
const WATCH_EVERY: Duration = Duration::from_millis(250);

/// The variables among `names` a release build removes ([`drop_env`]): WebView2's own (`WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS`,
/// `WEBVIEW2_PIPE_FOR_SCRIPT_DEBUGGER`, `WEBVIEW2_BROWSER_EXECUTABLE_FOLDER`, `WEBVIEW2_USER_DATA_FOLDER`, …) and
/// `WebKitGTK`'s inspector servers (`WEBKIT_INSPECTOR_SERVER`, `WEBKIT_INSPECTOR_HTTP_SERVER`). Each is a developer's
/// switch; the first opened the debugging port in an installed app. A debug build keeps them.
#[must_use]
pub fn env_overrides(debug: bool, names: impl IntoIterator<Item = OsString>) -> Vec<OsString> {
    if debug {
        return Vec::new();
    }
    // Windows' variable names ignore case
    let switch = |name: &str| {
        let name = name.to_ascii_uppercase();
        name.starts_with("WEBVIEW2_") || name.starts_with("WEBKIT_INSPECTOR")
    };
    names.into_iter().filter(|name| name.to_str().is_some_and(switch)).collect()
}

/// Removes [`env_overrides`] from the process; returns their names, for `php.log`. Call it before any thread starts.
#[allow(unsafe_code)]
pub fn drop_env() -> Vec<String> {
    let names = env_overrides(cfg!(debug_assertions), std::env::vars_os().map(|(name, _)| name));
    for name in &names {
        // SAFETY: the first thing `run()` does, before the shell or Tauri starts a thread, so nothing reads the
        // environment meanwhile. An app's `main()` calls `run()` at once (examples/hello).
        unsafe { std::env::remove_var(name) };
    }
    names.iter().map(|name| name.to_string_lossy().into_owned()).collect()
}

/// A value found under [`POLICY_KEY`].
#[derive(Debug, Clone)]
pub struct Policy {
    /// `HKEY_LOCAL_MACHINE` or `HKEY_CURRENT_USER`
    pub root: &'static str,
    /// the setting's key, e.g. `AdditionalBrowserArguments`
    pub setting: String,
    /// the app it is for: an app user model id, an exe's name, or `*`
    pub name: String,
    pub data: String,
}

/// The policies among `found` that refuse this app's start ([`POLICY_SETTINGS`]): those for its exe's name, its
/// identifier (Tauri's app user model id), or every app (`*`), as lines for the message. Names ignore case.
#[must_use]
pub fn refusing(found: &[Policy], exe: &str, identifier: &str) -> Vec<String> {
    let for_this_app =
        |name: &str| [exe, identifier, "*"].iter().any(|app| !app.is_empty() && app.eq_ignore_ascii_case(name));
    found
        .iter()
        .filter(|policy| POLICY_SETTINGS.iter().any(|setting| setting.eq_ignore_ascii_case(&policy.setting)))
        .filter(|policy| for_this_app(&policy.name))
        .map(|policy| {
            let data: String = policy.data.chars().take(200).collect();
            format!(r"{}\{POLICY_KEY}\{}: {} = {data}", policy.root, policy.setting, policy.name)
        })
        .collect()
}

/// Every value under [`POLICY_SETTINGS`]' keys, in both roots.
#[cfg(windows)]
#[must_use]
pub fn policies() -> Vec<Policy> {
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ};

    let mut found = Vec::new();
    for (root, hkey) in [("HKEY_LOCAL_MACHINE", HKEY_LOCAL_MACHINE), ("HKEY_CURRENT_USER", HKEY_CURRENT_USER)] {
        for setting in POLICY_SETTINGS {
            let path = format!(r"{POLICY_KEY}\{setting}");
            let Ok(key) = RegKey::predef(hkey).open_subkey_with_flags(&path, KEY_READ) else { continue };
            for (name, value) in key.enum_values().flatten() {
                found.push(Policy { root, setting: setting.to_string(), name, data: value.to_string() });
            }
        }
    }
    found
}

/// Ends the app (`end`) as soon as `profile` (WebView2's user data folder) holds [`ACTIVE_PORT_FILE`]: a debugging
/// port listens, opened by whatever way. A file an earlier run left is removed first; one that cannot be removed
/// (or a folder of that name) ends the app at once.
pub fn watch_port(profile: &Path, end: impl FnOnce(&Path) + Send + 'static) {
    let file = profile.join(ACTIVE_PORT_FILE);
    let _ = std::fs::remove_file(&file);
    thread::spawn(move || {
        loop {
            if file.symlink_metadata().is_ok() {
                end(&file);
                return;
            }
            thread::sleep(WATCH_EVERY);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn release_builds_drop_webview2s_and_webkits_switches_and_debug_builds_keep_them() {
        let names = || {
            [
                "PATH",
                "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
                "webview2_pipe_for_script_debugger",
                "WEBKIT_INSPECTOR_SERVER",
                "NOIRAPI_DEVTOOLS_PORT",
                "MY_WEBVIEW2_X",
            ]
            .map(OsString::from)
        };
        assert_eq!(
            env_overrides(false, names()),
            ["WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", "webview2_pipe_for_script_debugger", "WEBKIT_INSPECTOR_SERVER"]
                .map(OsString::from)
        );
        assert_eq!(env_overrides(true, names()), Vec::<OsString>::new(), "a debug build keeps them");
    }

    #[test]
    fn a_policy_for_this_app_or_every_app_refuses_the_start_and_others_do_not() {
        let policy = |root, setting: &str, name: &str, data: &str| Policy {
            root,
            setting: setting.to_string(),
            name: name.to_string(),
            data: data.to_string(),
        };
        let found = [
            policy("HKEY_CURRENT_USER", "AdditionalBrowserArguments", "HELLO.EXE", "--remote-debugging-port=9222"),
            policy("HKEY_LOCAL_MACHINE", "BrowserExecutableFolder", "*", r"C:\browser"),
            policy("HKEY_LOCAL_MACHINE", "UserDataFolder", "org.noirapi.hello", r"C:\elsewhere"),
            policy("HKEY_LOCAL_MACHINE", "AdditionalBrowserArguments", "other.exe", "--remote-debugging-port=9222"),
            policy("HKEY_LOCAL_MACHINE", "ReleaseChannels", "*", "0"),
        ];
        assert_eq!(
            refusing(&found, "hello.exe", "org.noirapi.hello"),
            [
                r"HKEY_CURRENT_USER\Software\Policies\Microsoft\Edge\WebView2\AdditionalBrowserArguments: HELLO.EXE = --remote-debugging-port=9222",
                r"HKEY_LOCAL_MACHINE\Software\Policies\Microsoft\Edge\WebView2\BrowserExecutableFolder: * = C:\browser",
                r"HKEY_LOCAL_MACHINE\Software\Policies\Microsoft\Edge\WebView2\UserDataFolder: org.noirapi.hello = C:\elsewhere",
            ]
        );
        assert_eq!(
            refusing(&found[3..], "hello.exe", "org.noirapi.hello"),
            Vec::<String>::new(),
            "another app's, or a channel"
        );
        assert_eq!(refusing(&[], "hello.exe", ""), Vec::<String>::new());
    }

    #[test]
    fn the_port_file_ends_the_app_and_an_old_one_is_cleared_first() {
        let profile = std::env::temp_dir().join(format!("noirapi-guard-{}", std::process::id()));
        std::fs::create_dir_all(&profile).unwrap();
        std::fs::write(profile.join(ACTIVE_PORT_FILE), "9222\n/devtools/browser/old\n").unwrap();

        let (ended, seen) = mpsc::channel();
        watch_port(&profile, move |file| ended.send(file.to_path_buf()).unwrap());
        assert!(seen.recv_timeout(WATCH_EVERY * 4).is_err(), "an earlier run's file does not count");

        std::fs::write(profile.join(ACTIVE_PORT_FILE), "9222\n/devtools/browser/new\n").unwrap();
        assert_eq!(seen.recv_timeout(Duration::from_secs(5)).unwrap(), profile.join(ACTIVE_PORT_FILE));
        std::fs::remove_dir_all(&profile).unwrap();
    }
}
