//! Signing in to an app's hosted service in the system browser, with a loopback redirect (RFC 8252 §7.3): the way
//! for a native app to sign in, rather than in its own window, where the app could read the password and the user
//! cannot see whose page it is. The app's PHP code (noirapi's sign-in client) does the OAuth; the shell carries the
//! browser's answer back to it.
//!
//! 1. PHP answers a request with `X-Noirapi-Sign-In: <the authorization URL>` (its `state` and PKCE challenge in it,
//!    no `redirect_uri`) and `X-Noirapi-Sign-In-Return: <a path of the app>`. Its body is what the window shows
//!    meanwhile ("Continue in your browser").
//! 2. The shell listens on `127.0.0.1` on a port the system picks, adds `redirect_uri=http://127.0.0.1:<port>/cb` to
//!    the URL and opens it in the system browser.
//! 3. The browser comes back to `/cb` with `code` and `state` (or `error`). A `state` other than the one asked for is
//!    refused and the shell waits on; the right one gets a page saying the tab can be closed, and the listener closes.
//! 4. The window goes to the return path with `code`, `state` and `redirect_uri` (the token request must send the
//!    same), or with `error` (and `error_description`): `error=timeout` after [`TIMEOUT`]. PHP checks `state` against
//!    its own and exchanges the code with the PKCE verifier.
//!
//! One sign-in at a time: a newer one ends the one before it without a word to the app. PHP keeps only the newest
//! `state`, and an answer about the older one would use that up.
//!
//! The other way, the device code (RFC 8628), needs nothing of the shell: the app shows a code and a link, which
//! opens in the browser as any outside link does. The app chooses (`docs/desktop-sign-in.md`).
//!
//! History:
//! - CREATED 2026-12-01: the design in `docs/desktop-sign-in.md` (2026-11-29), built.
//! - CHANGES 2026-12-22: a sign-in replaced by a newer one ends without an answer. It sent the window back with
//!   `error=cancelled`, over the newer one's page, and noirapi's client, which finishes a sign-in once, dropped the
//!   newer one's `state`: a second try always failed.
//! - CHANGES 2026-12-22: the answer always goes to the app's own address. It went to the return path on whatever page the
//!   window was on, which can be another site's (`ShellConfig::remote_pages`).
//! - CHANGES 2026-12-22: the browser's connections are answered side by side. Browsers open one ahead without using it,
//!   and the callback waited up to 5 s behind it.

use std::io::{Read as _, Write as _};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use noirapi_shell_php::Response;
use tauri::{AppHandle, Manager as _, Url, Wry};

/// The header with the authorization URL.
pub const HEADER: &str = "X-Noirapi-Sign-In";
/// The header with the app's path the window goes back to.
pub const RETURN_HEADER: &str = "X-Noirapi-Sign-In-Return";
/// How long the shell waits for the browser.
pub const TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// How long a connection to the listener may take to send its request.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
/// How many connections to the listener are read at once; more wait to be accepted.
const CONNECTIONS: usize = 16;
/// The path of the redirect on the loopback listener.
const CALLBACK_PATH: &str = "/cb";

/// The sign-in that is waiting: a newer one ends the older, which gives no answer.
static CURRENT: AtomicU64 = AtomicU64::new(0);

/// A sign-in PHP asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Start {
    /// the authorization URL, without `redirect_uri`
    authorize: Url,
    /// its `state`
    state: String,
    /// the app's path for the answer
    back: String,
}

/// How the browser's request to the listener ended.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Callback {
    /// our `state`: the query to hand on (`code`, `state` or `error`, `error_description`)
    Ours(Vec<(String, String)>),
    /// `/cb` with another `state`, or none
    WrongState,
    /// another path (the browser's favicon, a stray request)
    Elsewhere,
}

/// Takes a sign-in out of `response` (its headers go; its body stays for the window): `None` when PHP asked for none.
/// A bad request turns the answer into a 500 and comes back as `Err`, for `php.log`.
pub fn take(response: &mut Response, debug: bool) -> Option<Result<Start, String>> {
    let authorize = header(response, HEADER)?;
    let back = header(response, RETURN_HEADER).unwrap_or_default();
    response
        .headers
        .retain(|(name, _)| !name.eq_ignore_ascii_case(HEADER) && !name.eq_ignore_ascii_case(RETURN_HEADER));
    let start = parse(&authorize, &back, debug);
    if let Err(why) = &start {
        *response = Response::text(500, &format!("The app's sign-in could not start: {why}"));
    }

    Some(start)
}

fn header(response: &Response, name: &str) -> Option<String> {
    response.header(name).map(str::to_string)
}

