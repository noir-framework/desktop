//! Linux: the app's pages over HTTP on `127.0.0.1`, served by the shell itself (PHP inside it, as on Windows).
//!
//! WebKitGTK cannot carry a web app on a custom scheme: it keeps no cookies there (neither `Set-Cookie` nor
//! `document.cookie`), shows a redirect's empty body instead of following `Location`, and crashes in
//! `webkit_uri_scheme_request_get_http_body` on a request body that holds a file (an upload). Plain HTTP has none of
//! that, so on Linux the window talks HTTP to the shell over loopback.
//!
//! A port on loopback can be reached by every program on this PC, so each start makes a token: the window's first
//! page is [`ENTER_PATH`]`?t=<token>`, which sets it as an `HttpOnly`, `SameSite=Lax` cookie and sends the window on.
//! Not Strict: the first navigation comes from the loading page (another site), and a Strict cookie set on it is not
//! sent on its redirect. The cookie lives only in the app's own `WebKit` profile anyway.
//! A request without that cookie gets 403, one for another `Host` (DNS rebinding) 421, one with two `Host` lines 400
//! (the gate would check one and PHP see the other). PHP never sees the cookie.
//! The port is the app's own (from its identifier) when it is free, so the origin, and with it localStorage, stays
//! the same from one start to the next; otherwise any free port.
//!
//! History:
//! - CREATED 2026-11-28: instead of the custom scheme on Linux (the spike in `WSLg`: cookies, redirects, uploads).
//! - CHANGES 2026-12-01: two `Host` lines are a 400: the gate checked the first, PHP's `HTTP_HOST` was the last.
//! - CHANGES 2026-12-24: the entry's `to` is held to the same rule as every other path of the app ([`is_app_path`]).

use std::fmt::Write as _;
use std::io::Cursor;
use std::sync::Arc;
use std::thread;

use noirapi_shell_php::{Request, Response, random_hex};
use tauri::{AppHandle, Manager as _, Url, Wry};

use crate::PhpState;

/// The window's first page: sets the token cookie and sends the window to `to` (a path of the app).
pub const ENTER_PATH: &str = "/__noirapi/enter";
/// The cookie that carries the token.
const COOKIE: &str = "noirapi_shell";
/// Threads that read requests from the socket; PHP's own threads run them.
const ACCEPTORS: usize = 4;
/// The app's own ports: 49152 + (a hash of its identifier) % 16384, the dynamic range.
const FIRST_PORT: u16 = 49152;

/// The running server: its origin and the token of this start.
#[derive(Debug, Clone)]
pub struct Loopback {
    pub origin: Url,
    token: String,
}

impl Loopback {
    /// The window's first URL: it gets the token cookie there and goes on to `path`.
    #[must_use]
    pub fn entry(&self, path: &str) -> String {
        format!("{}{ENTER_PATH}?t={}&to={}", self.origin.as_str().trim_end_matches('/'), self.token, encode(path))
    }
}

/// Starts the server on the app's port (or any free one) and its acceptor threads; requests wait for PHP (503 until
/// it is up).
pub fn start(handle: &AppHandle<Wry>, identifier: &str, app: &str) -> Result<Loopback, String> {
    let server = tiny_http::Server::http(("127.0.0.1", own_port(identifier)))
        .or_else(|_| tiny_http::Server::http(("127.0.0.1", 0)))
        .map_err(|e| format!("no port on 127.0.0.1 for the app's pages: {e}"))?;
    let port = server.server_addr().to_ip().map(|addr| addr.port()).ok_or("the server has no TCP address")?;
    let origin: Url = format!("http://127.0.0.1:{port}").parse().map_err(|e| format!("origin: {e}"))?;
    let token = random_hex(32).map_err(|e| format!("token: {e}"))?;
    let gate = Arc::new(Gate { host: format!("127.0.0.1:{port}"), token: token.clone(), app: app.to_string() });

    let server = Arc::new(server);
    for n in 0..ACCEPTORS {
        let (server, gate, handle) = (Arc::clone(&server), Arc::clone(&gate), handle.clone());
        thread::Builder::new()
            .name(format!("loopback-{n}"))
            .spawn(move || {
                for request in server.incoming_requests() {
                    serve(&handle, &gate, request);
                }
            })
            .map_err(|e| format!("loopback thread: {e}"))?;
    }

    Ok(Loopback { origin, token })
}

/// What every request is checked against.
struct Gate {
    /// `127.0.0.1:<port>`: the only `Host` the window sends
    host: String,
    token: String,
    /// the app's name, for the refusal
    app: String,
}

/// What to do with a request, before PHP: the shell's answer, or PHP's turn (with the token cookie taken out).
#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    /// the shell answers itself
    Answer { status: u16, headers: Vec<(String, String)>, body: String },
    /// PHP answers; the request's `Cookie` header without the token
    Php { cookie: Option<String> },
}

