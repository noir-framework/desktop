//! The embedded PHP (`src/embed.rs`, `csrc/sapi.c`) against Debian's `libphp` (NTS, so one request thread): what a
//! request hands PHP, what comes back, uploads, errors, and the shared router (build/templates/router.php) running
//! inside the shell. PHP starts once per process, so every test shares one [`Php`].

// a test file: a panic in a helper is the failure report (clippy's allow-unwrap-in-tests covers only #[test] fns)
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unreachable, clippy::indexing_slicing)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use sha2::{Digest as _, Sha256};

use noirapi_shell_php::service::{SHELL_HEADER, TOKEN_ENV};
use noirapi_shell_php::{BRIDGE_FILE, DataDir, EmbedOptions, Php, Request, Response, Services, plain, random_hex};

/// The launch token the fixture's PHP gets ([`TOKEN_ENV`]), as the shell makes one when an app has services.
const TOKEN: &str = "0123456789abcdef0123456789abcdef";

/// `libnoirapi.so` of this build (`cargo build -p noirapi-php`, which build/scripts/gate.sh runs before the tests),
/// or the one `NOIRAPI_PHP_BRIDGE` names.
fn bridge() -> PathBuf {
    if let Some(path) = std::env::var_os("NOIRAPI_PHP_BRIDGE") {
        return path.into();
    }
    // <target>/<profile>/, above the folder cargo puts the test's exe in (deps/, since cargo 1.100 build/<package>/<hash>/)
    let exe = std::env::current_exe().unwrap();
    let found = exe.ancestors().skip(2).map(|dir| dir.join(BRIDGE_FILE)).find(|path| path.is_file());
    found.unwrap_or_else(|| panic!("no {BRIDGE_FILE} above {}: cargo build -p noirapi-php first", exe.display()))
}

struct Fixture {
    php: Arc<Php>,
    root: PathBuf,
}

/// htdocs/{router.php, router.app.php, index.php, style.css, admin/index.html, probe.php}; the "archive" is the router.
fn app(root: &Path) -> PathBuf {
    let htdocs = root.join("htdocs");
    fs::create_dir_all(htdocs.join("admin")).unwrap();
    let router = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../build/templates/router.php");
    fs::copy(router, htdocs.join("router.php")).unwrap();
    fs::write(htdocs.join("router.app.php"), "<?php return ['spa' => ['/admin/' => 'admin/index.html']];").unwrap();
    fs::write(htdocs.join("style.css"), "body{}").unwrap();
    fs::write(htdocs.join("admin/index.html"), "<p>spa</p>").unwrap();
    fs::write(htdocs.join("index.php"), PROBE).unwrap();

    htdocs.join("router.php")
}

