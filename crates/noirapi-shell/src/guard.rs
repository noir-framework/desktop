//! A release build keeps debuggers out of its window. Their switches reach the web view from outside the app: the
//! environment, WebView2's policies in the registry, GTK's settings on Linux. In release builds only (a debug build
//! keeps every switch, and `NOIRAPI_DEVTOOLS_PORT` opens WebView2's port there: `webview::browser_args`):
//!
//! 1. [`drop_env`], everywhere: the switches in the environment leave the process before the web view starts.
//!    WebView2's (`WEBVIEW2_*`: `--remote-debugging-port` opens its developer tools), `WebKitGTK`'s inspector servers
//!    (`WEBKIT_INSPECTOR_*`: an HTTP page with the window as an inspectable target, developer extras off or not) and
//!    GTK's `GTK_DEBUG` (`interactive` opens GTK's inspector).
//! 2. Windows, [`policies`]: WebView2's policies in the registry (`Software\Policies\Microsoft\Edge\WebView2`, HKLM
//!    and HKCU), which a process cannot take away from it, keep the app from starting, with a message naming the key.
//! 3. Windows, [`watch_port`]: whatever opened it, a debugging port ends the app. WebView2's browser process, a
//!    child of the app (`msedgewebview2.exe`), listens on no TCP port otherwise. (Chromium's `DevToolsActivePort` file
//!    is no signal: WebView2 157 did not write it.) It looks four times a second in the first minute, then every 3 s.
//!    A debug build only notes the port in `php.log`.
//! 4. Linux, [`block_gtk_inspector`]: GTK's inspector (`Ctrl+Shift+I`, `Ctrl+Shift+D` in any of the app's windows,
//!    once the user's `org.gtk.Settings.Debug enable-inspector-keybinding` is on) does not open. It edits any object's
//!    properties, the web view's `enable-developer-extras` too, which brings back the web inspector.
//! 5. Linux, [`watch_code`]: code loaded from outside the system's folders and the app's ends the app. GTK loads the
//!    modules the user's `~/.config/gtk-3.0/settings.ini` names (`gtk-modules=/path/to/lib.so`) when it starts, which
//!    no variable can stop. A debug build only notes it. Code loaded before `main()` (`LD_PRELOAD`) has run by then
//!    and can hide; [`drop_env`] still keeps it out of the web view's processes, the page's among them.

use std::ffi::OsString;
use std::time::Duration;

/// Where WebView2 reads its policies, under `HKEY_LOCAL_MACHINE` and `HKEY_CURRENT_USER`: one key per setting, one
/// value per app (its app user model id, its exe's name, or `*` for every app), the setting's value as data.
pub const POLICY_KEY: &str = r"Software\Policies\Microsoft\Edge\WebView2";

/// The policies that refuse a start: arguments for the browser (the debugging port), another browser altogether, and
/// another profile folder.
pub const POLICY_SETTINGS: [&str; 3] = ["AdditionalBrowserArguments", "BrowserExecutableFolder", "UserDataFolder"];

/// Variables that load code into the app's process or the web view's (Linux): the dynamic loader's (`LD_PRELOAD` has
/// run in the app's own process by `main()`, but leaves the web view's alone), GTK's modules and their search paths,
/// `GIO`'s, `gdk-pixbuf`'s and `GStreamer`'s plugins (the web view's media), the web view's own processes and injected
/// bundle. The app's
/// libraries are found by rpath (`$ORIGIN`), never by `LD_LIBRARY_PATH`; an input method chosen by name
/// (`GTK_IM_MODULE`) stays.
pub const LOADS_CODE: [&str; 17] = [
    "LD_PRELOAD",
    "LD_AUDIT",
    "LD_LIBRARY_PATH",
    "GTK_MODULES",
    "GTK3_MODULES",
    "GTK_PATH",
    "GTK_EXE_PREFIX",
    "GTK_IM_MODULE_FILE",
    "GIO_EXTRA_MODULES",
    "GDK_PIXBUF_MODULE_FILE",
    "GDK_PIXBUF_MODULEDIR",
    "GST_PLUGIN_PATH",
    "GST_PLUGIN_PATH_1_0",
    "GST_PLUGIN_SYSTEM_PATH",
    "GST_PLUGIN_SYSTEM_PATH_1_0",
    "WEBKIT_EXEC_PATH",
    "WEBKIT_INJECTED_BUNDLE_PATH",
];

