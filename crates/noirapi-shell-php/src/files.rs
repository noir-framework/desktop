//! Files PHP hands to the shell instead of sending them itself: noirapi's `Response::sendFile()` with
//! config `send_file: {header: X-Noirapi-File}` answers with that header (the file's absolute path) and no body; the
//! shell then sends the file.
//!
//! - Only a regular file inside one of the allowed roots (the writable root's `data\` and `temp\`), after resolving
//!   `..`, links and junctions; anything else is a 404, and the reason goes to the log. Never the app's secret
//!   (`secret.key`), which lies in `data\` too: the path may hold what a request brought.
//! - `Range: bytes=…` (one range) gets a `GET` a 206 with that part (PDF viewers ask for parts), one past the end a
//!   416; several ranges, or a header that is no byte range, get the whole file.
//! - An `ETag` (size and modification time, to the nanosecond); `If-None-Match` with it gets a `GET` or `HEAD` a 304,
//!   and `If-Range` sends the asked part only while the file still has that tag (the whole file otherwise).
//! - The file is opened once: its size, its tag and the bytes sent all come from that one handle, so a file PHP
//!   writes again meanwhile (a second click on "report.pdf") never pairs one version's headers with another's bytes.
//!   The answer carries that handle ([`FileBody`]): the Linux window streams it, Windows' reads it once
//!   ([`Response::in_memory`]); a file cut meanwhile is a 503 there, never a short body.
//! - PHP's own headers stay (`Content-Type`, `Content-Disposition`, `Cache-Control`), its `Content-Length` and the
//!   hand-over header go.
//!
//! History:
//! - CREATED 2026-11-28: the shell's half of noirapi's `send_file`, as nginx's `X-Accel-Redirect` is on the web.
//! - CHANGES 2026-12-01: one handle for the headers and the bytes (they came from a `stat` of the path and a second
//!   open); the tag to the nanosecond (a file rewritten in the same second with the same size kept its tag, and a 304
//!   kept the old one in the window); 304 only for `GET` and `HEAD`; `If-Range`. The answer is the open file, not
//!   its bytes read into memory (a 2 GB file took 2 GB, and more on its way to the window).
//! - CHANGES 2026-12-22: a `Range` that is malformed, of another unit or not on a `GET` is ignored, as HTTP says (RFC
//!   9110, 14.2); it got a 416.
//! - CHANGES 2026-12-24: the app's secret is refused; `X-Content-Type-Options: nosniff`.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::data::SECRET_FILE;
use crate::embed::{FileBody, Request, Response};

/// The header PHP names the file in.
pub const HEADER: &str = "X-Noirapi-File";

/// Why a hand-over was refused (for the log; the window gets a plain 404).
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    /// not a file that exists
    Missing,
    /// outside every allowed root
    Outside,
    /// the app's secret, or a copy of it set aside
    Secret,
}

/// Sends the file `response` names, if it names one; any other response comes back as it was. `Err` carries the
/// 404 to answer and why.
pub fn resolve(response: Response, request: &Request, roots: &[PathBuf]) -> Result<Response, (Response, Refused)> {
    let Some(named) = response.header(HEADER).map(PathBuf::from) else {
        return Ok(response);
    };
    let not_found = |why| (Response::text(404, "Not found"), why);
    let path = allowed(&named, roots).map_err(not_found)?;
    let file = File::open(&path).map_err(|_| not_found(Refused::Missing))?;

    send(file, response, request).map_err(not_found)
}

