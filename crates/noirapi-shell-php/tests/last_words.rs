//! When PHP ends the process itself, its last words reach `php.log`, and the next run says the previous one died.
//!
//! PHP (8.4.28, 8.5.13) ends the process with `_exit(137)` when one allocation would pass its hard memory limit (twice
//! `memory_limit`), after a line on stderr. Arrays, objects and most string functions allocate "fallibly" and get the
//! usual "Allowed memory size" fatal instead; a call that grows one string, as `serialize()` of a big array does
//! (a cache entry, session data), reaches the hard limit. This test runs itself again as a child process that starts
//! PHP with a 16 MB limit and serializes 40 MB; the child dies, and this process checks what it left behind. PHP starts
//! once per process, so this file is its own test process (tests/embed.rs is another).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unreachable, clippy::indexing_slicing)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use noirapi_shell_php::{BRIDGE_FILE, DataDir, EmbedOptions, Php, Request, random_hex};

/// Set in the child: the folder of its app and data.
const CHILD: &str = "NOIRAPI_TEST_LAST_WORDS";

fn bridge() -> PathBuf {
    if let Some(path) = std::env::var_os("NOIRAPI_PHP_BRIDGE") {
        return path.into();
    }
    // <target>/<profile>/, above the folder cargo puts the test's exe in (deps/, since cargo 1.100 build/<package>/<hash>/)
    let exe = std::env::current_exe().unwrap();
    let found = exe.ancestors().skip(2).map(|dir| dir.join(BRIDGE_FILE)).find(|path| path.is_file());
    found.unwrap_or_else(|| panic!("no {BRIDGE_FILE} above {}: cargo build -p noirapi-php first", exe.display()))
}

/// PHP for `root`: its script serializes 40 MB (from 100 KB of input) when the URI says so.
fn start(root: &Path, stderr_to_log: bool) -> Php {
    fs::create_dir_all(root.join("htdocs")).unwrap();
    let script = root.join("htdocs/index.php");
    fs::write(
        &script,
        "<?php if ($_SERVER['REQUEST_URI'] === '/too-big') { $x = serialize(array_fill(0, 400, str_repeat('x', 100000))); } echo 'ok';",
    )
    .unwrap();
    let data = DataDir::new(&root.join("data"));
    data.prepare("test", &[]).unwrap();
    let mut options = EmbedOptions::bundled(root, data, "app.desktop");
    options.php_dir = None;
    options.preload = Vec::new();
    options.bridge = bridge();
    options.extension_dir = None;
    options.script = script;
    options.docroot = root.join("htdocs");
    options.settings.push("max_execution_time=0".to_string());
    options.settings.push("memory_limit=16M".to_string());
    options.stderr_to_log = stderr_to_log;

    Php::start(&options).expect("PHP starts")
}

#[test]
fn php_ending_the_process_leaves_its_last_words_in_the_log() {
    if let Some(root) = std::env::var_os(CHILD) {
        // the child: PHP's stderr into php.log, then a request past the hard limit; this call never returns
        let php = start(Path::new(&root), true);
        assert_eq!(php.call(Request::get("/")).body, b"ok");
        let _ = php.call(Request::get("/too-big"));
        unreachable!("PHP should have ended the process");
    }

    let root = std::env::temp_dir().join(format!("noirapi-shell-last-words-{}", random_hex(4).unwrap()));
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "php_ending_the_process_leaves_its_last_words_in_the_log", "--nocapture"])
        .env(CHILD, &root)
        .output()
        .unwrap();
    let log = root.join("data/logs/php.log");
    let written = fs::read_to_string(&log).unwrap_or_default();
    assert_eq!(
        child.status.code(),
        Some(137),
        "PHP's own _exit; child stderr: {}\nphp.log: {written}",
        String::from_utf8_lossy(&child.stderr)
    );
    assert!(written.contains("Hard memory limit of 33554432 bytes exhausted"), "{written}");
    assert!(!String::from_utf8_lossy(&child.stderr).contains("Hard memory limit"), "the line went to the log");

    // the next run (this process, stderr left alone) names the run that died, with its last line
    let php = start(&root, false);
    let next = fs::read_to_string(&log).unwrap();
    let previous = fs::read_to_string(root.join("data/logs/php.previous.log")).unwrap();
    assert_eq!(previous, written);
    assert!(
        next.lines().next().unwrap().contains("the previous run ended without stopping PHP")
            && next.contains("its last line: Hard memory limit of 33554432 bytes exhausted"),
        "{next}"
    );
    drop(php);
    let _ = fs::remove_dir_all(&root);
}
