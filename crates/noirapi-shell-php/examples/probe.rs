//! The embedded PHP without a window: starts it the way the shell does and times requests. For checking a build on
//! Windows from WSL (`the plan` E1, E8):
//!
//! ```text
//! probe.exe <install dir> <data dir> <config> [--threads N] [--script FILE] [--setting k=v]... [--env K=V]...
//!           [--parallel N] [--post PATH FILE CONTENT-TYPE] [PATH]...
//! ```
//!
//! `<install dir>` is laid out as installed (`noirapi.dll`, `php\` with `php8ts.dll`, `php\ext\`, `app.phar`);
//! `--script` runs another PHP file instead of the archive (e.g. a check of extensions and OPcache). Every PATH is
//! requested twice (cold, warm), then the first one `--parallel` times at once. Cookies set by one answer go with the
//! next request. The probe does not check the installed files (the shell does, `integrity`).

// an example: a failed step is the report, and one long main() reads as the script it is
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stdout, clippy::too_many_lines)]

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use noirapi_shell_php::{DataDir, EmbedOptions, Php, Request, Response};

fn main() {
    let mut args = std::env::args().skip(1);
    let install = PathBuf::from(args.next().expect("install dir"));
    let data = DataDir::new(&PathBuf::from(args.next().expect("data dir")));
    let config = args.next().expect("config name");
    data.prepare("probe", &["storage"]).unwrap();

    let mut options = EmbedOptions::bundled(&install, data, &config);
    let mut paths = Vec::new();
    let mut posts = Vec::new();
    let mut parallel = 8;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--threads" => options.threads = args.next().unwrap().parse().unwrap(),
            "--script" => options.script = PathBuf::from(args.next().unwrap()),
            "--setting" => options.settings.push(args.next().unwrap()),
            "--env" => {
                let pair = args.next().unwrap();
                let (key, value) = pair.split_once('=').unwrap();
                options.env.push((key.to_string(), value.to_string()));
            }
            "--parallel" => parallel = args.next().unwrap().parse().unwrap(),
            "--post" => posts.push((args.next().unwrap(), args.next().unwrap(), args.next().unwrap())),
            _ => paths.push(arg),
        }
    }

    let started = Instant::now();
    let php = match Php::start(&options) {
        Ok(php) => php,
        Err(e) => {
            println!("START FAILED: {e}");
            std::process::exit(1);
        }
    };
    println!("started in {:.1} ms, {} thread(s)", ms(started), php.threads());

    let cookies = Arc::new(Mutex::new(Vec::<String>::new()));
    let send = |request: Request| -> (Response, f64) {
        let mut request = request;
        let jar = cookies.lock().unwrap().join("; ");
        if !jar.is_empty() {
            request.headers.push(("Cookie".to_string(), jar));
        }
        let at = Instant::now();
        let response = php.call(request);
        let took = ms(at);
        for (name, value) in &response.headers {
            if name.eq_ignore_ascii_case("Set-Cookie")
                && let Some(pair) = value.split(';').next()
            {
                let key = pair.split('=').next().unwrap_or_default().to_string();
                let mut jar = cookies.lock().unwrap();
                jar.retain(|c| !c.starts_with(&format!("{key}=")));
                jar.push(pair.to_string());
            }
        }
        (response, took)
    };

    for path in &paths {
        for round in ["cold", "warm"] {
            let (response, took) = send(Request::get(path));
            println!(
                "{round:4} {} {path} -> {} bytes, {took:.1} ms, peak {:.1} MB, type {}",
                response.status,
                response.body.len(),
                mb(response.peak_memory),
                response.header("Content-Type").unwrap_or("-"),
            );
            if round == "warm" && path.starts_with("/probe") {
                println!("{}", String::from_utf8_lossy(&response.body));
            }
        }
    }

    for (path, file, content_type) in &posts {
        let bytes = std::fs::read(file).unwrap();
        let boundary = "----probe-boundary";
        let name = PathBuf::from(file).file_name().unwrap().to_string_lossy().into_owned();
        let mut body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"pdf\"; filename=\"{name}\"\r\nContent-Type: {content_type}\r\n\r\n"
        )
        .into_bytes();
        body.extend_from_slice(&bytes);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        let request = Request {
            method: "POST".to_string(),
            uri: path.clone(),
            headers: vec![("Content-Type".to_string(), format!("multipart/form-data; boundary={boundary}"))],
            body,
        };
        let (response, took) = send(request);
        println!(
            "POST {path} ({:.1} MB) -> {} in {took:.1} ms: {}",
            mb(bytes.len()),
            response.status,
            String::from_utf8_lossy(&response.body).chars().take(300).collect::<String>()
        );
    }

    if let Some(path) = paths.first() {
        let php = &php;
        let at = Instant::now();
        let times: Vec<f64> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..parallel)
                .map(|_| {
                    scope.spawn(move || {
                        let at = Instant::now();
                        let response = php.call(Request::get(path));
                        assert!(response.status < 500, "{}", response.status);
                        ms(at)
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        let slowest = times.iter().copied().fold(0.0, f64::max);
        println!("{parallel} x {path} at once: {:.1} ms wall, slowest {slowest:.1} ms", ms(at));
    }

    let at = Instant::now();
    drop(php);
    println!("stopped in {:.1} ms", ms(at));
}

fn ms(at: Instant) -> f64 {
    at.elapsed().as_secs_f64() * 1000.0
}

#[allow(clippy::cast_precision_loss)]
fn mb(bytes: usize) -> f64 {
    bytes as f64 / 1_048_576.0
}
