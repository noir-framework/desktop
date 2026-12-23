//! One running copy of an app ([`crate::ShellConfig::single_instance`]), for an app whose data or background work two
//! copies would share: both open the same `data\`, and each runs the app's services and its pages' timers.
//!
//! `tauri-plugin-single-instance` does the work, one lock per app identifier (a test build with its own identifier runs
//! beside the installed app). It looks while Tauri builds the app, before PHP is started: a second start hands over to
//! the first, whose main window comes back ([`crate::bring_back`]), and ends without having opened anything of the app's.
//!
//! What the plugin leaves open: the first copy holds the lock until it has ended, up to some seconds while
//! its services and PHP stop. A start in that time was handed to it and gone, and no window opened. So the copy that ends
//! says so ([`ending`], a named event of Windows, gone with its process), and a new one waits for that ([`wait`]).
//!
//! Windows only so far: elsewhere the shell starts as many copies as asked, and says so in `php.log`.
//!
//! History:
//! - CREATED 2026-12-23: two copies of an app ran on one data folder, and both synced.

use std::time::{Duration, Instant};

use tauri::plugin::TauriPlugin;
use tauri::{Manager as _, Wry};

/// How long a new start waits for a copy that is closing: longer than that takes ([`crate::SERVICE_STOP_TIMEOUT`],
/// then PHP's stop).
const CLOSING_TIMEOUT: Duration = Duration::from_secs(10);

/// `builder` for an app that runs once: waits for a copy that is closing, then adds the plugin. Before anything else of
/// the app is started.
pub fn once(builder: tauri::Builder<Wry>, identifier: &str) -> tauri::Builder<Wry> {
    wait(identifier, CLOSING_TIMEOUT);
    builder.plugin(plugin())
}

fn plugin() -> TauriPlugin<Wry> {
    tauri_plugin_single_instance::init(|app, _args, _folder| {
        noirapi_shell_php::embed::note("single instance: started again; the window comes back");
        if let Some(window) = app.get_webview_window("main") {
            crate::bring_back(&window);
        }
    })
}

/// The event's name for `identifier`.
fn event_name(identifier: &str) -> Vec<u16> {
    format!("{identifier}-noirapi-ending").encode_utf16().chain([0]).collect()
}

/// Says that this copy is ending, until its process has gone.
#[allow(unsafe_code)]
pub fn ending(identifier: &str) {
    let name = event_name(identifier);
    // SAFETY: a name that ends in 0 and lives for the call. The handle is left open on purpose: Windows closes it with
    // the process, and the event goes with its last handle.
    unsafe { windows_sys::Win32::System::Threading::CreateEventW(std::ptr::null(), 1, 0, name.as_ptr()) };
}

/// Waits while another copy is ending, `at_most` that long. Whether none is any more.
#[allow(unsafe_code)]
fn wait(identifier: &str, at_most: Duration) -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenEventW, SYNCHRONIZATION_SYNCHRONIZE};

    let name = event_name(identifier);
    let started = Instant::now();
    loop {
        // SAFETY: a name that ends in 0 and lives for the call; the handle is closed at once, so it does not keep the
        // event itself
        let there = unsafe {
            let event = OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, 0, name.as_ptr());
            !event.is_null() && CloseHandle(event) != 0
        };
        if !there {
            return true;
        }
        if started.elapsed() >= at_most {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_start_waits_only_for_a_copy_of_the_same_app_that_ends() {
        let app = format!("org.noirapi.test{}", std::process::id());
        assert!(wait(&app, Duration::ZERO), "none is ending");
        ending(&app);
        assert!(!wait(&app, Duration::from_millis(120)), "this process says so until it has gone");
        assert!(wait(&format!("{app}.other"), Duration::ZERO), "another identifier is another app");
    }
}
