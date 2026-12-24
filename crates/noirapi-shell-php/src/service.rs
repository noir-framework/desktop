//! Services: an app's own long-running threads (e.g. a connector to another program on the PC) that run requests in
//! the app's PHP while the app runs. The shell starts each one once PHP is up ([`Services::spawn`]) and stops them all
//! on exit ([`Services::stop`]) before it stops PHP.
//!
//! - **Only a service can say it is the shell.** Its requests carry [`SHELL_HEADER`] with a token made at each launch,
//!   which PHP also gets as [`TOKEN_ENV`] (`getenv()`, never the process environment), so the app accepts its internal
//!   routes only with a match (`hash_equals`), and never with an empty token of its own, which it has on a web server. [`crate::Php::submit`] takes that header out of every other request (the
//!   window's), under any spelling PHP would read as the same `$_SERVER` key.
//! - **Quiet when all is well**: a service's request goes to `php.log` only when it fails (status 400 and up), as a
//!   service may poll PHP every few seconds.
//! - **Stopping**: [`Service::wait`] returns as soon as the app is stopping; [`Service::call`] then answers 503 at
//!   once. The shell waits a moment for the threads to return, then stops PHP whatever they do.
//! - **A panic** ends only that thread and is logged, in builds that unwind. The shell's release builds abort on a
//!   panic (`panic = "abort"`), so a service must not panic: it returns errors instead.
//!
//! History:
//! - CREATED 2026-11-29: for an app's built-in connector to a desktop program, which polls its PHP while the app runs.
//! - CHANGES 2026-12-23: the shell sees PHP's answers to services too ([`Services::new`]'s `answered`): notifications.

use std::sync::{Arc, Condvar, Mutex, PoisonError, Weak};
use std::thread;
use std::time::{Duration, Instant};

use crate::embed::{Php, Request, Response, note};

/// The request header that carries the launch token from a service to PHP (`$_SERVER['HTTP_X_NOIRAPI_SHELL']`).
pub const SHELL_HEADER: &str = "X-Noirapi-Shell";

/// What `getenv()` answers with the launch token in PHP.
pub const TOKEN_ENV: &str = "NOIRAPI_SHELL_TOKEN";

/// Whether PHP would read header `name` as [`SHELL_HEADER`]: the same letters, `-` or `_`, any case.
#[must_use]
pub fn is_shell_header(name: &str) -> bool {
    name.len() == SHELL_HEADER.len()
        && name.bytes().zip(SHELL_HEADER.bytes()).all(|(a, b)| {
            let a = if a == b'_' { b'-' } else { a };
            a.eq_ignore_ascii_case(&b)
        })
}

/// Sees PHP's answer to a service's request before the service does: what PHP asks of the shell in its headers.
type Answered = Box<dyn Fn(&mut Response) + Send + Sync>;

/// What the services share with the shell.
struct Shared {
    php: Weak<Php>,
    token: String,
    /// what the shell does with PHP's answer before the service gets it
    answered: Answered,
    /// stopping, and how many service threads still run
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    stopping: bool,
    running: usize,
}

impl Shared {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The running services of this launch.
pub struct Services {
    shared: Arc<Shared>,
}

impl std::fmt::Debug for Services {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = self.shared.state();
        f.debug_struct("Services").field("running", &state.running).field("stopping", &state.stopping).finish()
    }
}

impl Services {
    /// Services for `php`; `token` is the one PHP got as [`TOKEN_ENV`]. They do not keep PHP running: once the shell
    /// lets it go, [`Service::call`] answers 503. `answered` gets each of PHP's answers first, for the headers that ask
    /// something of the shell, on the service's thread.
    #[must_use]
    pub fn new(php: &Arc<Php>, token: &str, answered: impl Fn(&mut Response) + Send + Sync + 'static) -> Self {
        Self {
            shared: Arc::new(Shared {
                php: Arc::downgrade(php),
                token: token.to_string(),
                answered: Box::new(answered),
                state: Mutex::new(State::default()),
                changed: Condvar::new(),
            }),
        }
    }

