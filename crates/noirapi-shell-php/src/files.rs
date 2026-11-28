//! Files PHP hands to the shell instead of sending them itself (`the plan` E4): noirapi's `Response::sendFile()` with
//! config `send_file: {header: X-Noirapi-File}` answers with that header (the file's absolute path) and no body; the
//! shell then sends the file.
//!
//! - Only a regular file inside one of the allowed roots (the writable root's `data\` and `temp\`), after resolving
//!   `..`, links and junctions; anything else is a 404, and the reason goes to the log.
//! - `Range: bytes=…` (one range) gets a 206 with that part (PDF viewers ask for parts), an impossible one a 416;
//!   several ranges get the whole file.
//! - An `ETag` (size and modification time); `If-None-Match` with it gets a 304.
//! - PHP's own headers stay (`Content-Type`, `Content-Disposition`, `Cache-Control`), its `Content-Length` and the
//!   hand-over header go.
//!
//! History:
//! - CREATED 2026-11-28 for `the plan` E4 (the user's "explore how we can serve static resources such as pdf"):
//!   the shell's half of noirapi's `send_file`, as nginx's `X-Accel-Redirect` is on the web.

use std::fs::File;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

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
}

/// Sends the file `response` names, if it names one; any other response comes back as it was. `Err` carries the
/// 404 to answer and why.
pub fn resolve(response: Response, request: &Request, roots: &[PathBuf]) -> Result<Response, (Response, Refused)> {
    let Some(named) = response.header(HEADER).map(PathBuf::from) else {
        return Ok(response);
    };
    let not_found = |why| (Response::text(404, "Not found"), why);
    let file = allowed(&named, roots).map_err(not_found)?;
    let Ok(meta) = file.metadata() else { return Err(not_found(Refused::Missing)) };
    let len = meta.len();
    let modified = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
    let etag = format!("\"{len:x}-{modified:x}\"");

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

    if request.header("If-None-Match").is_some_and(|tags| tags.split(',').any(|tag| tag.trim() == etag)) {
        return Ok(answer(304, headers, Vec::new()));
    }

    let head = request.method.eq_ignore_ascii_case("HEAD");
    match request.header("Range").map(|range| byte_range(range, len)) {
        Some(Some((start, end))) => {
            headers.push(("Content-Range".into(), format!("bytes {start}-{end}/{len}")));
            headers.push(("Content-Length".into(), (end - start + 1).to_string()));
            let body = if head { Vec::new() } else { read(&file, start, end - start + 1).map_err(not_found)? };
            Ok(answer(206, headers, body))
        }
        Some(None) if len > 0 && !is_multi(request) => {
            headers.push(("Content-Range".into(), format!("bytes */{len}")));
            Ok(answer(416, headers, Vec::new()))
        }
        _ => {
            headers.push(("Content-Length".into(), len.to_string()));
            let body = if head { Vec::new() } else { read(&file, 0, len).map_err(not_found)? };
            Ok(answer(response.status, headers, body))
        }
    }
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

fn read(file: &Path, start: u64, count: u64) -> Result<Vec<u8>, Refused> {
    let mut handle = File::open(file).map_err(|_| Refused::Missing)?;
    handle.seek(SeekFrom::Start(start)).map_err(|_| Refused::Missing)?;
    let mut body = Vec::with_capacity(usize::try_from(count).unwrap_or(0));
    handle.take(count).read_to_end(&mut body).map_err(|_| Refused::Missing)?;

    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;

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
