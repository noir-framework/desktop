//! Files PHP hands to the shell instead of sending them itself: noirapi's `Response::sendFile()` with
//! config `send_file: {header: X-Noirapi-File}` answers with that header (the file's absolute path) and no body; the
//! shell then sends the file.
//!
//! - Only a regular file inside one of the allowed roots (the writable root's `data\` and `temp\`), after resolving
//!   `..`, links and junctions; anything else is a 404, and the reason goes to the log.
//! - `Range: bytes=…` (one range) gets a 206 with that part (PDF viewers ask for parts), an impossible one a 416;
//!   several ranges get the whole file.
//! - An `ETag` (size and modification time, to the nanosecond); `If-None-Match` with it gets a `GET` or `HEAD` a 304,
//!   and `If-Range` sends the asked part only while the file still has that tag (the whole file otherwise).
//! - The file is opened once: its size, its tag and the bytes sent all come from that one handle, so a file PHP
//!   writes again meanwhile (a second click on "report.pdf") never pairs one version's headers with another's bytes.
//! - PHP's own headers stay (`Content-Type`, `Content-Disposition`, `Cache-Control`), its `Content-Length` and the
//!   hand-over header go.
//!
//! History:
//! - CREATED 2026-11-28: the shell's half of noirapi's `send_file`, as nginx's `X-Accel-Redirect` is on the web.
//! - CHANGES 2026-12-01: one handle for the headers and the bytes (they came from a `stat` of the path and a second
//!   open); the tag to the nanosecond (a file rewritten in the same second with the same size kept its tag, and a 304
//!   kept the old one in the window); 304 only for `GET` and `HEAD`; `If-Range`.

use std::fs::File;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::embed::{Request, Response};

/// The header PHP names the file in.
pub const HEADER: &str = "X-Noirapi-File";

/// Why a hand-over was refused (for the log; the window gets a plain 404).
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    /// not a file that exists
    Missing,
    /// outside every allowed root
    Outside,
    /// shorter than when it was opened: written again while it was being sent
    Changed,
}

/// Sends the file `response` names, if it names one; any other response comes back as it was. `Err` carries the
/// answer (a 404; a 503 for a file written again while it was read) and why.
pub fn resolve(response: Response, request: &Request, roots: &[PathBuf]) -> Result<Response, (Response, Refused)> {
    let Some(named) = response.header(HEADER).map(PathBuf::from) else {
        return Ok(response);
    };
    let not_found = |why| (Response::text(404, "Not found"), why);
    let path = allowed(&named, roots).map_err(not_found)?;
    let file = File::open(&path).map_err(|_| not_found(Refused::Missing))?;

    send(file, response, request).map_err(|why| match why {
        Refused::Changed => (Response::text(503, "The file changed while it was sent: try again."), why),
        _ => not_found(why),
    })
}