/// The sign-in PHP named: an https URL (http too in a debug build, for a dev server) with a `state` and no
/// `redirect_uri`, and an app path to come back to.
fn parse(authorize: &str, back: &str, debug: bool) -> Result<Start, String> {
    let url = Url::parse(authorize).map_err(|e| format!("{HEADER} is not a URL ({e})"))?;
    if url.scheme() != "https" && !(debug && url.scheme() == "http") {
        return Err(format!("{HEADER} must be https"));
    }
    if url.query_pairs().any(|(name, _)| name == "redirect_uri") {
        return Err(format!("{HEADER} has a redirect_uri: the shell adds its own"));
    }
    let state = url
        .query_pairs()
        .find(|(name, _)| name == "state")
        .map(|(_, value)| value.into_owned())
        .filter(|state| !state.is_empty())
        .ok_or_else(|| format!("{HEADER} has no state"))?;
    if !back.starts_with('/') || back.starts_with("//") || back.contains('\\') {
        return Err(format!("{RETURN_HEADER} must be a path of the app, e.g. /sign-in/done"));
    }

    Ok(Start { authorize: url, state, back: back.to_string() })
}

/// The loopback redirect for `port`.
fn redirect_uri(port: u16) -> String {
    format!("http://127.0.0.1:{port}{CALLBACK_PATH}")
}

/// The authorization URL with the shell's `redirect_uri`.
fn with_redirect(start: &Start, redirect: &str) -> Url {
    let mut url = start.authorize.clone();
    url.query_pairs_mut().append_pair("redirect_uri", redirect);
    url
}

/// The app's path with the answer: `pairs` and `redirect_uri`.
fn answer(back: &str, pairs: &[(String, String)], redirect: &str) -> String {
    let Ok(mut url) = Url::parse("http://app.invalid").and_then(|base| base.join(back)) else {
        return back.to_string();
    };
    {
        let mut query = url.query_pairs_mut();
        for (name, value) in pairs {
            query.append_pair(name, value);
        }
        query.append_pair("redirect_uri", redirect);
    }
    let query = url.query().map(|q| format!("?{q}")).unwrap_or_default();

    format!("{}{query}", url.path())
}

/// What a request to the listener is, from its request target (`/cb?code=…&state=…`).
fn callback(target: &str, state: &str) -> Callback {
    let Ok(url) = Url::parse(&format!("http://127.0.0.1{target}")) else { return Callback::Elsewhere };
    if url.path() != CALLBACK_PATH {
        return Callback::Elsewhere;
    }
    let pairs: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(name, _)| matches!(name.as_ref(), "code" | "state" | "error" | "error_description"))
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect();
    let theirs = pairs.iter().find(|(name, _)| name == "state").map(|(_, value)| value.as_str());
    if theirs.is_some_and(|theirs| same(theirs, state)) { Callback::Ours(pairs) } else { Callback::WrongState }
}

/// Equal, in a time that does not depend on where they differ.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |diff, (x, y)| diff | (x ^ y)) == 0
}

/// Starts the sign-in: the listener, the browser, and a thread that sends the window `label` back with the answer.
pub fn begin(handle: &AppHandle<Wry>, label: &str, start: Start) -> Result<(), String> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|e| format!("no port on 127.0.0.1: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let redirect = redirect_uri(port);
    let me = CURRENT.fetch_add(1, Ordering::SeqCst) + 1;
    let app = handle.config().product_name.clone().unwrap_or_else(|| "the app".to_string());
    noirapi_shell_php::embed::note(&format!("sign-in: in the browser, back on 127.0.0.1:{port}"));
    crate::webview::open_outside(&with_redirect(&start, &redirect));

    let (handle, label) = (handle.clone(), label.to_string());
    thread::spawn(move || {
        let replaced = || CURRENT.load(Ordering::SeqCst) != me;
        let Some(pairs) = wait(&listener, &start.state, &app, Instant::now() + TIMEOUT, replaced) else {
            noirapi_shell_php::embed::note("sign-in: replaced by a newer one");
            return;
        };
        let ended = pairs.iter().find(|(name, _)| name == "error").map_or("signed in", |(_, why)| why.as_str());
        noirapi_shell_php::embed::note(&format!("sign-in: {ended}"));
        let path = answer(&start.back, &pairs, &redirect);
        let target = handle.clone();
        let _ = handle.run_on_main_thread(move || {
            let window = target.get_webview_window(&label).or_else(|| target.get_webview_window("main"));
            if let Some(window) = window
                && let Ok(url) = crate::webview::app_url(&path).parse()
            {
                let _ = window.navigate(url);
                let _ = window.set_focus();
            }
        });
    });

    Ok(())
}