/// OpenSSL's and curl's switches, in PHP and in the web view: a configuration that names libraries to load, and a file that
/// gets the keys of every https connection.
pub const TLS_SWITCHES: [&str; 4] = ["OPENSSL_CONF", "OPENSSL_MODULES", "OPENSSL_ENGINES", "SSLKEYLOGFILE"];

/// Where code may come from on Linux, besides the app's own folders ([`watch_code`]): the system's, root's to write.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub const SYSTEM_CODE: [&str; 5] = ["/usr/", "/lib/", "/lib64/", "/lib32/", "/opt/"];

/// The files mapped as code (executable) in `maps` (`/proc/self/maps`) from outside [`SYSTEM_CODE`] and `own`
/// (the app's folders): each once, in order. Anonymous memory, `[vdso]` and the like are not files.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[must_use]
pub fn foreign_code(maps: &str, own: &[&str]) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for line in maps.lines() {
        let mut fields = line.splitn(6, ' ');
        let perms = fields.nth(1).unwrap_or("");
        let path = fields.nth(3).unwrap_or("").trim_start();
        let path = path.strip_suffix(" (deleted)").unwrap_or(path);
        if !perms.contains('x') || !path.starts_with('/') || path.starts_with("/memfd:") {
            continue;
        }
        let allowed = SYSTEM_CODE.iter().chain(own).any(|dir| !dir.is_empty() && path.starts_with(dir));
        if !allowed && !found.iter().any(|seen| seen == path) {
            found.push(path.to_string());
        }
    }
    found
}