/// The app behind the router: `/probe/<what>` answers one question each.
const PROBE: &str = r#"<?php
static $calls = 0;
$calls++;
$path = parse_url($_SERVER['REQUEST_URI'], PHP_URL_PATH);
switch ($path) {
    case '/probe/server':
        header('Content-Type: application/json');
        echo json_encode([
            'method' => $_SERVER['REQUEST_METHOD'],
            'uri' => $_SERVER['REQUEST_URI'],
            'query' => $_SERVER['QUERY_STRING'],
            'get' => $_GET,
            'host' => $_SERVER['SERVER_NAME'],
            'lang' => $_SERVER['HTTP_ACCEPT_LANGUAGE'] ?? null,
            'self' => $_SERVER['PHP_SELF'],
            'config' => getenv('CONFIG'),
            'secret' => getenv('APP_SECRET'),
            'root' => getenv('NOIRAPI_ROOT'),
            'secret_in_server' => isset($_SERVER['APP_SECRET']),
            'sapi' => PHP_SAPI,
            'calls' => $calls,
            'cookie' => $_COOKIE['s'] ?? null,
            'cwd' => getcwd(),
        ]);
        break;
    case '/probe/input':
        echo file_get_contents('php://input');
        break;
    case '/probe/post':
        echo json_encode($_POST);
        break;
    case '/probe/upload':
        $f = $_FILES['pdf'] ?? null;
        $ok = $f && is_uploaded_file($f['tmp_name']);
        echo json_encode(['name' => $f['name'] ?? null, 'size' => $f['size'] ?? null, 'error' => $f['error'] ?? null,
            'uploaded' => $ok, 'tmp_dir' => $ok ? dirname($f['tmp_name']) : null,
            'same' => $ok && file_get_contents($f['tmp_name']) === "%PDF-1.7\n" . substr(str_repeat(implode('', array_map('chr', range(0, 255))), 7813), 0, 2000000),
            'month' => $_POST['month'] ?? null]);
        break;
    case '/probe/status':
        http_response_code(404);
        header('X-Probe: yes');
        echo 'missing';
        break;
    case '/probe/redirect':
        header('Location: /elsewhere', true, 302);
        break;
    case '/probe/cookie':
        setcookie('s', 'v', ['path' => '/', 'httponly' => true, 'samesite' => 'Lax']);
        echo 'set';
        break;
    case '/probe/fatal':
        undefined_function();
        break;
    case '/probe/exit':
        echo 'before';
        exit;
    case '/probe/big':
        echo str_repeat('x', 5 * 1024 * 1024);
        break;
    case '/probe/huge':
        // past the shell's 8 MB in memory, written as an export would be: line by line
        for ($i = 0; $i < 200000; $i++) {
            printf("%08d,%s\n", $i, str_repeat('y', 47));
        }
        break;
    case '/probe/file':
        header('Content-Type: application/pdf');
        header('Content-Disposition: inline; filename="report.pdf"');
        header('Content-Length: 12345');
        header('X-Noirapi-File: ' . $_GET['path']);
        break;
    case '/probe/shell':
        $sent = $_SERVER['HTTP_X_NOIRAPI_SHELL'] ?? '';
        echo json_encode(['shell' => getenv('NOIRAPI_SHELL_TOKEN') && hash_equals(getenv('NOIRAPI_SHELL_TOKEN'), $sent), 'sent' => $sent]);
        break;
    case '/probe/checksums':
        $files = [];
        foreach ($_FILES['f'] ?? [] as $key => $values) {
            foreach ((array) $values as $i => $value) {
                $files[$i][$key] = $value;
            }
        }
        echo json_encode(array_map(static fn (array $f) => [
            'name' => $f['name'],
            'size' => $f['size'],
            'error' => $f['error'],
            'uploaded' => is_uploaded_file($f['tmp_name']),
            'sha256' => is_uploaded_file($f['tmp_name']) ? hash_file('sha256', $f['tmp_name']) : null,
        ], array_values($files)), JSON_UNESCAPED_UNICODE);
        break;
    case '/probe/sleep':
        usleep((int) $_GET['ms'] * 1000);
        echo 'slept';
        break;
    case '/probe/shared':
        $refused = [];
        foreach (['putenv' => ['X=1'], 'pfsockopen' => ['127.0.0.1', 9]] as $function => $args) {
            try {
                $function(...$args);
            } catch (Error $e) {
                $refused[$function] = $e->getMessage();
            }
        }
        echo json_encode(['exists' => function_exists('putenv'), 'refused' => $refused, 'getenv' => getenv('APP_SECRET')]);
        break;
    case '/probe/log':
        error_log('probe says hello');
        echo 'logged';
        break;
    default:
        echo 'app:', $path;
}
"#;

fn fixture() -> &'static Fixture {
    static FIXTURE: OnceLock<Fixture> = OnceLock::new();
    FIXTURE.get_or_init(|| {
        let root = std::env::temp_dir().join(format!("noirapi-shell-embed-{}", random_hex(4).unwrap()));
        let script = app(&root);
        let data = DataDir::new(&root.join("data"));
        data.prepare("test", &["storage"]).unwrap();
        fs::write(data.data().join("storage/report.pdf"), report()).unwrap();
        // compiled code of an app.phar from before (no record of which): PHP must not start with it
        fs::write(data.opcache().join("stale.bin"), "old code").unwrap();
        let mut options = EmbedOptions::bundled(&root, data, "app.desktop");
        options.php_dir = None;
        // the system's libphp (the bridge links it), not an installed php/libphp.so
        options.preload = Vec::new();
        options.bridge = bridge();
        options.extension_dir = None;
        // the test harness keeps its stderr (tests/last_words.rs checks the redirect, in a process of its own)
        options.stderr_to_log = false;
        options.script = script;
        options.docroot = root.join("htdocs");
        // Linux: PHP's timeout is a process-wide signal; the test process has many threads
        options.settings.push("max_execution_time=0".to_string());
        // as an app sets them (PHP's own default is 2M)
        options.settings.push("upload_max_filesize=20M".to_string());
        options.settings.push("post_max_size=24M".to_string());
        options.env.push(("APP_SECRET".to_string(), "s3cret".to_string()));
        options.env.push((TOKEN_ENV.to_string(), TOKEN.to_string()));

        Fixture { php: Arc::new(Php::start(&options).expect("PHP starts")), root }
    })
}

