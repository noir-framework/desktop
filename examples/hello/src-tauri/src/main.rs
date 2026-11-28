//! The example app: everything app-specific a shell needs is this config.

// No console window next to the app in release builds
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use noirapi_shell::ShellConfig;

fn main() {
    noirapi_shell::run(
        ShellConfig::new("hello.desktop", include_str!("../../build/build-id"))
            // the build's files, checked at every launch before PHP is loaded (build.sh writes the list)
            .sealed(include_str!("../../build/integrity"))
            .data_dir("storage"),
        tauri::generate_context!(),
    );
}