    /// Runs `service` on a thread of its own (`service-<name>`). After [`Services::stop`] it is not started.
    pub fn spawn(&self, name: &str, service: impl FnOnce(Service) + Send + 'static) {
        {
            let mut state = self.shared.state();
            if state.stopping {
                return;
            }
            state.running += 1;
        }
        let handle = Service { shared: Arc::clone(&self.shared), name: name.to_string() };
        let ended = Ended { shared: Arc::clone(&self.shared), name: name.to_string() };
        let started = thread::Builder::new().name(format!("service-{name}")).spawn(move || {
            let _ended = ended;
            service(handle);
        });
        if let Err(e) = started {
            note(&format!("service {name}: could not start ({e})"));
        }
    }

    /// Tells every service to stop and waits up to `timeout` for their threads to return. Whether they all did.
    pub fn stop(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut state = self.shared.state();
        state.stopping = true;
        self.shared.changed.notify_all();
        while state.running > 0 {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                note(&format!("services: {} still running at exit", state.running));
                return false;
            }
            state = self.shared.changed.wait_timeout(state, left).unwrap_or_else(PoisonError::into_inner).0;
        }

        true
    }
}

/// Counts a service thread out when it ends, also by a panic (which it logs).
struct Ended {
    shared: Arc<Shared>,
    name: String,
}

impl Drop for Ended {
    fn drop(&mut self) {
        if thread::panicking() {
            note(&format!("service {}: panicked", self.name));
        }
        let mut state = self.shared.state();
        state.running = state.running.saturating_sub(1);
        self.shared.changed.notify_all();
    }
}

/// What a service gets: requests into the app's PHP, and the app's stop.
#[derive(Clone)]
pub struct Service {
    shared: Arc<Shared>,
    name: String,
}

impl std::fmt::Debug for Service {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Service").field("name", &self.name).finish_non_exhaustive()
    }
}

impl Service {
    /// The name it was started with.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Runs `request` in the app's PHP with [`SHELL_HEADER`] and waits for the answer: 503 once the app is stopping.
    /// Logged to `php.log` only when it fails (400 and up).
    #[must_use]
    pub fn call(&self, mut request: Request) -> Response {
        let stopping = || Response::text(503, "The app is stopping.");
        if self.stopping() {
            return stopping();
        }
        let Some(php) = self.shared.php.upgrade() else {
            return stopping();
        };
        request.headers.retain(|(name, _)| !is_shell_header(name));
        request.headers.push((SHELL_HEADER.to_string(), self.shared.token.clone()));

        let mut response = php.call_from_shell(request);
        // PHP is not kept while the shell looks at the answer: it may be stopping
        drop(php);
        (self.shared.answered)(&mut response);

        response
    }

    /// Sleeps up to `timeout`; true as soon as the app is stopping (at once if it already is).
    #[must_use]
    pub fn wait(&self, timeout: Duration) -> bool {
        let state = self.shared.state();
        let (state, _) = self
            .shared
            .changed
            .wait_timeout_while(state, timeout, |state| !state.stopping)
            .unwrap_or_else(PoisonError::into_inner);

        state.stopping
    }

    /// Whether the app is stopping.
    #[must_use]
    pub fn stopping(&self) -> bool {
        self.shared.state().stopping
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shell_header_is_known_under_every_spelling_php_reads_alike() {
        for name in ["X-Noirapi-Shell", "x-noirapi-shell", "X_NOIRAPI_SHELL", "x-noirapi_shell"] {
            assert!(is_shell_header(name), "{name}");
        }
        for name in ["X-Noirapi-Shells", "X-Noirapi", "Noirapi-Shell", "X-Noirapi.Shell", ""] {
            assert!(!is_shell_header(name), "{name}");
        }
    }
}