/// The bytes of the file the shell sends in the hand-over tests.
fn report() -> Vec<u8> {
    (0..1000u32).map(|i| u8::try_from(i % 256).unwrap()).collect()
}

fn call(request: Request) -> Response {
    fixture().php.call(request)
}

fn text(response: &Response) -> String {
    String::from_utf8_lossy(&response.body).into_owned()
}

fn json(response: &Response) -> serde_json::Value {
    serde_json::from_slice(&response.body).unwrap_or_else(|e| panic!("{e}: {}", text(response)))
}

#[test]
fn php_sees_the_request_and_the_shells_environment() {
    let response = call(Request {
        headers: vec![("Accept-Language".into(), "bg".into()), ("Cookie".into(), "s=1".into())],
        ..Request::get("/probe/server?x=1&y=two")
    });
    assert_eq!(response.status, 200);
    assert_eq!(response.header("Content-Type"), Some("application/json"));
    let body = json(&response);
    assert_eq!(body["method"], "GET");
    assert_eq!(body["query"], "x=1&y=two");
    assert_eq!(body["get"]["y"], "two");
    assert_eq!(body["host"], "app.localhost");
    assert_eq!(body["lang"], "bg");
    assert_eq!(body["self"], "/index.php", "the router sets it for noirapi's Kernel");
    assert_eq!(body["config"], "app.desktop");
    assert_eq!(body["secret"], "s3cret");
    assert_eq!(body["root"], "");
    assert_eq!(body["secret_in_server"], false, "Tracy prints $_SERVER");
    assert_eq!(body["sapi"], "noirapi-shell");
    assert_eq!(body["cookie"], "1");
    let data = fixture().root.join("data").canonicalize().unwrap();
    assert_eq!(
        Path::new(body["cwd"].as_str().unwrap()).canonicalize().unwrap(),
        data,
        "the writable root, as for php -S"
    );
}

#[test]
fn every_request_starts_clean() {
    let first = json(&call(Request::get("/probe/server")));
    let second = json(&call(Request::get("/probe/server")));
    assert_eq!(first["calls"], 1);
    assert_eq!(second["calls"], 1, "statics do not survive a request");
}

#[test]
fn bodies_reach_php_input_and_post() {
    let body: Vec<u8> = (0..3_000_000u32).map(|i| u8::try_from(i % 251).unwrap()).collect();
    let response = call(Request {
        method: "POST".into(),
        headers: vec![("Content-Type".into(), "application/octet-stream".into())],
        body: body.clone(),
        ..Request::get("/probe/input")
    });
    assert_eq!(response.body.len(), body.len());
    assert!(response.body.iter().eq(body.iter()), "php://input is the body, byte for byte");

    let response = call(Request {
        method: "POST".into(),
        headers: vec![("Content-Type".into(), "application/x-www-form-urlencoded".into())],
        body: b"a=1&b=two+words".to_vec(),
        ..Request::get("/probe/post")
    });
    assert_eq!(json(&response)["b"], "two words");
}

#[test]
fn a_multipart_upload_becomes_an_uploaded_file_in_temp() {
    // the same bytes the probe rebuilds to compare
    let pdf: Vec<u8> =
        b"%PDF-1.7\n".iter().copied().chain((0..2_000_000u32).map(|i| u8::try_from(i % 256).unwrap())).collect();
    let boundary = "----noirapi-test-boundary";
    let mut body = Vec::new();
    body.extend_from_slice(
        format!("--{boundary}\r\nContent-Disposition: form-data; name=\"month\"\r\n\r\n2026-07\r\n").as_bytes(),
    );
    body.extend_from_slice(
        format!("--{boundary}\r\nContent-Disposition: form-data; name=\"pdf\"; filename=\"JUL_2026.pdf\"\r\nContent-Type: application/pdf\r\n\r\n")
            .as_bytes(),
    );
    body.extend_from_slice(&pdf);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

    let response = call(Request {
        method: "POST".into(),
        headers: vec![("Content-Type".into(), format!("multipart/form-data; boundary={boundary}"))],
        body,
        ..Request::get("/probe/upload")
    });
    let body = json(&response);
    assert_eq!(body["name"], "JUL_2026.pdf");
    assert_eq!(body["size"], pdf.len());
    assert_eq!(body["error"], 0);
    assert_eq!(body["uploaded"], true);
    assert_eq!(body["month"], "2026-07");
    assert_eq!(body["same"], true, "the uploaded file holds the bytes sent");
    // PHP reports the real path: on macOS the temp folder is under /var, a link to /private/var; on Windows without
    // canonicalize's \\?\ prefix
    let temp = plain(&fs::canonicalize(fixture().root.join("data/temp")).unwrap());
    assert_eq!(Path::new(body["tmp_dir"].as_str().unwrap()), temp, "upload_tmp_dir is the writable root's temp");
}

