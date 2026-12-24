//! `noirapi.dll`: the shell's native library, installed next to the exe. For now it holds the embedded PHP's SAPI
//! (`csrc/sapi.c`) and PHP's import (`php8ts.dll`); more of the shell's native code will join it (it is not PHP's: PHP's
//! own files are in `php\`).
//!
//! The shell's exe imports nothing of PHP. At launch it checks every installed file against the hashes compiled into
//! it (`noirapi-shell-php`'s `integrity`), then loads `php\php8ts.dll` and this DLL by their full paths (so this DLL's
//! import is that `php8ts.dll`). A changed `php8ts.dll` never runs: it is refused before it is loaded.
//!
//! The DLL exports one function, [`noirapi_php_open`]: it returns the table of the SAPI's calls ([`Api`]), with the
//! version of that table ([`ABI`]) first. The shell's copy of the table (`noirapi-shell-php`, `embed::ffi::Api`) must
//! match it field for field; the shell refuses a DLL of another version.
//!
//! History:
//! - CREATED 2026-11-28: `sapi.c` and its `build.rs` moved here from `noirapi-shell-php`, which linked `php8ts.dll`
//!   into the exe (Windows loaded it before `main`).
//! - CHANGES 2026-11-28: installed next to the exe, not in `php\`: it is the shell's native library, not PHP's.
//! - CHANGES 2026-12-01: ABI 2, `stderr_to`: PHP's last words before it ends the process itself reach `php.log`.
//! - CHANGES 2026-12-01: ABI 3, the body goes to the shell as PHP writes it (`nsp_request.write`), not in a buffer.
//! - CHANGES 2026-12-24: ABI 4, `has_source_key`: the library of an app whose own PHP is encrypted holds its key.

// the whole crate is the C boundary: a table of the SAPI's functions
#![allow(unsafe_code)]

use std::ffi::{c_char, c_int, c_void};

/// The version of [`Api`]: raised on every change to the table or to the structs its calls take.
pub const ABI: u32 = 4;

/// PHP's log messages: a buffer and its length, valid for the call.
pub type LogFn = extern "C" fn(*const c_char, usize);

/// The SAPI's calls (`csrc/sapi.c`). The structs they take (`nsp_pair`, `nsp_request`, `nsp_response`) are passed as
/// pointers; their layout is `sapi.c`'s.
#[repr(C)]
pub struct Api {
    /// [`ABI`]
    pub abi: u32,
    pub is_zts: unsafe extern "C" fn() -> c_int,
    pub startup: unsafe extern "C" fn(*const *const c_char, usize, *const c_void, usize, c_int, LogFn) -> c_int,
    pub thread_start: unsafe extern "C" fn(),
    pub thread_end: unsafe extern "C" fn(),
    pub handle: unsafe extern "C" fn(*const c_void, *mut c_void) -> c_int,
    pub response_free: unsafe extern "C" fn(*mut c_void),
    pub shutdown: unsafe extern "C" fn(),
    /// stderr into this file (UTF-16 on Windows): what PHP says as it ends the process itself (ABI 2)
    pub stderr_to: unsafe extern "C" fn(*const c_void) -> c_int,
    /// 1 when the library was built with the key of the app's encrypted PHP (ABI 4)
    pub has_source_key: unsafe extern "C" fn() -> c_int,
}

unsafe extern "C" {
    fn nsp_is_zts() -> c_int;
    fn nsp_startup(
        settings: *const *const c_char,
        settings_len: usize,
        environment: *const c_void,
        environment_len: usize,
        threads: c_int,
        log: LogFn,
    ) -> c_int;
    fn nsp_thread_start();
    fn nsp_thread_end();
    fn nsp_handle(request: *const c_void, response: *mut c_void) -> c_int;
    fn nsp_response_free(response: *mut c_void);
    fn nsp_shutdown();
    fn nsp_stderr_to(path: *const c_void) -> c_int;
    fn nsp_has_source_key() -> c_int;
}

static API: Api = Api {
    abi: ABI,
    is_zts: nsp_is_zts,
    startup: nsp_startup,
    thread_start: nsp_thread_start,
    thread_end: nsp_thread_end,
    handle: nsp_handle,
    response_free: nsp_response_free,
    shutdown: nsp_shutdown,
    stderr_to: nsp_stderr_to,
    has_source_key: nsp_has_source_key,
};

/// The table of the SAPI's calls; it lives as long as the DLL (the shell never unloads it).
#[unsafe(no_mangle)]
pub extern "C" fn noirapi_php_open() -> *const Api {
    &raw const API
}