/// Serves the listener until the browser brings our `state` or the deadline passes (`error=timeout`): the pairs for
/// the app. `None` once `replaced` says a newer sign-in started: the app hears only of that one.
fn wait(
    listener: &TcpListener,
    state: &str,
    app: &str,
    deadline: Instant,
    replaced: impl Fn() -> bool,
) -> Option<Vec<(String, String)>> {
    let ended =
        |why: &str| Some(vec![("error".to_string(), why.to_string()), ("state".to_string(), state.to_string())]);
    if listener.set_nonblocking(true).is_err() {
        return ended("server_error");
    }
    // each connection on a thread of its own: a browser opens one ahead and leaves it idle, and the callback must not
    // wait behind it. `names` counts them too: every thread holds one
    let names = Arc::new((state.to_string(), app.to_string()));
    let (found, answers) = mpsc::channel();
    let mut pause = Duration::ZERO;
    loop {
        // the answer wakes this up at once
        let answer = answers.recv_timeout(pause);
        if replaced() {
            return None;
        }
        if let Ok(pairs) = answer {
            return Some(pairs);
        }
        if Instant::now() >= deadline {
            return ended("timeout");
        }
        pause = Duration::from_millis(100);
        if Arc::strong_count(&names) <= CONNECTIONS
            && let Ok((stream, _)) = listener.accept()
        {
            let (names, found) = (Arc::clone(&names), found.clone());
            thread::spawn(move || {
                if let Some(pairs) = serve(stream, &names.0, &names.1) {
                    let _ = found.send(pairs);
                }
            });
            pause = Duration::ZERO;
        }
    }
}

/// One request from the browser: our callback gets the closing page and its pairs come back; anything else gets its
/// page and `None`.
fn serve(mut stream: TcpStream, state: &str, app: &str) -> Option<Vec<(String, String)>> {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(REQUEST_TIMEOUT));
    let _ = stream.set_write_timeout(Some(REQUEST_TIMEOUT));
    let started = Instant::now();
    let mut head = Vec::new();
    let mut buf = [0u8; 1024];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") && head.len() < 16 * 1024 && started.elapsed() < REQUEST_TIMEOUT {
        match stream.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => head.extend_from_slice(&buf[..n]),
        }
    }
    let head = String::from_utf8_lossy(&head);
    let mut line = head.lines().next().unwrap_or_default().split(' ');
    let (method, target) = (line.next().unwrap_or_default(), line.next().unwrap_or_default());

    let (status, page, result) = match (method, callback(target, state)) {
        ("GET", Callback::Ours(pairs)) => {
            let failed = pairs.iter().any(|(name, _)| name == "error");
            let text = if failed {
                format!("The sign-in did not finish. Go back to {app} to see why.")
            } else {
                format!("You are signed in. You can close this tab and go back to {app}.")
            };
            ("200 OK", text, Some(pairs))
        }
        ("GET", Callback::WrongState) => (
            "400 Bad Request",
            format!("This is not the sign-in {app} is waiting for. Start it again from {app}."),
            None,
        ),
        _ => ("404 Not Found", "Not found".to_string(), None),
    };
    let body = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>{app}</title></head>\
         <body style=\"font:16px system-ui,sans-serif;margin:3em\"><p>{}</p></body></html>",
        html(&page)
    );
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\n\
         Referrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.flush();

    result
}