#[test]
fn status_headers_redirects_and_cookies_come_back() {
    let response = call(Request::get("/probe/status"));
    assert_eq!(response.status, 404);
    assert_eq!(response.header("X-Probe"), Some("yes"));
    assert_eq!(text(&response), "missing");

    let response = call(Request::get("/probe/redirect"));
    assert_eq!(response.status, 302);
    assert_eq!(response.header("Location"), Some("/elsewhere"));

    let response = call(Request::get("/probe/cookie"));
    let cookie = response.header("Set-Cookie").unwrap();
    assert!(cookie.starts_with("s=v; path=/; HttpOnly; SameSite=Lax"), "{cookie}");
}

#[test]
fn errors_and_exit_end_only_the_request() {
    let response = call(Request::get("/probe/fatal"));
    assert_eq!(response.status, 500, "a fatal error before any output is a 500");
    assert!(!text(&response).contains("undefined_function"), "display_errors=0: {}", text(&response));

    let response = call(Request::get("/probe/exit"));
    assert_eq!(response.status, 200);
    assert_eq!(text(&response), "before");

    // and PHP still answers
    assert_eq!(text(&call(Request::get("/after"))), "app:/after");

    let _ = call(Request::get("/probe/log"));
    let log = fs::read_to_string(fixture().root.join("data/logs/php.log")).unwrap();
    assert!(log.contains("probe says hello"), "{log}");
    assert!(log.contains("Call to undefined function undefined_function()"), "{log}");
    assert!(log.contains("200 GET /probe/log"), "one line per request: {log}");
}

#[test]
fn a_request_that_waited_for_a_thread_says_so_in_the_log() {
    let fixture = fixture();
    // every thread busy (one on Linux's NTS PHP, four on Windows): the next request waits for them
    let (done, slow) = mpsc::channel();
    for _ in 0..fixture.php.threads() {
        let done = done.clone();
        fixture.php.submit(Request::get("/probe/sleep?ms=800"), move |response| {
            let _ = done.send(response);
        });
    }
    let quick = call(Request::get("/probe/sleep?ms=0&waited=1"));
    assert_eq!(text(&quick), "slept");
    for _ in 0..fixture.php.threads() {
        assert_eq!(text(&slow.recv().unwrap()), "slept");
    }

    let log = fs::read_to_string(fixture.root.join("data/logs/php.log")).unwrap();
    let line = log.lines().find(|line| line.contains("GET /probe/sleep?ms=0&waited=1")).unwrap();
    assert!(line.contains(" s for a free thread"), "{line}");
}

#[test]
fn putenv_and_persistent_sockets_are_refused() {
    let response = json(&call(Request::get("/probe/shared")));
    assert_eq!(response["exists"], false, "{response}");
    assert_eq!(response["refused"]["putenv"], "Call to undefined function putenv()");
    assert_eq!(response["refused"]["pfsockopen"], "Call to undefined function pfsockopen()");
    assert_eq!(response["getenv"], "s3cret", "the app's settings come from the shell, no putenv() needed");
    let log = fs::read_to_string(fixture().root.join("data/logs/php.log")).unwrap();
    assert!(!log.contains("PHP Warning:  Unknown function"), "names of extensions not loaded are no warning: {log}");
}

#[test]
fn a_huge_answer_is_a_file_in_temp_that_leaves_nothing_behind() {
    let fixture = fixture();
    let (tx, rx) = mpsc::channel();
    fixture.php.submit(Request::get("/probe/huge"), move |response| {
        let _ = tx.send(response);
    });
    let response = rx.recv().unwrap();
    assert_eq!(response.status, 200);
    assert_eq!(response.body, b"", "not held in memory");
    let file = response.file.clone().expect("spooled to a file");
    assert_eq!(file.len, 200_000 * 57);
    if cfg!(unix) {
        let left: Vec<_> = fs::read_dir(fixture.root.join("data/temp"))
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().starts_with("answer-"))
            .collect();
        assert!(left.is_empty(), "the spooled file has no name: {left:?}");
    }
    let body = response.in_memory().body;
    assert_eq!(body.len(), 200_000 * 57);
    let last = format!("00199999,{}\n", "y".repeat(47));
    assert!(body.starts_with(b"00000000,yyy") && body.ends_with(last.as_bytes()));
    assert_eq!(call(Request::get("/probe/huge")).body.len(), 200_000 * 57, "call() gives the bytes");
}