/// The answer for an open file: headers and bytes from this one handle.
fn send(mut file: File, response: Response, request: &Request) -> Result<Response, Refused> {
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
    headers.push(("Accept-Ranges".into(), "bytes".into()));
    headers.push(("ETag".into(), etag.clone()));
    let answer = |status: u16, headers: Vec<(String, String)>, body: Vec<u8>| Response {
        status,
        headers,
        body,
        peak_memory: response.peak_memory,
    };

    let head = request.method.eq_ignore_ascii_case("HEAD");
    let safe = head || request.method.eq_ignore_ascii_case("GET");
    if safe && request.header("If-None-Match").is_some_and(|tags| tags.split(',').any(|tag| tag.trim() == etag)) {
        return Ok(answer(304, headers, Vec::new()));
    }

    // a part of the version the window has, or the whole file: If-Range with another tag (or a date) means it changed
    let range = request.header("Range").filter(|_| request.header("If-Range").is_none_or(|tag| tag.trim() == etag));
    match range.map(|range| byte_range(range, len)) {
        Some(Some((start, end))) => {
            headers.push(("Content-Range".into(), format!("bytes {start}-{end}/{len}")));
            headers.push(("Content-Length".into(), (end - start + 1).to_string()));
            let body = if head { Vec::new() } else { read(&mut file, start, end - start + 1)? };
            Ok(answer(206, headers, body))
        }
        Some(None) if len > 0 && !is_multi(request) => {
            headers.push(("Content-Range".into(), format!("bytes */{len}")));
            Ok(answer(416, headers, Vec::new()))
        }
        _ => {
            headers.push(("Content-Length".into(), len.to_string()));
            let body = if head { Vec::new() } else { read(&mut file, 0, len)? };
            Ok(answer(response.status, headers, body))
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

    if inside { Ok(file) } else { Err(Refused::Outside) }
}

fn is_multi(request: &Request) -> bool {
    request.header("Range").is_some_and(|range| range.contains(','))
}

/// The first and last byte of a single `bytes=` range within `len` bytes; `None` when it is not one satisfiable
/// range (several ranges, another unit, past the end).
fn byte_range(header: &str, len: u64) -> Option<(u64, u64)> {
    let spec = header.trim().strip_prefix("bytes=")?.trim();
    if spec.contains(',') || len == 0 {
        return None;
    }
    let (first, last) = spec.split_once('-')?;
    let (first, last) = (first.trim(), last.trim());
    if first.is_empty() {
        // the last N bytes
        let suffix: u64 = last.parse().ok()?;
        if suffix == 0 {
            return None;
        }
        return Some((len.saturating_sub(suffix), len - 1));
    }
    let start: u64 = first.parse().ok()?;
    let end = if last.is_empty() { len - 1 } else { last.parse::<u64>().ok()?.min(len - 1) };

    (start <= end && start < len).then_some((start, end))
}

/// `count` bytes from `start`; [`Refused::Changed`] if the file has fewer now (cut while it was open).
fn read(file: &mut File, start: u64, count: u64) -> Result<Vec<u8>, Refused> {
    file.seek(SeekFrom::Start(start)).map_err(|_| Refused::Missing)?;
    let mut body = Vec::with_capacity(usize::try_from(count).unwrap_or(0));
    file.take(count).read_to_end(&mut body).map_err(|_| Refused::Missing)?;
    if u64::try_from(body.len()).ok() != Some(count) {
        return Err(Refused::Changed);
    }

    Ok(body)
}

#[cfg(test)]
mod tests {
    use std::fs;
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
        resolve(handed_over(file), &request, &[root.to_path_buf()]).unwrap()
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
        let mut opened = File::open(&file).unwrap();
        // cut after send() took its size (100) from the handle
        fs::OpenOptions::new().write(true).open(&file).unwrap().set_len(10).unwrap();
        assert_eq!(read(&mut opened, 0, 100), Err(Refused::Changed));
        assert_eq!(read(&mut opened, 0, 10).map(|body| body.len()), Ok(10));
        drop(opened);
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

        let response = send(opened, handed_over(&file), &Request::get("/report")).unwrap();
        assert_eq!(response.header("Content-Length"), Some("100"));
        assert_eq!(response.body, (0..100u8).collect::<Vec<_>>(), "one version: the one opened");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn single_byte_ranges_are_read_as_http_says() {
        assert_eq!(byte_range("bytes=0-99", 1000), Some((0, 99)));
        assert_eq!(byte_range("bytes=900-", 1000), Some((900, 999)));
        assert_eq!(byte_range("bytes=-100", 1000), Some((900, 999)));
        assert_eq!(byte_range("bytes=-5000", 1000), Some((0, 999)));
        assert_eq!(byte_range("bytes=990-5000", 1000), Some((990, 999)), "the end is cut to the file");
        assert_eq!(byte_range("bytes=1000-", 1000), None, "past the end");
        assert_eq!(byte_range("bytes=5-1", 1000), None);
        assert_eq!(byte_range("bytes=0-1,5-6", 1000), None, "several ranges: the whole file");
        assert_eq!(byte_range("items=0-1", 1000), None);
        assert_eq!(byte_range("bytes=-0", 1000), None);
        assert_eq!(byte_range("bytes=0-0", 0), None);
    }
}
