//! A real `php -S` with the shared router (build/templates/router.php): readiness, the gate, static files, the app's
//! SPA fallback, warm-up, stop. Needs a PHP CLI: `PHP_BIN`, else `php` on PATH; without one the tests say so and pass
//! (the gate's image, build/docker/tauri.Dockerfile, has one).

// a test file: a panic in a helper is the failure report (clippy's allow-unwrap-in-tests covers only #[test] fns)
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use noirapi_shell_php::{CliServer, DataDir, ServerOptions, random_hex};

fn php() -> Option<PathBuf> {
    let php = std::env::var_os("PHP_BIN").map_or_else(|| PathBuf::from("php"), PathBuf::from);
    let found = Command::new(&php).arg("-v").output().is_ok_and(|o| o.status.success());
    if !found {
        eprintln!("no PHP CLI (PHP_BIN or php on PATH): skipping");
    }
    found.then_some(php)
}

/// A minimal app: htdocs/{router.php, index.php, style.css, router.app.php, admin/index.html}.
fn app(root: &Path) -> PathBuf {
    let htdocs = root.join("htdocs");
    fs::create_dir_all(htdocs.join("admin")).unwrap();
    let router = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../build/templates/router.php");
    fs::copy(router, htdocs.join("router.php")).unwrap();
    fs::write(htdocs.join("index.php"), "<?php echo 'app:', $_SERVER['REQUEST_URI'], ':', getenv('CONFIG');").unwrap();
    fs::write(htdocs.join("style.css"), "body{}").unwrap();
    fs::write(htdocs.join("router.app.php"), "<?php return ['spa' => ['/admin/' => 'admin/index.html']];").unwrap();
    fs::write(htdocs.join("admin/index.html"), "<p>spa</p>").unwrap();

    htdocs.join("router.php")
}

fn start(php: PathBuf, root: &Path) -> CliServer {
    let data = DataDir::new(&root.join("data"));
    data.prepare("test", &[]).unwrap();
    let options = ServerOptions {
        php,
        extension_dir: None,
        router: app(root),
        docroot: root.to_path_buf(),
        data,
        config_name: "app.desktop".to_string(),
        cache_id: "test".to_string(),
        settings: Vec::new(),
        env: Vec::new(),
        start_timeout: Duration::from_secs(10),
    };

    CliServer::start(&options).unwrap()
}

fn raw_get(port: u16, path: &str, cookie: Option<&str>) -> String {
    use std::io::{Read as _, Write as _};

    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    let cookie = cookie.map(|c| format!("Cookie: {c}\r\n")).unwrap_or_default();
    // one write: write!() sends the pieces of its format separately, and php -S sometimes rejects a request that
    // arrives split ("Invalid request (Malformed HTTP request)")
    let request = format!("GET {path} HTTP/1.0\r\nHost: 127.0.0.1\r\n{cookie}Connection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response
}

#[test]
fn serves_the_app_behind_the_gate() {
    let Some(php) = php() else { return };
    let root = std::env::temp_dir().join(format!("noirapi-shell-php-server-{}", random_hex(4).unwrap()));
    let server = start(php, &root);

    // without the cookie: refused, the app and the static files alike
    assert!(raw_get(server.port(), "/", None).starts_with("HTTP/1.0 403"));
    assert!(raw_get(server.port(), "/style.css", None).starts_with("HTTP/1.0 403"));
    // a wrong token: refused, no cookie
    let wrong = raw_get(server.port(), "/__desktop/login?token=nope", None);
    assert!(wrong.starts_with("HTTP/1.0 403") && !wrong.contains("Set-Cookie"));

    // the window's first URL sets the cookie and redirects home
    let login = server.login_url();
    let path = &login[login.find("/__desktop").unwrap()..];
    let response = raw_get(server.port(), path, None);
    assert!(response.starts_with("HTTP/1.0 302"), "{response}");
    assert!(response.contains("Set-Cookie: noirapi_desktop="));
    assert!(response.contains("SameSite=Strict"));

    // with the cookie: the app (with CONFIG), static files with cache headers, the SPA fallback
    let home = server.get("/").unwrap();
    assert!(home.ends_with("app:/:app.desktop"), "{home}");
    let css = server.get("/style.css?v=1").unwrap();
    assert!(css.contains("Content-Type: text/css") && css.contains("immutable") && css.ends_with("body{}"));
    assert!(server.get("/admin/statements/42").unwrap().ends_with("<p>spa</p>"));
    // a PHP file is never served as a file, and .. never leaves htdocs
    assert!(server.get("/router.app.php").unwrap().ends_with("app:/router.app.php:app.desktop"));
    assert!(server.get("/../Cargo.toml").unwrap().contains("app:"));

    server.warm_up(&["/", "/x"]);
    let log = fs::read_to_string(root.join("data/logs/php-server.log")).unwrap();
    assert!(log.contains("Development Server"), "{log}");
    assert!(log.contains("200 GET /x "), "the router logs each app request: {log}");

    let port = server.port();
    drop(server);
    assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_err(), "PHP stops with the server");

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn reports_a_missing_router() {
    let root = std::env::temp_dir().join(format!("noirapi-shell-php-missing-{}", random_hex(4).unwrap()));
    let data = DataDir::new(&root);
    data.prepare("test", &[]).unwrap();
    let options = ServerOptions::bundled(&root, data, "app.desktop", "com.example.app");

    let error = CliServer::start(&options).unwrap_err();
    assert!(error.message.contains("app.phar is missing"), "{error}");

    fs::remove_dir_all(root).unwrap();
}