#[test]
fn big_answers_and_concurrent_callers_are_fine() {
    let response = call(Request::get("/probe/big"));
    assert_eq!(response.body.len(), 5 * 1024 * 1024);
    assert!(response.peak_memory > 0);

    let handles: Vec<_> =
        (0..8).map(|i| thread::spawn(move || text(&call(Request::get(&format!("/n/{i}")))))).collect();
    for (i, handle) in handles.into_iter().enumerate() {
        assert_eq!(handle.join().unwrap(), format!("app:/n/{i}"));
    }
}

#[test]
fn the_shared_router_serves_static_files_and_the_spa_inside_the_shell() {
    let response = call(Request::get("/style.css?v=3"));
    assert_eq!(response.status, 200);
    assert_eq!(response.header("Content-Type"), Some("text/css; charset=UTF-8"));
    assert_eq!(response.header("Cache-Control"), Some("public, max-age=31536000, immutable"));
    assert_eq!(text(&response), "body{}");

    let response = call(Request::get("/admin/reports/42"));
    assert_eq!(text(&response), "<p>spa</p>");

    assert_eq!(call(Request::get("/../etc/passwd")).status, 200, "never a file outside htdocs: the app answers");
}

#[test]
fn the_shell_sends_the_files_php_hands_over() {
    let root = &fixture().root;
    let inside = root.join("data/data/storage/report.pdf");
    let ask = |path: &Path, headers: Vec<(String, String)>| {
        call(Request { headers, ..Request::get(&format!("/probe/file?path={}", path.display())) })
    };

    let response = ask(&inside, vec![]);
    assert_eq!(response.status, 200);
    assert_eq!(response.body, report());
    assert_eq!(response.header("Content-Length"), Some("1000"), "the file's, not PHP's");
    assert_eq!(response.header("Content-Type"), Some("application/pdf"));
    assert_eq!(response.header("Content-Disposition"), Some("inline; filename=\"report.pdf\""));
    assert_eq!(response.header("X-Noirapi-File"), None, "the path never reaches the window");
    let etag = response.header("ETag").unwrap().to_string();

    let response = ask(&inside, vec![("Range".into(), "bytes=10-19".into())]);
    assert_eq!(response.status, 206);
    assert_eq!(response.body, report()[10..20]);
    assert_eq!(response.header("Content-Range"), Some("bytes 10-19/1000"));

    let response = ask(&inside, vec![("Range".into(), "bytes=5000-".into())]);
    assert_eq!(response.status, 416);

    let response = ask(&inside, vec![("If-None-Match".into(), etag)]);
    assert_eq!(response.status, 304);
    assert_eq!(response.body.len(), 0);

    assert_eq!(ask(&root.join("htdocs/style.css"), vec![]).status, 404, "outside data and temp");
    assert_eq!(ask(&root.join("data/data/storage/../../../htdocs/style.css"), vec![]).status, 404);
    assert_eq!(ask(&root.join("data/data/storage/missing.pdf"), vec![]).status, 404);
}

#[test]
fn php_starts_without_compiled_code_of_another_app_phar() {
    let fixture = fixture();
    let opcache = fixture.root.join("data/temp/opcache");

    assert!(!opcache.join("stale.bin").exists(), "the old compiled code was dropped");
    assert!(opcache.join(".app-stamp").is_file(), "the cache records which app it compiled");
    let log = fs::read_to_string(fixture.root.join("data/logs/php.log")).unwrap();
    assert!(log.contains("OPcache: the app changed"), "{log}");
}

#[test]
fn php_runs_once_per_process() {
    let _ = fixture();
    let data = DataDir::new(&std::env::temp_dir().join("noirapi-shell-embed-second"));
    let mut options = EmbedOptions::bundled(&fixture().root, data, "app.desktop");
    options.php_dir = None;
    options.preload = Vec::new();
    options.bridge = bridge();
    options.script = fixture().root.join("htdocs/router.php");
    let error = Php::start(&options).unwrap_err();
    assert!(error.message.contains("already started"), "{error}");
}