fn html(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start() -> Start {
        parse("https://id.example.com/authorize?client_id=app&state=s1&code_challenge=c", "/sign-in/done", false)
            .unwrap()
    }

    #[test]
    fn php_asks_for_an_https_url_with_a_state_and_an_app_path() {
        assert_eq!(start().state, "s1");
        let refused = |url: &str, back: &str| parse(url, back, false).unwrap_err();
        assert!(refused("http://id.example.com/authorize?state=s", "/done").contains("https"));
        assert!(parse("http://127.0.0.1:8080/authorize?state=s", "/done", true).is_ok(), "a dev server, debug build");
        assert!(refused("https://id.example.com/authorize?client_id=app", "/done").contains("no state"));
        assert!(refused("https://id.example.com/a?state=s&redirect_uri=x", "/done").contains("its own"));
        for back in ["", "done", "//evil.example.com/", "https://evil.example.com/", "/\\evil"] {
            assert!(refused("https://id.example.com/a?state=s", back).contains("path of the app"), "{back}");
        }
    }

    #[test]
    fn the_headers_go_and_a_bad_request_is_a_500() {
        let mut response = Response {
            status: 200,
            headers: vec![
                (HEADER.to_string(), "https://id.example.com/a?state=s".to_string()),
                (RETURN_HEADER.to_string(), "/done".to_string()),
                ("Content-Type".to_string(), "text/html".to_string()),
            ],
            body: b"Continue in your browser".to_vec(),
            ..Response::default()
        };
        assert_eq!(take(&mut response, false).unwrap().unwrap().back, "/done");
        assert_eq!(response.headers, [("Content-Type".to_string(), "text/html".to_string())]);
        assert_eq!(response.body, b"Continue in your browser");

        let mut none = Response::default();
        assert!(take(&mut none, false).is_none());
        let mut bad = Response { headers: vec![(HEADER.to_string(), "nope".to_string())], ..Response::default() };
        assert!(take(&mut bad, false).unwrap().is_err());
        assert_eq!(bad.status, 500);
    }

    #[test]
    fn the_browser_goes_out_with_the_loopback_redirect_and_the_window_comes_back_with_the_answer() {
        let redirect = redirect_uri(50123);
        assert_eq!(redirect, "http://127.0.0.1:50123/cb");
        let out = with_redirect(&start(), &redirect);
        assert_eq!(
            out.as_str(),
            "https://id.example.com/authorize?client_id=app&state=s1&code_challenge=c&redirect_uri=http%3A%2F%2F127.0.0.1%3A50123%2Fcb"
        );
        let pairs = vec![("code".to_string(), "a b&c".to_string()), ("state".to_string(), "s1".to_string())];
        assert_eq!(
            answer("/sign-in/done", &pairs, &redirect),
            "/sign-in/done?code=a+b%26c&state=s1&redirect_uri=http%3A%2F%2F127.0.0.1%3A50123%2Fcb"
        );
        assert!(answer("/done?next=%2Fx", &pairs, &redirect).starts_with("/done?next=%2Fx&code="));
    }

    #[test]
    fn only_our_state_on_the_callback_path_ends_the_wait() {
        assert_eq!(
            callback("/cb?code=xyz&state=s1&iss=https%3A%2F%2Fid.example.com", "s1"),
            Callback::Ours(vec![("code".into(), "xyz".into()), ("state".into(), "s1".into())])
        );
        assert_eq!(
            callback("/cb?error=access_denied&error_description=No&state=s1", "s1"),
            Callback::Ours(vec![
                ("error".into(), "access_denied".into()),
                ("error_description".into(), "No".into()),
                ("state".into(), "s1".into())
            ])
        );
        assert_eq!(callback("/cb?code=xyz&state=other", "s1"), Callback::WrongState);
        assert_eq!(callback("/cb?code=xyz", "s1"), Callback::WrongState);
        assert_eq!(callback("/favicon.ico", "s1"), Callback::Elsewhere);
    }

    fn get(port: u16, target: &str) -> String {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        write!(stream, "GET {target} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n").unwrap();
        let mut reply = String::new();
        let _ = stream.read_to_string(&mut reply);
        reply
    }

    #[test]
    fn the_listener_refuses_strangers_and_answers_the_browser() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let waiting = thread::spawn(move || wait(&listener, "s1", "MyApp", Instant::now() + TIMEOUT, || false));

        assert!(get(port, "/favicon.ico").starts_with("HTTP/1.1 404"));
        let stranger = get(port, "/cb?code=stolen&state=other");
        assert!(stranger.starts_with("HTTP/1.1 400") && stranger.contains("not the sign-in MyApp is waiting for"));
        let browser = get(port, "/cb?code=xyz&state=s1");
        assert!(browser.starts_with("HTTP/1.1 200") && browser.contains("close this tab and go back to MyApp"));
        assert_eq!(
            waiting.join().unwrap(),
            Some(vec![("code".to_string(), "xyz".to_string()), ("state".to_string(), "s1".to_string())])
        );
        assert!(TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_err(), "the listener is closed");
    }

    #[test]
    fn a_connection_the_browser_leaves_idle_does_not_hold_up_the_callback() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let waiting = thread::spawn(move || wait(&listener, "s1", "MyApp", Instant::now() + TIMEOUT, || false));
        let idle = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        thread::sleep(Duration::from_millis(300));

        let started = Instant::now();
        assert!(get(port, "/cb?code=xyz&state=s1").starts_with("HTTP/1.1 200"));
        assert!(waiting.join().unwrap().is_some());
        assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
        drop(idle);
    }

    #[test]
    fn a_sign_in_ends_on_time_and_silently_when_a_newer_one_starts() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let timeout = wait(&listener, "s1", "MyApp", Instant::now(), || false);
        assert_eq!(
            timeout,
            Some(vec![("error".to_string(), "timeout".to_string()), ("state".to_string(), "s1".to_string())])
        );
        let replaced = wait(&listener, "s1", "MyApp", Instant::now() + TIMEOUT, || true);
        assert_eq!(replaced, None, "the app hears nothing of it: an answer would use up the newer one's state");
    }
}
