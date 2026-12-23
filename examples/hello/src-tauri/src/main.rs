//! The example app: everything app-specific a shell needs is this config.

// No console window next to the app in release builds
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use noirapi_shell::ShellConfig;

fn main() {
    noirapi_shell::run(
        ShellConfig::new("hello.desktop", include_str!("../../build/build-id"))
            // the build's files, checked at every launch before PHP is loaded (build.sh writes the list)
            .sealed(include_str!("../../build/integrity"))
            .data_dir("storage")
            // a second start brings the window back
            .single_instance(true)
            // PHP's own default is 2M; the self-test uploads more (selftest.php)
            .setting("upload_max_filesize=20M")
            .setting("post_max_size=24M"),
        tauri::generate_context!(),
    );
}