impl Gate {
    /// `hosts`: every `Host` line of the request (HTTP allows one).
    fn check(&self, hosts: &[&str], url: &str, cookie: Option<&str>) -> Verdict {
        let refuse = |status: u16, body: String| Verdict::Answer { status, headers: Vec::new(), body };
        if hosts.len() > 1 {
            return refuse(400, "Bad request".to_string());
        }
        if hosts != [self.host.as_str()] {
            return refuse(421, "Misdirected request".to_string());
        }
        let (path, query) = url.split_once('?').unwrap_or((url, ""));
        if path == ENTER_PATH {
            if param(query, "t").is_some_and(|token| same(&token, &self.token)) {
                let to = param(query, "to").filter(|to| crate::webview::is_app_path(to));
                let set = format!("{COOKIE}={}; Path=/; HttpOnly; SameSite=Lax", self.token);
                let location = to.unwrap_or_else(|| "/".to_string());
                return Verdict::Answer {
                    status: 303,
                    headers: vec![("Set-Cookie".into(), set), ("Location".into(), location)],
                    body: String::new(),
                };
            }
            return refuse(403, "Forbidden".to_string());
        }

        let (ours, rest) = split_cookies(cookie.unwrap_or_default());
        if !ours.is_some_and(|token| same(token, &self.token)) {
            return refuse(403, format!("This page belongs to {}: open it from the app.", self.app));
        }

        Verdict::Php { cookie: (!rest.is_empty()).then_some(rest) }
    }
}

/// One request: the gate, then PHP (on one of its threads; the answer is written from there).
fn serve(handle: &AppHandle<Wry>, gate: &Gate, mut request: tiny_http::Request) {
    let header = |name: &'static str| {
        request.headers().iter().find(|h| h.field.equiv(name)).map(|h| h.value.as_str().to_string())
    };
    let hosts: Vec<String> =
        request.headers().iter().filter(|h| h.field.equiv("Host")).map(|h| h.value.as_str().to_string()).collect();
    let cookie = header("Cookie");
    let hosts: Vec<&str> = hosts.iter().map(String::as_str).collect();
    let cookie = match gate.check(&hosts, request.url(), cookie.as_deref()) {
        Verdict::Answer { status, headers, body } => {
            let response = Response { status, headers, body: body.into_bytes(), ..Response::default() };
            respond(request, response);
            return;
        }
        Verdict::Php { cookie } => cookie,
    };
    let path = request.url().split('?').next().unwrap_or_default().to_string();
    let (origin, site, asked) = (header("Origin"), header("Sec-Fetch-Site"), header("X-Noirapi-Update"));
    let found = |name: &str| match name {
        "Origin" => origin.as_deref(),
        "Sec-Fetch-Site" => site.as_deref(),
        "X-Noirapi-Update" => asked.as_deref(),
        _ => None,
    };
    if let Some(response) = crate::update::answer(handle, request.method().as_str(), &path, found) {
        respond(request, response);
        return;
    }
    let Some(php) = handle.state::<PhpState>().get() else {
        respond(request, Response::text(503, "The app is starting."));
        return;
    };

    let mut body = Vec::new();
    if request.as_reader().read_to_end(&mut body).is_err() {
        respond(request, Response::text(400, "The request's body could not be read."));
        return;
    }
    let mut headers: Vec<(String, String)> = request
        .headers()
        .iter()
        .filter(|h| !h.field.equiv("Cookie"))
        .map(|h| (h.field.as_str().as_str().to_string(), h.value.as_str().to_string()))
        .collect();
    if let Some(cookie) = cookie {
        headers.push(("Cookie".into(), cookie));
    }
    let to_php =
        Request { method: request.method().as_str().to_string(), uri: request.url().to_string(), headers, body };

    let handle = handle.clone();
    php.submit(to_php, move |mut response| {
        crate::sign_in(&handle, "main", &mut response);
        crate::notify::answer(&handle, &mut response);
        respond(request, response);
    });
}

/// PHP's (or the shell's) answer, as HTTP; a header that is not valid HTTP is left out, and so are the ones the
/// server writes itself (length, transfer encoding, connection). A file body (a handed-over file, or PHP's output
/// spooled to `temp/`) is sent as it is read, so its size never has to fit in memory.
fn respond(request: tiny_http::Request, response: Response) {
    let headers: Vec<tiny_http::Header> = response
        .headers
        .iter()
        .filter(|(name, _)| {
            !["content-length", "transfer-encoding", "connection"].contains(&name.to_ascii_lowercase().as_str())
        })
        .filter_map(|(name, value)| {
            tiny_http::Header::from_bytes(name.as_bytes(), crate::header_value(name, value).as_bytes()).ok()
        })
        .collect();
    let status = tiny_http::StatusCode(response.status);
    let _ = if let Some(file) = response.file {
        let len = usize::try_from(file.len).ok();
        request.respond(tiny_http::Response::new(status, headers, file.reader(), len, None))
    } else {
        let len = response.body.len();
        request.respond(tiny_http::Response::new(status, headers, Cursor::new(response.body), Some(len), None))
    };
}

