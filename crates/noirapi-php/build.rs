//! Compiles the embedded PHP's SAPI (`csrc/sapi.c`) and links PHP into `noirapi.dll`:
//!
//! - **Windows** (the app): the official thread-safe build's devel pack, `PHP_DEVEL_DIR` (headers in `include/`,
//!   `lib/php8ts.lib`), with the defines PHP's own `phpize` uses on Windows. The DLL imports `php8ts.dll`, which
//!   Windows loads from the DLL's own folder (`php\`) when the shell loads it; the exe imports nothing of PHP.
//! - **Linux** (tests): Debian's NTS `libphp` and the headers from `php-config` (`PHP_CONFIG`, default `php-config`).
//!
//! Both are in the build image (`build/docker/tauri.Dockerfile`).
//!
//! `NOIRAPI_SOURCE_KEY` (64 hex digits, `build/source-key` of the app being built) is compiled in as the key of its
//! encrypted PHP (`sapi.c`, `nsp_compile_file`); unset or empty, the library reads plain PHP only.

// a build script stops the build by a panic: cargo shows its message
#![allow(clippy::panic)]

use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=csrc/sapi.c");
    println!("cargo:rerun-if-env-changed=PHP_DEVEL_DIR");
    println!("cargo:rerun-if-env-changed=PHP_CONFIG");
    println!("cargo:rerun-if-env-changed=NOIRAPI_SOURCE_KEY");

    let mut build = cc::Build::new();
    build.file("csrc/sapi.c").include(source_key()).warnings(false);

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        windows(&mut build);
    } else {
        unix(&mut build);
    }

    build.compile("noirapi_sapi");
}

/// Writes `source_key.h` (`NSP_HAS_KEY`, `nsp_key`) and returns its folder. The message never shows the key.
fn source_key() -> PathBuf {
    let hex = env::var("NOIRAPI_SOURCE_KEY").unwrap_or_default();
    let hex = hex.trim();
    assert!(
        hex.is_empty() || (hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())),
        "NOIRAPI_SOURCE_KEY is not a key: 64 hex digits are needed (build/scripts/encrypt-source.php makes one)"
    );
    let bytes: Vec<String> =
        hex.as_bytes().chunks(2).map(|pair| format!("0x{}", String::from_utf8_lossy(pair))).collect();
    let (has, key) = if bytes.is_empty() { (0, "0".to_string()) } else { (1, bytes.join(", ")) };

    let dir = PathBuf::from(env::var_os("OUT_DIR").unwrap_or_default());
    let header = format!("#define NSP_HAS_KEY {has}\nstatic const unsigned char nsp_key[32] = {{{key}}};\n");
    if let Err(e) = std::fs::write(dir.join("source_key.h"), header) {
        panic!("writing source_key.h: {e}");
    }
    dir
}

fn windows(build: &mut cc::Build) {
    let Some(devel) = env::var_os("PHP_DEVEL_DIR").map(PathBuf::from) else {
        panic!("PHP_DEVEL_DIR is not set: the PHP devel pack (headers, php8ts.lib) is needed to build for Windows");
    };
    let include = devel.join("include");
    for dir in ["", "main", "Zend", "TSRM", "ext"] {
        build.include(include.join(dir));
    }
    // PHP's confutils.js (CFLAGS of a phpize build): the same ABI as php8ts.dll
    for (name, value) in [
        ("_WINDOWS", None),
        ("WINDOWS", Some("1")),
        ("ZEND_WIN32", Some("1")),
        ("PHP_WIN32", Some("1")),
        ("WIN32", None),
        ("_MBCS", None),
        ("_USE_MATH_DEFINES", None),
        ("ZTS", Some("1")),
        ("NDEBUG", None),
        ("ZEND_DEBUG", Some("0")),
        // the headers are configured for MSVC, which gets the signed intsafe.h functions this way (clang-cl too)
        ("ENABLE_INTSAFE_SIGNED_FUNCTIONS", None),
    ] {
        build.define(name, value);
    }
    if !cfg!(windows) {
        case_shims(build);
    }

    println!("cargo:rustc-link-search=native={}", devel.join("lib").display());
    println!("cargo:rustc-link-lib=dylib=php8ts");
}

/// Cross-building on Linux: cargo-xwin's Windows SDK headers are lower-case on a case-sensitive disk, and PHP includes
/// some by their mixed-case names. Each shim includes the lower-case header.
fn case_shims(build: &mut cc::Build) {
    let dir = PathBuf::from(env::var_os("OUT_DIR").unwrap_or_default()).join("case-shims");
    let _ = std::fs::create_dir_all(&dir);
    for (name, real) in [("Ws2tcpip.h", "ws2tcpip.h"), ("Winsock2.h", "winsock2.h"), ("IPHlpApi.h", "iphlpapi.h")] {
        let _ = std::fs::write(dir.join(name), format!("#include <{real}>\n"));
    }
    build.include(dir);
}

/// The C is ours to keep right: on Linux, where the gate compiles it, whatever the compiler doubts stops the build. The
/// checks at run time (stack, buffer lengths) cost nothing here; clang-cl has its own on by default (`/GS`).
fn strict(build: &mut cc::Build) {
    build.flag("-fstack-protector-strong");
    // the checked string functions need an optimised build
    if env::var("OPT_LEVEL").is_ok_and(|level| level != "0") {
        build.define("_FORTIFY_SOURCE", "2");
    }
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        for flag in ["-Wall", "-Wextra", "-Wformat=2", "-Wshadow", "-Wvla", "-Wno-unused-parameter", "-Werror"] {
            build.flag(flag);
        }
    }
}

fn unix(build: &mut cc::Build) {
    let php_config = env::var("PHP_CONFIG").unwrap_or_else(|_| "php-config".to_string());
    let output = Command::new(&php_config).arg("--includes").output();
    let Ok(output) = output else {
        panic!("{php_config} not found: PHP's headers and libphp (Debian: php8.4-dev, libphp8.4-embed) are needed");
    };
    for flag in String::from_utf8_lossy(&output.stdout).split_whitespace() {
        if let Some(dir) = flag.strip_prefix("-I") {
            // system headers: PHP's are not held to the warnings below
            build.flag("-isystem").flag(dir);
        }
    }
    strict(build);

    let prefix = Command::new(&php_config)
        .arg("--prefix")
        .output()
        .map_or_else(|_| "/usr".to_string(), |o| String::from_utf8_lossy(&o.stdout).trim().to_string());
    println!("cargo:rustc-link-search=native={prefix}/lib");
    println!("cargo:rustc-link-lib=dylib=php");
}