/// Calls `found` once, with [`foreign_code`]'s files, when the process holds any; looks every second until then.
/// `own`: the app's folders (its exe's, its resources'), each ending in `/`.
#[cfg(target_os = "linux")]
pub fn watch_code(own: Vec<String>, found: impl FnOnce(Vec<String>) + Send + 'static) {
    std::thread::spawn(move || {
        let own: Vec<&str> = own.iter().map(String::as_str).collect();
        loop {
            if let Ok(maps) = std::fs::read_to_string("/proc/self/maps") {
                let foreign = foreign_code(&maps, &own);
                if !foreign.is_empty() {
                    found(foreign);
                    return;
                }
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    });
}

/// WebView2's browser process: the one of the app's child processes that would listen on a debugging port.
pub const BROWSER_EXE: &str = "msedgewebview2.exe";

/// How often [`watch_port`] looks, `watched` after it began: closely while WebView2's browser starts, when a switch it
/// was given opens the port, then seldom: each look lists every process and listening port of the PC.
#[must_use]
pub fn watch_pause(watched: Duration) -> Duration {
    if watched < Duration::from_secs(60) { Duration::from_millis(250) } else { Duration::from_secs(3) }
}

/// The variables among `names` a release build removes ([`drop_env`]): WebView2's own (`WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS`,
/// `WEBVIEW2_PIPE_FOR_SCRIPT_DEBUGGER`, `WEBVIEW2_BROWSER_EXECUTABLE_FOLDER`, `WEBVIEW2_USER_DATA_FOLDER`, …) and
/// `WebKitGTK`'s inspector servers (`WEBKIT_INSPECTOR_SERVER`, `WEBKIT_INSPECTOR_HTTP_SERVER`), and `GTK_DEBUG`. Each
/// is a developer's switch, and each opened an inspector in an installed app. Then [`LOADS_CODE`] and [`TLS_SWITCHES`]. A debug build keeps
/// them.
#[must_use]
pub fn env_overrides(debug: bool, names: impl IntoIterator<Item = OsString>) -> Vec<OsString> {
    if debug {
        return Vec::new();
    }
    // Windows' variable names ignore case
    let switch = |name: &str| {
        let name = name.to_ascii_uppercase();
        name.starts_with("WEBVIEW2_")
            || name.starts_with("WEBKIT_INSPECTOR")
            || name == "GTK_DEBUG"
            || LOADS_CODE.contains(&name.as_str())
            || TLS_SWITCHES.contains(&name.as_str())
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

/// Windows may send a report of a crash to Microsoft, or keep its dump on the disk. What this process has in memory, the
/// app's secret and its users' data, stays out of it; the stacks, which show where it happened, are still there. A debug
/// build keeps everything for its developer.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn no_memory_in_crash_reports() {
    use windows_sys::Win32::System::ErrorReporting::{WER_FAULT_REPORTING_FLAG_NOHEAP, WerSetFlags};

    if !cfg!(debug_assertions) {
        // SAFETY: a flag of this process, no pointers. A failure leaves Windows' default, no reason not to start
        let _ = unsafe { WerSetFlags(WER_FAULT_REPORTING_FLAG_NOHEAP) };
    }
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

/// A process and a TCP port it listens on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Listener {
    pub pid: u32,
    pub port: u16,
}

/// A process: its id, its parent's, its exe's file name.
#[derive(Debug, Clone)]
pub struct Process {
    pub pid: u32,
    pub parent: u32,
    pub exe: String,
}

/// The debugging ports among `listening` (every listening TCP socket on the PC): those of the app's (`app`) child
/// processes that are WebView2's browser ([`BROWSER_EXE`], any case). Other children (a browser the app opened a link
/// in) are not WebView2's.
#[must_use]
pub fn debugging_ports(listening: &[Listener], processes: &[Process], app: u32) -> Vec<Listener> {
    let browsers: Vec<u32> = processes
        .iter()
        .filter(|process| process.parent == app && process.exe.eq_ignore_ascii_case(BROWSER_EXE))
        .map(|process| process.pid)
        .collect();
    listening.iter().filter(|listener| browsers.contains(&listener.pid)).copied().collect()
}

/// Calls `found` once, with the first debugging port of WebView2's browser ([`debugging_ports`]); looks every
/// [`watch_pause`] until then.
#[cfg(windows)]
pub fn watch_port(found: impl FnOnce(Listener) + Send + 'static) {
    std::thread::spawn(move || {
        let app = std::process::id();
        let began = std::time::Instant::now();
        loop {
            if let Some(&port) = debugging_ports(&win::listening(), &win::processes(), app).first() {
                found(port);
                return;
            }
            std::thread::sleep(watch_pause(began.elapsed()));
        }
    });
}

/// The PC's processes and listening TCP sockets, from Windows.
#[cfg(windows)]
#[allow(unsafe_code)]
mod win {
    use super::{Listener, Process};
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE, NO_ERROR};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCPROW_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER,
    };
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };

    const AF_INET: u32 = 2;
    const AF_INET6: u32 = 23;

    /// Every process: id, parent, exe name.
    pub fn processes() -> Vec<Process> {
        let mut found = Vec::new();
        // SAFETY: a snapshot handle, closed below; each entry is a PROCESSENTRY32W with its dwSize set, as the calls
        // require, and szExeFile is read up to its NUL within its fixed 260 units.
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snapshot == INVALID_HANDLE_VALUE {
                return found;
            }
            let mut entry: PROCESSENTRY32W = std::mem::zeroed();
            entry.dwSize = u32::try_from(size_of::<PROCESSENTRY32W>()).unwrap_or(0);
            let mut more = Process32FirstW(snapshot, &raw mut entry) != 0;
            while more {
                let name: Vec<u16> = entry.szExeFile.iter().copied().take_while(|&unit| unit != 0).collect();
                found.push(Process {
                    pid: entry.th32ProcessID,
                    parent: entry.th32ParentProcessID,
                    exe: String::from_utf16_lossy(&name),
                });
                more = Process32NextW(snapshot, &raw mut entry) != 0;
            }
            CloseHandle(snapshot);
        }
        found
    }

    /// Every listening TCP socket, IPv4 and IPv6, with its process.
    pub fn listening() -> Vec<Listener> {
        let mut found = Vec::new();
        for (family, row_size) in
            [(AF_INET, size_of::<MIB_TCPROW_OWNER_PID>()), (AF_INET6, size_of::<MIB_TCP6ROW_OWNER_PID>())]
        {
            let Some(table) = table(family) else { continue };
            // the table: a u32 count, then the rows (each 4-aligned) after the count's own alignment padding (none
            // for these u32-only rows; MIB_TCP6ROW_OWNER_PID starts with bytes, 4-aligned too)
            let count = table.first().copied().unwrap_or(0) as usize;
            let bytes = table.len() * 4;
            for row in 0..count {
                let start = 4 + row * row_size;
                if start + row_size > bytes {
                    break;
                }
                // SAFETY: the row lies inside the buffer (checked above); read as a copy, whatever its alignment
                let listener = unsafe {
                    let at = table.as_ptr().cast::<u8>().add(start);
                    if family == AF_INET {
                        let row = at.cast::<MIB_TCPROW_OWNER_PID>().read_unaligned();
                        (row.dwOwningPid, row.dwLocalPort)
                    } else {
                        let row = at.cast::<MIB_TCP6ROW_OWNER_PID>().read_unaligned();
                        (row.dwOwningPid, row.dwLocalPort)
                    }
                };
                // the port is in network byte order in the low 16 bits
                let port = u16::from_be(u16::try_from(listener.1 & 0xffff).unwrap_or(0));
                found.push(Listener { pid: listener.0, port });
            }
        }
        found
    }

    /// `GetExtendedTcpTable`'s listeners table for `family`, as u32s (the table's alignment).
    fn table(family: u32) -> Option<Vec<u32>> {
        let mut size = 0u32;
        // SAFETY: first with no buffer, to learn the size; then a buffer of at least that size (sockets may appear
        // in between: ERROR_INSUFFICIENT_BUFFER again, so a few tries with the new size)
        unsafe {
            GetExtendedTcpTable(std::ptr::null_mut(), &raw mut size, 0, family, TCP_TABLE_OWNER_PID_LISTENER, 0);
            for _ in 0..4 {
                let mut buffer = vec![0u32; (size as usize).div_ceil(4) + 1];
                let mut given = u32::try_from(buffer.len() * 4).unwrap_or(u32::MAX);
                let result = GetExtendedTcpTable(
                    buffer.as_mut_ptr().cast(),
                    &raw mut given,
                    0,
                    family,
                    TCP_TABLE_OWNER_PID_LISTENER,
                    0,
                );
                if result == NO_ERROR {
                    return Some(buffer);
                }
                size = given;
            }
        }
        None
    }
}