/// The app's own port in the dynamic range, from its identifier (FNV-1a), so its origin stays the same between
/// starts when the port is free.
fn own_port(identifier: &str) -> u16 {
    let hash = identifier.bytes().fold(0x811c_9dc5_u32, |hash, b| (hash ^ u32::from(b)).wrapping_mul(0x0100_0193));
    FIRST_PORT + u16::try_from(hash % 16384).unwrap_or(0)
}

/// The token cookie's value and the other cookies, as a `Cookie` header again.
fn split_cookies(header: &str) -> (Option<&str>, String) {
    let mut ours = None;
    let mut rest = Vec::new();
    for pair in header.split(';').map(str::trim).filter(|pair| !pair.is_empty()) {
        match pair.split_once('=') {
            Some((name, value)) if name == COOKIE => ours = Some(value),
            _ => rest.push(pair),
        }
    }

    (ours, rest.join("; "))
}

/// A query parameter, percent-decoded.
fn param(query: &str, name: &str) -> Option<String> {
    url_pairs(query).find(|(key, _)| key == name).map(|(_, value)| value)
}

fn url_pairs(query: &str) -> impl Iterator<Item = (String, String)> + '_ {
    tauri::Url::parse(&format!("http://x/?{query}"))
        .map(|url| url.query_pairs().map(|(k, v)| (k.into_owned(), v.into_owned())).collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
}

/// `path` for a query value.
fn encode(path: &str) -> String {
    path.bytes().fold(String::with_capacity(path.len()), |mut out, b| {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
        out
    })
}

/// Compares the token in constant time (no early exit on the first different byte).
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |diff, (x, y)| diff | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gate() -> Gate {
        Gate { host: "127.0.0.1:50000".into(), token: "abc123".into(), app: "Acme".into() }
    }

    #[test]
    fn the_entry_sets_the_cookie_and_goes_on() {
        let host: &[&str] = &["127.0.0.1:50000"];
        let Verdict::Answer { status, headers, .. } =
            gate().check(host, "/__noirapi/enter?t=abc123&to=%2Freports%3Fa%3D1", None)
        else {
            panic!("the shell answers the entry");
        };
        assert_eq!(status, 303);
        assert!(headers.contains(&("Location".into(), "/reports?a=1".into())));
        assert!(
            headers.contains(&("Set-Cookie".into(), "noirapi_shell=abc123; Path=/; HttpOnly; SameSite=Lax".into()))
        );

        let Verdict::Answer { headers, .. } = gate().check(host, "/__noirapi/enter?t=abc123&to=//evil.example/", None)
        else {
            panic!("an answer");
        };
        assert!(headers.contains(&("Location".into(), "/".into())), "not to another host");
        assert!(matches!(gate().check(host, "/__noirapi/enter?t=wrong", None), Verdict::Answer { status: 403, .. }));
    }

    #[test]
    fn only_the_window_with_the_token_reaches_php() {
        let host: &[&str] = &["127.0.0.1:50000"];
        assert!(matches!(gate().check(host, "/", None), Verdict::Answer { status: 403, .. }));
        assert!(matches!(gate().check(host, "/", Some("noirapi_shell=nope")), Verdict::Answer { status: 403, .. }));
        assert!(matches!(
            gate().check(&["evil.example:50000"], "/", Some("noirapi_shell=abc123")),
            Verdict::Answer { status: 421, .. }
        ));
        assert!(matches!(gate().check(&[], "/", Some("noirapi_shell=abc123")), Verdict::Answer { status: 421, .. }));
        assert!(
            matches!(
                gate().check(&["127.0.0.1:50000", "evil.example"], "/", Some("noirapi_shell=abc123")),
                Verdict::Answer { status: 400, .. }
            ),
            "two Host lines: the gate would check one, PHP see the other"
        );
        assert_eq!(
            gate().check(host, "/", Some("PHPSESSID=s1; noirapi_shell=abc123; theme=dark")),
            Verdict::Php { cookie: Some("PHPSESSID=s1; theme=dark".into()) },
            "PHP never sees the token"
        );
        assert_eq!(gate().check(host, "/", Some("noirapi_shell=abc123")), Verdict::Php { cookie: None });
    }

    #[test]
    fn the_port_is_the_apps_own_and_in_the_dynamic_range() {
        let port = own_port("com.example.app");
        assert_eq!(port, own_port("com.example.app"), "the same each start");
        assert_ne!(port, own_port("org.noirapi.hello"));
        assert!((49152..=65535).contains(&port));
    }

    #[test]
    fn the_entry_url_carries_the_path() {
        let loopback = Loopback { origin: "http://127.0.0.1:50000".parse().unwrap(), token: "abc".into() };
        assert_eq!(loopback.entry("/a b?x=1"), "http://127.0.0.1:50000/__noirapi/enter?t=abc&to=%2Fa%20b%3Fx%3D1");
        assert!(same("abc", "abc") && !same("abc", "abd") && !same("abc", "ab"));
    }
}