/// The answer for an open file: headers and body ([`FileBody`]) from this one handle.
fn send(file: File, response: Response, request: &Request) -> Result<Response, Refused> {
    let meta = file.metadata().map_err(|_| Refused::Missing)?;
    if !meta.is_file() {
        return Err(Refused::Missing);
    }
    let len = meta.len();
    let etag = etag(len, meta.modified().ok());

    let mut headers: Vec<(String, String)> = response
        .headers
        .into_iter()
        .filter(|(name, _)| !name.eq_ignore_ascii_case(HEADER) && !name.eq_ignore_ascii_case("Content-Length"))
        .collect();
    if !headers.iter().any(|(name, _)| name.eq_ignore_ascii_case("X-Content-Type-Options")) {
        // a file somebody uploaded is what PHP says it is, never the page its content looks like
        headers.push(("X-Content-Type-Options".into(), "nosniff".into()));
    }
    headers.push(("Accept-Ranges".into(), "bytes".into()));
    headers.push(("ETag".into(), etag.clone()));
    let file = Arc::new(file);
    let answer = |status: u16, headers: Vec<(String, String)>, body: Option<(u64, u64)>| Response {
        status,
        headers,
        body: Vec::new(),
        file: body.map(|(start, len)| FileBody { file: Arc::clone(&file), start, len }),
        peak_memory: response.peak_memory,
    };

    let head = request.method.eq_ignore_ascii_case("HEAD");
    let safe = head || request.method.eq_ignore_ascii_case("GET");
    if safe && request.header("If-None-Match").is_some_and(|tags| tags.split(',').any(|tag| tag.trim() == etag)) {
        return Ok(answer(304, headers, None));
    }

    // a part of the version the window has, or the whole file: If-Range with another tag (or a date) means it changed
    let range = request
        .header("Range")
        .filter(|_| request.method.eq_ignore_ascii_case("GET"))
        .filter(|_| request.header("If-Range").is_none_or(|tag| tag.trim() == etag));
    match range.map_or(Asked::Whole, |range| byte_range(range, len)) {
        Asked::Part(start, end) => {
            headers.push(("Content-Range".into(), format!("bytes {start}-{end}/{len}")));
            headers.push(("Content-Length".into(), (end - start + 1).to_string()));
            Ok(answer(206, headers, Some((start, end - start + 1))))
        }
        Asked::PastTheEnd => {
            headers.push(("Content-Range".into(), format!("bytes */{len}")));
            Ok(answer(416, headers, None))
        }
        Asked::Whole => {
            headers.push(("Content-Length".into(), len.to_string()));
            Ok(answer(response.status, headers, (!head).then_some((0, len))))
        }
    }
}

/// A strong tag from the size and the modification time to the nanosecond (as the file system keeps it).
fn etag(len: u64, modified: Option<SystemTime>) -> String {
    let since = modified.and_then(|t| t.duration_since(UNIX_EPOCH).ok()).unwrap_or_default();

    format!("\"{len:x}-{:x}.{:x}\"", since.as_secs(), since.subsec_nanos())
}

/// `named` resolved (links, junctions, `..`), if it is a regular file inside one of `roots`.
fn allowed(named: &Path, roots: &[PathBuf]) -> Result<PathBuf, Refused> {
    let file = named.canonicalize().map_err(|_| Refused::Missing)?;
    if !file.is_file() {
        return Err(Refused::Missing);
    }
    let inside = roots.iter().filter_map(|root| root.canonicalize().ok()).any(|root| file.starts_with(root));
    if !inside {
        return Err(Refused::Outside);
    }

    if is_secret(&file) { Err(Refused::Secret) } else { Ok(file) }
}

/// Whether `file` is the app's secret: `secret.key`, `secret.key.new`, `secret.key.unreadable-…`, in any case (Windows'
/// names ignore it).
fn is_secret(file: &Path) -> bool {
    file.file_name().is_some_and(|name| name.to_string_lossy().to_ascii_lowercase().starts_with(SECRET_FILE))
}

/// What a `Range` header asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    /// the first and the last byte
    Part(u64, u64),
    /// a byte range the file has nothing of
    PastTheEnd,
    /// several ranges, another unit, or no range at all: the header is ignored
    Whole,
}