/// GTK's inspector stays shut in every window of the app, the file picker too: `GtkWindow`'s `enable-debugging`
/// signal (`Ctrl+Shift+I`, `Ctrl+Shift+D`) gets a class handler that does nothing, in place of GTK's, which opens the
/// inspector whenever the user's GTK settings allow it. Call it on GTK's thread once GTK is up (Tauri's `setup`), before
/// a window opens.
#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
pub fn block_gtk_inspector() {
    use std::ffi::{c_char, c_int, c_void};

    #[link(name = "gobject-2.0")]
    unsafe extern "C" {
        fn g_type_class_ref(gtype: usize) -> *mut c_void;
        fn g_signal_override_class_handler(name: *const c_char, gtype: usize, handler: Option<unsafe extern "C" fn()>);
    }
    #[link(name = "gtk-3")]
    unsafe extern "C" {
        fn gtk_window_get_type() -> usize;
    }
    // `gboolean (*)(GtkWindow *, gboolean toggle)`: FALSE, not handled, and nothing opens
    unsafe extern "C" fn refuse(_window: *mut c_void, _toggle: c_int) -> c_int {
        0
    }
    // SAFETY: GTK is initialised and this is its thread (setup). The class reference is kept for the process, so the
    // class and its `enable-debugging` signal exist when the handler is replaced. The handler has the signal's
    // signature (window, toggle) -> gboolean; GObject calls it through the generic GCallback type, as C code does.
    unsafe {
        let window = gtk_window_get_type();
        g_type_class_ref(window);
        let handler =
            std::mem::transmute::<unsafe extern "C" fn(*mut c_void, c_int) -> c_int, unsafe extern "C" fn()>(refuse);
        g_signal_override_class_handler(c"enable-debugging".as_ptr(), window, Some(handler));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_port_watch_looks_closely_at_first_then_seldom() {
        assert_eq!(watch_pause(Duration::ZERO), Duration::from_millis(250));
        assert_eq!(watch_pause(Duration::from_secs(59)), Duration::from_millis(250));
        assert_eq!(watch_pause(Duration::from_secs(60)), Duration::from_secs(3));
    }

    #[test]
    fn release_builds_drop_the_web_views_and_gtks_switches_and_debug_builds_keep_them() {
        let names = || {
            [
                "PATH",
                "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
                "webview2_pipe_for_script_debugger",
                "WEBKIT_INSPECTOR_SERVER",
                "GTK_DEBUG",
                "GTK_THEME",
                "LD_PRELOAD",
                "GTK_MODULES",
                "Openssl_Conf",
                "SSLKEYLOGFILE",
                "GTK_IM_MODULE",
                "NOIRAPI_DEVTOOLS_PORT",
                "MY_WEBVIEW2_X",
            ]
            .map(OsString::from)
        };
        assert_eq!(
            env_overrides(false, names()),
            [
                "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
                "webview2_pipe_for_script_debugger",
                "WEBKIT_INSPECTOR_SERVER",
                "GTK_DEBUG",
                "LD_PRELOAD",
                "GTK_MODULES",
                "Openssl_Conf",
                "SSLKEYLOGFILE",
            ]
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
    fn code_from_outside_the_systems_and_the_apps_folders_is_foreign() {
        let maps = "\
55d0c0000000-55d0c0100000 r-xp 00000000 08:01 123  /usr/bin/hello
7f0000000000-7f0000100000 r-xp 00000000 08:01 124  /usr/lib/x86_64-linux-gnu/libgtk-3.so.0.2406.32
7f0000200000-7f0000300000 r-xp 00000000 08:01 125  /home/app/libmarker.so
7f0000300000-7f0000400000 r--p 00000000 08:01 125  /home/app/notes.so
7f0000400000-7f0000500000 r-xp 00000000 08:01 126  /tmp/x.so (deleted)
7f0000500000-7f0000600000 r-xp 00000000 08:01 125  /home/app/libmarker.so
7f0000600000-7f0000700000 r-xp 00000000 08:01 127  /tmp/.mount_App/usr/lib/libphp.so
7f0000700000-7f0000800000 rwxp 00000000 00:00 0
7f0000800000-7f0000900000 r-xp 00000000 00:01 9    /memfd:jit (deleted)
7ffd00000000-7ffd00001000 r-xp 00000000 00:00 0    [vdso]
";
        assert_eq!(foreign_code(maps, &["/tmp/.mount_App/"]), ["/home/app/libmarker.so", "/tmp/x.so"]);
        assert_eq!(foreign_code(maps, &["/tmp/"]), ["/home/app/libmarker.so"]);
        assert_eq!(foreign_code("", &[]), Vec::<String>::new());
    }

    #[test]
    fn only_webview2s_browser_among_the_apps_children_counts() {
        let process = |pid, parent, exe: &str| Process { pid, parent, exe: exe.to_string() };
        let processes = [
            process(10, 1, "hello.exe"),
            process(20, 10, "msedgewebview2.exe"),
            process(21, 20, "msedgewebview2.exe"),
            process(30, 10, "chrome.exe"),
            process(40, 99, "MSEdgeWebView2.exe"),
            process(50, 10, "MSEDGEWEBVIEW2.EXE"),
        ];
        let listening = [
            Listener { pid: 20, port: 9222 },
            Listener { pid: 21, port: 1111 },
            Listener { pid: 30, port: 2222 },
            Listener { pid: 40, port: 3333 },
            Listener { pid: 50, port: 4444 },
            Listener { pid: 10, port: 5555 },
        ];
        assert_eq!(
            debugging_ports(&listening, &processes, 10),
            [Listener { pid: 20, port: 9222 }, Listener { pid: 50, port: 4444 }],
            "a renderer (21), another app's WebView2 (40), a browser opened for a link (30) and the app itself (10) do not"
        );
        assert_eq!(debugging_ports(&listening, &processes, 77), Vec::<Listener>::new());
    }
}
