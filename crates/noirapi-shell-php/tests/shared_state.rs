//! The build's check for `putenv()` and persistent connections (`build/scripts/shared-state-check.php`, run by
//! `stage-app.sh` before `app.phar`): the app's own code fails the build, a library's is listed, and a word in a
//! comment or a string is no use. It runs the script with `php` from the PATH, as `stage-app.sh` does.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use noirapi_shell_php::random_hex;

fn check(app: &Path) -> Output {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../build/scripts/shared-state-check.php");
    Command::new("php").arg(script).arg(app).output().expect("php on the PATH (the gate image has it)")
}

/// A staged app with `files` (path, code).
fn app(files: &[(&str, &str)]) -> PathBuf {
    let root = std::env::temp_dir().join(format!("noirapi-shared-state-{}", random_hex(4).unwrap()));
    for (path, code) in files {
        let file = root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, code).unwrap();
    }
    root
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn the_apps_own_putenv_and_persistent_connections_fail_the_build() {
    let root = app(&[(
        "app/lib/Jobs.php",
        r"<?php
namespace App\Lib;

final class Jobs
{
    public function run(\Redis $redis): void
    {
        putenv('CONFIG=desktop');
        \putenv('X=1');
        $db = new \PDO('sqlite::memory:', null, null, [\PDO::ATTR_PERSISTENT => true]);
        $redis->pconnect('127.0.0.1');
        $socket = pfsockopen('127.0.0.1', 6379);
        stream_socket_client('tcp://127.0.0.1:6379', $no, $error, 5, STREAM_CLIENT_CONNECT | STREAM_CLIENT_PERSISTENT);
    }
}
",
    )]);

    let output = check(&root);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    let found: Vec<String> = stderr(&output)
        .lines()
        .filter_map(|line| line.strip_prefix("shared-state: app/lib/Jobs.php:"))
        .map(|line| line.split_once(": ").unwrap().0.to_string())
        .collect();
    assert_eq!(
        found,
        [
            "8 putenv()",
            "9 putenv()",
            "10 ::ATTR_PERSISTENT",
            "11 ->pconnect()",
            "12 pfsockopen()",
            "13 STREAM_CLIENT_PERSISTENT"
        ],
        "{}",
        stderr(&output)
    );
    assert!(stderr(&output).contains("pass the value to proc_open()'s $env instead"));
    let _ = fs::remove_dir_all(root);
}

#[test]
fn words_that_are_not_uses_and_libraries_pass() {
    let root = app(&[
        (
            "app/lib/Clean.php",
            r"<?php
// putenv() is not used here; nor is PDO::ATTR_PERSISTENT
final class Clean
{
    /** pfsockopen() in a doc comment */
    public function putenv(string $x): string { return 'putenv(' . $x . ')'; }
    public function run(): string { return $this->putenv('a') . getenv('CONFIG'); }
}
function pg_pconnect_alike(): void {}
",
        ),
        ("htdocs/index.php", "<?php echo 'STREAM_CLIENT_PERSISTENT';"),
        ("vendor/symfony/console/Application.php", "<?php @putenv('COLUMNS=80');"),
    ]);

    let output = check(&root);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(0), "{}{stdout}", stderr(&output));
    assert!(
        stdout.contains("library, allowed (refused at run time if called): vendor/symfony/console/Application.php:1"),
        "{stdout}"
    );
    assert!(stdout.contains("the app's code uses neither putenv() nor persistent connections"), "{stdout}");
    let _ = fs::remove_dir_all(root);
}