/// What `header` asks of a file of `len` bytes. An empty file is always sent whole.
fn byte_range(header: &str, len: u64) -> Asked {
    match span(header) {
        Some(_) if len == 0 => Asked::Whole,
        // the last N bytes
        Some((None, Some(0))) => Asked::PastTheEnd,
        Some((None, Some(suffix))) => Asked::Part(len.saturating_sub(suffix), len - 1),
        Some((Some(start), _)) if start >= len => Asked::PastTheEnd,
        Some((Some(start), end)) => Asked::Part(start, end.unwrap_or(len - 1).min(len - 1)),
        Some((None, None)) | None => Asked::Whole,
    }
}

/// The numbers of a single `bytes=<first>-<last>`, either of them absent; `None` when it is not one, or runs backwards.
fn span(header: &str) -> Option<(Option<u64>, Option<u64>)> {
    let (first, last) = header.trim().strip_prefix("bytes=")?.split_once('-')?;
    let number = |text: &str| if text.trim().is_empty() { Ok(None) } else { text.trim().parse::<u64>().map(Some) };
    let (first, last) = (number(first).ok()?, number(last).ok()?);

    (first.is_none() || last.is_none() || first <= last).then_some((first, last))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Read as _;
    use std::time::Duration;

    use super::*;

    /// A file of 100 known bytes in a folder of its own; the folder is the allowed root.
    fn report() -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("noirapi-files-{}", crate::data::random_hex(4).unwrap()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("report.pdf");
        fs::write(&file, (0..100u8).collect::<Vec<_>>()).unwrap();
        (dir, file)
    }

    fn handed_over(file: &Path) -> Response {
        Response { status: 200, headers: vec![(HEADER.to_string(), file.display().to_string())], ..Response::default() }
    }

    fn ask(method: &str, headers: &[(&str, &str)], file: &Path, root: &Path) -> Response {
        let request = Request {
            method: method.to_string(),
            headers: headers.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect(),
            ..Request::get("/report")
        };
        resolve(handed_over(file), &request, &[root.to_path_buf()]).unwrap().in_memory()
    }

    #[test]
    fn a_file_rewritten_within_the_same_second_gets_a_new_tag() {
        let second = UNIX_EPOCH + Duration::from_secs(1_764_590_000);
        let later = second + Duration::from_millis(250);
        assert_eq!(etag(100, Some(second)), etag(100, Some(second)));
        assert_ne!(etag(100, Some(second)), etag(100, Some(later)), "same size, same second");
        assert_ne!(etag(100, Some(second)), etag(101, Some(second)));
    }

    #[test]
    fn only_get_and_head_are_answered_not_modified() {
        let (dir, file) = report();
        let tag = ask("GET", &[], &file, &dir).header("ETag").unwrap().to_string();
        let tags = [("If-None-Match", tag.as_str())];
        assert_eq!(ask("GET", &tags, &file, &dir).status, 304);
        assert_eq!(ask("HEAD", &tags, &file, &dir).status, 304);
        let post = ask("POST", &tags, &file, &dir);
        assert_eq!(post.status, 200, "a POST is never answered from the window's cache");
        assert_eq!(post.body.len(), 100);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn if_range_sends_the_part_only_of_the_same_version() {
        let (dir, file) = report();
        let tag = ask("GET", &[], &file, &dir).header("ETag").unwrap().to_string();

        let part = ask("GET", &[("Range", "bytes=10-19"), ("If-Range", &tag)], &file, &dir);
        assert_eq!(part.status, 206);
        assert_eq!(part.body, (10..20u8).collect::<Vec<_>>());

        for stale in ["\"64-0.0\"", "Mon, 01 Dec 2026 10:00:00 GMT"] {
            let whole = ask("GET", &[("Range", "bytes=10-19"), ("If-Range", stale)], &file, &dir);
            assert_eq!(whole.status, 200, "{stale}: the file the window had parts of is gone: all of the new one");
            assert_eq!(whole.body.len(), 100);
            assert_eq!(whole.header("Content-Range"), None);
        }
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_file_cut_while_it_is_sent_is_refused_not_sent_short() {
        let (dir, file) = report();
        let request = Request::get("/report");
        let answer = resolve(handed_over(&file), &request, std::slice::from_ref(&dir)).unwrap();
        let body = answer.file.clone().expect("the answer is the open file, not its bytes");
        assert_eq!((body.start, body.len), (0, 100));
        assert_eq!(answer.body, b"");
        // cut after the answer took its size (100) from the handle
        fs::OpenOptions::new().write(true).open(&file).unwrap().set_len(10).unwrap();
        assert_eq!(body.read_all().unwrap_err().kind(), std::io::ErrorKind::UnexpectedEof);
        let mut streamed = Vec::new();
        assert!(body.reader().read_to_end(&mut streamed).is_err(), "a stream ends with an error, not short and quiet");
        assert_eq!(answer.in_memory().status, 503);
        let _ = fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn headers_and_bytes_are_of_the_file_as_it_was_opened() {
        let (dir, file) = report();
        let opened = File::open(&file).unwrap();
        // PHP writes the report again (a new file renamed over the old one, as noirapi's cache does)
        let new = dir.join("report.new");
        fs::write(&new, b"a shorter, newer report").unwrap();
        fs::rename(&new, &file).unwrap();

        let response = send(opened, handed_over(&file), &Request::get("/report")).unwrap().in_memory();
        assert_eq!(response.header("Content-Length"), Some("100"));
        assert_eq!(response.body, (0..100u8).collect::<Vec<_>>(), "one version: the one opened");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn the_apps_secret_is_never_sent() {
        let (dir, file) = report();
        for name in ["secret.key", "Secret.Key", "secret.key.new", "secret.key.unreadable-1764590000"] {
            fs::write(dir.join(name), "the key").unwrap();
            let asked = [dir.join(name), dir.join("missing/..").join(name)];
            assert_eq!(allowed(&asked[0], std::slice::from_ref(&dir)), Err(Refused::Secret), "{name}");
            assert!(allowed(&asked[1], std::slice::from_ref(&dir)).is_err(), "{name}");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.join("secret.key"), dir.join("report.txt")).unwrap();
            assert_eq!(allowed(&dir.join("report.txt"), std::slice::from_ref(&dir)), Err(Refused::Secret), "a link");
        }
        assert!(allowed(&file, std::slice::from_ref(&dir)).is_ok());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn single_byte_ranges_are_read_as_http_says() {
        assert_eq!(byte_range("bytes=0-99", 1000), Asked::Part(0, 99));
        assert_eq!(byte_range("bytes=900-", 1000), Asked::Part(900, 999));
        assert_eq!(byte_range("bytes=-100", 1000), Asked::Part(900, 999));
        assert_eq!(byte_range("bytes=-5000", 1000), Asked::Part(0, 999));
        assert_eq!(byte_range("bytes=990-5000", 1000), Asked::Part(990, 999), "the end is cut to the file");
        assert_eq!(byte_range("bytes=1000-", 1000), Asked::PastTheEnd);
        assert_eq!(byte_range("bytes=-0", 1000), Asked::PastTheEnd);
        for ignored in ["bytes=0-1,5-6", "items=0-1", "bytes=5-1", "bytes=a-b", "bytes=-", "bytes=5", ""] {
            assert_eq!(byte_range(ignored, 1000), Asked::Whole, "{ignored}");
        }
        assert_eq!(byte_range("bytes=0-0", 0), Asked::Whole);
    }

    #[test]
    fn a_range_that_is_none_gets_the_whole_file_and_only_a_get_gets_a_part() {
        let (dir, file) = report();
        for (method, range, status) in [
            ("GET", "bytes=10-19", 206),
            ("GET", "bytes=100-", 416),
            ("GET", "bytes=5-1", 200),
            ("GET", "items=0-1", 200),
            ("HEAD", "bytes=10-19", 200),
            ("POST", "bytes=10-19", 200),
        ] {
            assert_eq!(ask(method, &[("Range", range)], &file, &dir).status, status, "{method} {range}");
        }
        fs::remove_dir_all(&dir).unwrap();
    }
}