#[test]
fn a_service_calls_php_as_the_shell_and_stops_with_the_app() {
    // the shell sees each answer first, and may take headers out of it
    let services = Services::new(&fixture().php, TOKEN, |response| {
        response.headers.retain(|(name, _)| !name.eq_ignore_ascii_case("Content-Type"));
        response.headers.push(("X-Seen".into(), response.status.to_string()));
    });
    let (first, first_rx) = mpsc::channel();
    let (last, last_rx) = mpsc::channel();
    services.spawn("probe", move |service| {
        // a header of its own is replaced by the token
        let request = Request { headers: vec![(SHELL_HEADER.into(), "forged".into())], ..Request::get("/probe/shell") };
        first.send(service.call(request)).unwrap();
        let woke = service.wait(Duration::from_secs(30));
        last.send((woke, service.stopping(), service.call(Request::get("/probe/shell")).status)).unwrap();
    });

    let answer = first_rx.recv_timeout(Duration::from_secs(10)).expect("the service called PHP");
    assert_eq!(answer.status, 200);
    assert_eq!(json(&answer)["shell"], true, "PHP sees the launch token");
    assert_eq!((answer.header("X-Seen"), answer.header("Content-Type")), (Some("200"), None), "the shell saw it first");

    let stopping = Instant::now();
    assert!(services.stop(Duration::from_secs(5)), "the service returned");
    assert!(stopping.elapsed() < Duration::from_secs(2), "wait() woke at the stop, not at its timeout");
    let (woke, stopping_now, status) = last_rx.recv().unwrap();
    assert!(woke && stopping_now);
    assert_eq!(status, 503, "no call into PHP once the app is stopping");

    services.spawn("late", |_| panic!("a service is not started after stop"));
    assert!(services.stop(Duration::from_millis(100)));
}

#[test]
fn the_window_cannot_send_the_shell_header() {
    for name in [SHELL_HEADER, "x-noirapi-shell", "X-Noirapi_Shell"] {
        let response = call(Request { headers: vec![(name.into(), TOKEN.into())], ..Request::get("/probe/shell") });
        let body = json(&response);
        assert_eq!(body["shell"], false, "{name}");
        assert_eq!(body["sent"], "", "{name} never reaches PHP");
    }
}

/// Bytes that look random (xorshift), the same for every run.
fn noise(len: usize, mut seed: u64) -> Vec<u8> {
    (0..len)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed.to_le_bytes()[0]
        })
        .collect()
}

#[test]
fn uploaded_files_arrive_byte_for_byte() {
    // (name, content): every byte value, 5 MB of noise, text with CRLF and NUL,
    // near misses of the boundary line, one byte, none
    let files: Vec<(&str, Vec<u8>)> = vec![
        ("all bytes.bin", (0..=255u8).cycle().take(256 * 64).collect()),
        ("statement 10-2026.pdf", [b"%PDF-1.7\n".to_vec(), noise(5 * 1024 * 1024, 0x9e37_79b9_7f4a_7c15)].concat()),
        ("отчёт.csv", b"a;b\r\n1;\x002\r\n\r\n".to_vec()),
        ("boundary.txt", b"\r\n------noirapi-test-boundar\r\n----noirapi-test-boundary-\r\n".to_vec()),
        ("one.txt", b"x".to_vec()),
        ("empty.txt", Vec::new()),
    ];
    let boundary = "----noirapi-test-boundary";
    let mut body = Vec::new();
    for (name, content) in &files {
        body.extend_from_slice(
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"f[]\"; filename=\"{name}\"\r\nContent-Type: application/octet-stream\r\n\r\n")
                .as_bytes(),
        );
        body.extend_from_slice(content);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());

    let response = call(Request {
        method: "POST".into(),
        headers: vec![("Content-Type".into(), format!("multipart/form-data; boundary={boundary}"))],
        body,
        ..Request::get("/probe/checksums")
    });
    assert_eq!(response.status, 200);
    let received = json(&response);
    assert_eq!(received.as_array().map(Vec::len), Some(files.len()), "{received}");
    for ((name, content), got) in files.iter().zip(received.as_array().unwrap()) {
        let sent = noirapi_shell_php::integrity::to_hex(&Sha256::digest(content).into());
        assert_eq!(got["name"], *name);
        assert_eq!(got["error"], 0, "{name}");
        assert_eq!(got["size"], content.len(), "{name}");
        assert_eq!(got["uploaded"], true, "{name}");
        assert_eq!(got["sha256"], sent, "{name}: SHA-256 of the uploaded file against the source");
    }
}
