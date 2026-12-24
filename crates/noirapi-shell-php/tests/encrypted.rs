//! An app's own PHP encrypted in `app.phar` (`build/scripts/encrypt-source.php`; `sapi.c`, `nsp_compile_file`): a library
//! with the key runs it, one without the key, or with another build's, refuses it and never prints it.
//!
//! The key is compiled into `libnoirapi.so`, so this runs twice (gate.sh, windows.yml): after a plain
//! `cargo build -p noirapi-php`, and after one with `NOIRAPI_SOURCE_KEY` = [`KEY`], which must be set for the test too. PHP
//! starts once per process, so this file is its own test process, with one test.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::fs;
use std::path::PathBuf;

use noirapi_shell_php::{BRIDGE_FILE, DataDir, EmbedOptions, Php, Request, random_hex};

/// The key of [`SEALED`].
const KEY: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";

/// Made with OpenSSL's chacha20, not with our code, from a file that prints "hello from inside, line 5".
const SEALED: &str = "\
     4e5350454e43310a404142434445464748494a4b5703ce129e630aa590c2569de6bd8b2b316b0f2e87f56da83cbcbb2aa1fbb3ab1d82\
     3ffcbf9a2fba9fcd684955a5c86335b49af3103381f416fa16238091c181913819a1062b85642bef9b6fc98a4db9dcad0d382b92244f\
     9c60bd388107550cd0c7f11506280b86620a5d4d0c2180fd953a03a7de05e84eb7a76b137b1f4108a55709793d728a4e6b344dfab75c\
     4c04ba51eb24dc9dc04ecf14d8587e32a256f65de23643a4311963b6f5e82bd50fd7c7d997d8fabfc012a556eb3e2b033f01a33e5da0\
     fcd2d0ef2cd94a45dfd6b7d4f976b2a7b5c271ce36fb11a017b4";

/// The same file under the key of another build.
const OTHER_BUILD: &str = "\
     4e5350454e43310a404142434445464748494a4b1e265392e4945a96c6241e1dcecfcbca90fd008b24e8b8cb414a3812af2b2701d21b\
     5900fd288bde63f47fd50e8b17da0bc994c93c10968be854dbbc36201d82aeb100921c3878efb4a2c105b2a0de6e7f10afa39d0f5373\
     e69b52979eeb68a2942bf8c0757f5a2ca77f18cff5f94d78198270c79ddc724805a1f55fbacfd8dd15d4b4cc8ee55c6621fb17bc420e\
     ff75482345eee713ca838284e8de660d5a29e3780b734bfa51460636c4797229af568ec0921f3bf590386b4b18e4f48a753d9d9f48b8\
     217dfefc0fe975fb5547913e564470038c0159fe708aea39a6e2";

fn bytes(hex: &str) -> Vec<u8> {
    hex.as_bytes().chunks(2).map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap()).collect()
}

fn bridge() -> PathBuf {
    if let Some(path) = std::env::var_os("NOIRAPI_PHP_BRIDGE") {
        return path.into();
    }
    let exe = std::env::current_exe().unwrap();
    let found = exe.ancestors().skip(2).map(|dir| dir.join(BRIDGE_FILE)).find(|path| path.is_file());
    found.unwrap_or_else(|| panic!("no {BRIDGE_FILE} above {}: cargo build -p noirapi-php first", exe.display()))
}

/// Every file under `dir`.
fn files(dir: &std::path::Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() { found.extend(files(&path)) } else { found.push(path) }
    }
    found
}

#[test]
fn encrypted_php_runs_with_its_key_only_and_is_never_printed() {
    let keyed = match std::env::var("NOIRAPI_SOURCE_KEY") {
        Ok(key) if !key.is_empty() => {
            assert_eq!(key, KEY, "the library has to be built with this test's key");
            true
        }
        _ => false,
    };

    let root = std::env::temp_dir().join(format!("noirapi-shell-encrypted-{}", random_hex(4).unwrap()));
    let htdocs = root.join("htdocs");
    fs::create_dir_all(&htdocs).unwrap();
    fs::write(htdocs.join("sealed.php"), bytes(SEALED)).unwrap();
    fs::write(htdocs.join("other.php"), bytes(OTHER_BUILD)).unwrap();
    fs::write(htdocs.join("cut.php"), &bytes(SEALED)[..15]).unwrap();
    fs::write(htdocs.join("plain.php"), "<?php echo 'plain';").unwrap();
    fs::write(htdocs.join("short.php"), "NSP").unwrap();
    let opcache_on = "<?php echo function_exists('opcache_get_status') && opcache_get_status(false) ? 'yes' : 'no';";
    fs::write(htdocs.join("opcache.php"), opcache_on).unwrap();
    let script = htdocs.join("index.php");
    fs::write(
        &script,
        r"<?php
        $warnings = [];
        set_error_handler(static function (int $level, string $message) use (&$warnings): bool { $warnings[] = $message; return true; });
        include __DIR__ . '/' . substr(strtok($_SERVER['REQUEST_URI'], '?'), 1) . '.php';
        echo implode('|', $warnings);",
    )
    .unwrap();

    let data = DataDir::new(&root.join("data"));
    data.prepare("test", &[]).unwrap();
    let opcache = data.opcache();
    let mut options = EmbedOptions::bundled(&root, data, "app.desktop");
    options.php_dir = None;
    options.preload = Vec::new();
    options.bridge = bridge();
    options.extension_dir = None;
    options.script = script;
    options.docroot = htdocs;
    options.stderr_to_log = false;
    let php = Php::start(&options).expect("PHP starts");
    let get = |path: &str| {
        let response = php.call(Request::get(path));
        (response.status, String::from_utf8_lossy(&response.body).into_owned())
    };
    let log = || fs::read_to_string(options.log_file()).unwrap();

    // plain files as ever, with or without a key
    assert_eq!(get("/plain"), (200, "plain".to_string()));
    assert_eq!(get("/short"), (200, "NSP".to_string()));
    let (status, missing) = get("/missing");
    assert_eq!(status, 200);
    assert_eq!(missing.matches("Failed to open stream").count(), 1, "a missing file is said once: {missing}");
    assert_eq!(missing.matches("Failed opening").count(), 1, "{missing}");

    let refused = |path: &str| {
        let before = log().matches("is encrypted for another build of the app").count();
        let (status, body) = get(path);
        assert_eq!(status, 500, "{path}: {body}");
        assert!(body.is_empty(), "{path}: nothing of the file is printed: {body}");
        assert_eq!(log().matches("is encrypted for another build of the app").count(), before + 1, "{}", log());
    };
    refused("/other");
    refused("/cut");
    if keyed {
        for _ in 0..3 {
            assert_eq!(get("/sealed"), (200, "hello from inside, line 5".to_string()));
        }
    } else {
        refused("/sealed");
    }
    // and PHP goes on
    assert_eq!(get("/plain"), (200, "plain".to_string()));

    // OPcache's file cache would hold the source's strings, readable: only an app without encryption has one. PHP has
    // OPcache built in since 8.5; Debian's 8.4, which the gate tests with, runs without it
    let compiled = files(&opcache).iter().filter(|path| path.extension().is_some_and(|e| e == "bin")).count();
    let with_opcache = get("/opcache").1 == "yes";
    assert_eq!(compiled > 0, with_opcache && !keyed, "{compiled} compiled files in {}", opcache.display());
    assert!(with_opcache || !cfg!(windows), "Windows' PHP has OPcache");

    drop(php);
    let _ = fs::remove_dir_all(&root);
}
