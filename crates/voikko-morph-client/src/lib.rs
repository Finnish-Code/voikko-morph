//! Client for [`voikko-morph`](https://github.com/Finnish-Code/voikko-morph), a program that does
//! Finnish morphological analysis with libvoikko and answers over a line-based JSON protocol on
//! stdin/stdout.
//!
//! This crate is MIT licensed and has no native dependencies. It never links libvoikko: it starts
//! the separate `voikko-morph` program (GPL-2.0-or-later, because the voikko-fi dictionary it
//! loads is GPL) as a child process and talks to it over the [`protocol`].
//!
//! # Example
//!
//! ```no_run
//! use voikko_morph_client::{protocol::feature, Analyzer};
//!
//! fn main() -> Result<(), voikko_morph_client::Error> {
//!     let mut analyzer = Analyzer::builder()
//!         .env_var("MY_APP_VOIKKO_MORPH") // a path to the program, or `off`
//!         .require_features([feature::WORDBASES])
//!         .spawn()?;
//!     let readings = analyzer.analyze(&["kissat", "puussa"])?;
//!     for reading in &readings[0] {
//!         println!("{} {}", reading.baseform, reading.case); // kissa nimento
//!     }
//!     Ok(())
//! }
//! ```
//!
//! # Finding the program
//!
//! [`Builder::locate`] looks, in this order, at:
//!
//! 1. the environment variable named with [`Builder::env_var`], when it is set and not empty: its
//!    value is the program's path, or `off` to turn the analyzer off ([`Error::Off`]). The user's
//!    setting comes first, so it can override what the application chose;
//! 2. the path given with [`Builder::program`];
//! 3. `voikko-morph` ([`PROGRAM`]) on `PATH`.
//!
//! # Errors from the program
//!
//! The program's stderr is read in the background. When a session fails ([`Error::Failed`]), the
//! error carries the last lines the program wrote there, such as why it could not open its
//! dictionary.
//!
//! # Sessions
//!
//! An [`Analyzer`] is one running program, started once and reused for any number of
//! [`Analyzer::analyze`] calls. Dropping it closes the program's stdin, which ends the program; one
//! that does not exit promptly is killed.

#![warn(missing_docs)]

pub mod protocol;

pub use protocol::{bases_from_wordbases, Reading, Ready, MAX_BATCH};

use protocol::{Reply, Request, PROTOCOL, VERSION};
use serde::Serialize;
use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The program's file name, looked up on `PATH`.
pub const PROGRAM: &str = "voikko-morph";

/// The default for [`Builder::handshake_timeout`].
pub const DEFAULT_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// The default for [`Builder::reply_timeout`].
pub const DEFAULT_REPLY_TIMEOUT: Duration = Duration::from_secs(120);

/// How long [`Drop`] waits for the program to exit after closing its stdin before killing it.
const EXIT_GRACE: Duration = Duration::from_millis(500);

/// How many of the program's last stderr lines an [`Error::Failed`] keeps, and how long each may be
/// (in bytes; a longer line is cut).
const STDERR_LINES: usize = 20;
const STDERR_LINE_MAX: usize = 1000;

/// Why the analyzer is unavailable or a request failed.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// The environment variable given with [`Builder::env_var`] is `off`.
    Off {
        /// The variable's name.
        var: OsString,
    },
    /// The program was not found.
    NotFound {
        /// The path that does not exist (given with [`Builder::program`] or in the environment
        /// variable), or `None` when `voikko-morph` is not on `PATH`.
        path: Option<PathBuf>,
    },
    /// The program runs but is too old: its `ready` lacks a feature required with
    /// [`Builder::require_features`].
    TooOld {
        /// The program.
        path: PathBuf,
        /// The required features it does not list.
        missing: Vec<String>,
    },
    /// The program refused a request with an `error` reply. During the handshake this means, for
    /// example, that it has no dictionary for the language ([`protocol::code::UNSUPPORTED_LANG`]);
    /// the session is then gone. After the handshake the session stays usable.
    Rejected {
        /// The request's id, when the program reported one.
        id: Option<u64>,
        /// One of [`protocol::code`].
        code: String,
        /// The program's explanation.
        message: String,
    },
    /// The program would not start, answered wrongly, timed out or exited. The session cannot be
    /// used any more; start a new one.
    Failed {
        /// The program.
        path: PathBuf,
        /// What went wrong.
        reason: String,
        /// The last lines (at most 20) the program wrote to stderr, oldest first; empty when it
        /// wrote nothing.
        stderr: Vec<String>,
    },
}

impl Error {
    /// Whether the error means that no analyzer is available ([`Error::Off`], [`Error::NotFound`]
    /// or [`Error::TooOld`]), as opposed to one that broke. A caller that can do without
    /// morphology may treat these as "feature off".
    pub fn is_unavailable(&self) -> bool {
        matches!(self, Error::Off { .. } | Error::NotFound { .. } | Error::TooOld { .. })
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Off { var } => write!(f, "{PROGRAM} is turned off ({}=off)", var.to_string_lossy()),
            Error::NotFound { path: Some(p) } => write!(f, "{PROGRAM} not found: {} does not exist", p.display()),
            Error::NotFound { path: None } => write!(f, "{PROGRAM} not found on PATH"),
            Error::TooOld { path, missing } => write!(f, "{} is too old: it lacks the feature(s) {}; update {PROGRAM}", path.display(), missing.join(", ")),
            Error::Rejected { id: Some(id), code, message } => write!(f, "{PROGRAM} refused request {id}: {code}: {message}"),
            Error::Rejected { id: None, code, message } => write!(f, "{PROGRAM} refused the request: {code}: {message}"),
            Error::Failed { path, reason, stderr } => {
                write!(f, "{} failed: {reason}", path.display())?;
                if !stderr.is_empty() {
                    write!(f, "; it said: {}", stderr.join(" | "))?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for Error {}

/// Finds, starts and configures an [`Analyzer`]. Made with [`Analyzer::builder`] or
/// [`Builder::new`].
#[derive(Debug, Clone)]
pub struct Builder {
    program: Option<PathBuf>,
    env_var: Option<OsString>,
    lang: String,
    required: Vec<String>,
    handshake_timeout: Option<Duration>,
    reply_timeout: Option<Duration>,
}

impl Default for Builder {
    fn default() -> Self {
        Builder { program: None, env_var: None, lang: "fi".to_string(), required: Vec::new(), handshake_timeout: Some(DEFAULT_HANDSHAKE_TIMEOUT), reply_timeout: Some(DEFAULT_REPLY_TIMEOUT) }
    }
}

impl Builder {
    /// A builder for language `fi`, no required features, the program found on `PATH`, and the
    /// default timeouts.
    pub fn new() -> Self {
        Self::default()
    }

    /// Use the program at `path` instead of looking on `PATH`. The environment variable given with
    /// [`Builder::env_var`], when set, still overrides it.
    pub fn program(mut self, path: impl Into<PathBuf>) -> Self {
        self.program = Some(path.into());
        self
    }

    /// Read the program's path from the environment variable `name`. It overrides
    /// [`Builder::program`] and `PATH`. An empty or unset variable is ignored; the value `off`
    /// turns the analyzer off ([`Error::Off`]).
    pub fn env_var(mut self, name: impl Into<OsString>) -> Self {
        self.env_var = Some(name.into());
        self
    }

    /// The language to analyze (default `fi`). The program must have a dictionary for it.
    pub fn lang(mut self, lang: impl Into<String>) -> Self {
        self.lang = lang.into();
        self
    }

    /// Require these optional features (see [`protocol::feature`]); a program whose `ready` does
    /// not list them all is [`Error::TooOld`]. Adds to earlier calls.
    pub fn require_features<I>(mut self, features: I) -> Self
    where
        I: IntoIterator,
        I::Item: Into<String>,
    {
        self.required.extend(features.into_iter().map(Into::into));
        self
    }

    /// How long to wait for `ready` (default [`DEFAULT_HANDSHAKE_TIMEOUT`]); `None` waits for
    /// ever.
    pub fn handshake_timeout(mut self, timeout: Option<Duration>) -> Self {
        self.handshake_timeout = timeout;
        self
    }

    /// How long to wait for each batch's reply (default [`DEFAULT_REPLY_TIMEOUT`]); `None` waits
    /// for ever.
    pub fn reply_timeout(mut self, timeout: Option<Duration>) -> Self {
        self.reply_timeout = timeout;
        self
    }

    /// Where the program is (see the [crate docs](crate#finding-the-program)), without starting it.
    pub fn locate(&self) -> Result<PathBuf, Error> {
        self.locate_with(|name| std::env::var_os(name))
    }

    fn locate_with(&self, var: impl Fn(&OsStr) -> Option<OsString>) -> Result<PathBuf, Error> {
        let existing = |p: PathBuf| if p.is_file() { Ok(p) } else { Err(Error::NotFound { path: Some(p) }) };
        if let Some(name) = &self.env_var {
            if let Some(value) = var(name).filter(|v| !v.is_empty()) {
                if value == "off" {
                    return Err(Error::Off { var: name.clone() });
                }
                return existing(PathBuf::from(value));
            }
        }
        if let Some(p) = &self.program {
            return existing(p.clone());
        }
        let file = format!("{PROGRAM}{}", std::env::consts::EXE_SUFFIX);
        var(OsStr::new("PATH")).and_then(|path| std::env::split_paths(&path).map(|d| d.join(&file)).find(|p| p.is_file())).ok_or(Error::NotFound { path: None })
    }

    /// Finds the program, starts it and does the handshake.
    pub fn spawn(&self) -> Result<Analyzer, Error> {
        let path = self.locate()?;
        self.spawn_path(path)
    }

    fn spawn_path(&self, path: PathBuf) -> Result<Analyzer, Error> {
        let mut child = match Command::new(&path).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn() {
            Ok(child) => child,
            Err(e) => return Err(Error::Failed { path, reason: format!("cannot start: {e}"), stderr: Vec::new() }),
        };
        let stderr = StderrTail::follow(child.stderr.take().expect("stderr is piped"));
        let stdout = child.stdout.take().expect("stdout is piped");
        let (tx, lines) = mpsc::channel();
        // A reader thread, so that a reply can be waited for with a timeout. It ends when the
        // program closes stdout.
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let stdin = child.stdin.take();
        let mut a = Analyzer { child, stdin, lines, stderr, path, ready: Ready::default(), next_id: 1, reply_timeout: self.reply_timeout, broken: false };
        a.send(&Request::Hello { protocol: PROTOCOL.to_string(), version: VERSION, lang: self.lang.clone() })?;
        match a.recv(self.handshake_timeout)? {
            Reply::Ready(ready) if ready.protocol == PROTOCOL && ready.version == VERSION => {
                let missing: Vec<String> = self.required.iter().filter(|f| !ready.has_feature(f)).cloned().collect();
                if !missing.is_empty() {
                    return Err(Error::TooOld { path: a.path.clone(), missing });
                }
                a.ready = ready;
                Ok(a)
            }
            Reply::Ready(ready) => Err(a.fail(format!("speaks {}/{}, not {PROTOCOL}/{VERSION}", ready.protocol, ready.version))),
            Reply::Error { id, code, message } => Err(Error::Rejected { id, code, message }),
            Reply::Readings { .. } => Err(a.fail("answered hello with readings".to_string())),
        }
    }
}

/// A running `voikko-morph` session for one language. Reuse it for many calls; dropping it ends
/// the program.
#[derive(Debug)]
pub struct Analyzer {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<String>,
    stderr: StderrTail,
    path: PathBuf,
    ready: Ready,
    next_id: u64,
    reply_timeout: Option<Duration>,
    /// Set after a [`Error::Failed`]: requests and replies may be out of step.
    broken: bool,
}

/// An `analyze` request that borrows the words.
#[derive(Serialize)]
#[serde(tag = "type", rename = "analyze")]
struct AnalyzeRef<'a> {
    id: u64,
    words: Vec<&'a str>,
}

impl Analyzer {
    /// A [`Builder`] with the defaults.
    pub fn builder() -> Builder {
        Builder::new()
    }

    /// The program's `ready` reply: its version, the analyzer's version and the features.
    pub fn ready(&self) -> &Ready {
        &self.ready
    }

    /// The program that runs.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The readings of each word, in order; an empty list for a word the analyzer does not know.
    /// Words go as written (case and accents included). Any number of words is fine: they are
    /// sent in batches of at most [`MAX_BATCH`].
    ///
    /// An [`Error::Rejected`] leaves the session usable; after an [`Error::Failed`] every later
    /// call fails too.
    pub fn analyze<S: AsRef<str>>(&mut self, words: &[S]) -> Result<Vec<Vec<Reading>>, Error> {
        if self.broken {
            return Err(self.fail("an earlier request failed; start a new session".to_string()));
        }
        let mut out = Vec::with_capacity(words.len());
        for batch in words.chunks(MAX_BATCH) {
            let id = self.next_id;
            self.next_id = self.next_id.wrapping_add(1);
            self.send(&AnalyzeRef { id, words: batch.iter().map(AsRef::as_ref).collect() })?;
            match self.recv(self.reply_timeout)? {
                Reply::Readings { id: got, words } if got == id && words.len() == batch.len() => out.extend(words),
                Reply::Readings { id: got, words } => return Err(self.fail(format!("reply {got} with {} words to request {id} with {}", words.len(), batch.len()))),
                Reply::Error { id: got, code, message } if got.is_none_or(|got| got == id) => return Err(Error::Rejected { id: got, code, message }),
                Reply::Error { id: got, code, .. } => return Err(self.fail(format!("error {code} for request {got:?} while waiting for {id}"))),
                Reply::Ready(_) => return Err(self.fail("unexpected ready".to_string())),
            }
        }
        Ok(out)
    }

    /// Marks the session broken and returns [`Error::Failed`] with the program's last stderr
    /// lines. When the program has exited, waits briefly for the rest of its stderr.
    fn fail(&mut self, reason: String) -> Error {
        self.broken = true;
        let exited = matches!(self.child.try_wait(), Ok(Some(_)));
        Error::Failed { path: self.path.clone(), reason, stderr: self.stderr.lines(exited) }
    }

    fn send(&mut self, message: &impl Serialize) -> Result<(), Error> {
        let mut line = serde_json::to_vec(message).map_err(|e| self.fail(format!("cannot encode a request: {e}")))?;
        line.push(b'\n');
        let written = match self.stdin.as_mut() {
            Some(stdin) => stdin.write_all(&line).and_then(|()| stdin.flush()),
            None => Err(std::io::ErrorKind::BrokenPipe.into()),
        };
        written.map_err(|e| {
            let reason = format!("cannot write a request: {e}{}", self.exit_note());
            self.fail(reason)
        })
    }

    fn recv(&mut self, timeout: Option<Duration>) -> Result<Reply, Error> {
        let line = match timeout {
            Some(t) => self.lines.recv_timeout(t),
            None => self.lines.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match line {
            Ok(line) => serde_json::from_str(&line).map_err(|e| self.fail(format!("bad reply ({e}): {line}"))),
            Err(RecvTimeoutError::Timeout) => Err(self.fail(format!("no reply in {:?}", timeout.unwrap_or_default()))),
            Err(RecvTimeoutError::Disconnected) => {
                let reason = format!("the program closed its output{}", self.exit_note());
                Err(self.fail(reason))
            }
        }
    }

    /// `" (exit status …)"` once the program has exited, waiting briefly for it.
    fn exit_note(&mut self) -> String {
        let until = Instant::now() + Duration::from_millis(200);
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => return format!(" ({status})"),
                Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(10)),
                _ => return String::new(),
            }
        }
    }
}

/// The last lines of the program's stderr, collected by a background thread.
#[derive(Debug, Default)]
struct StderrTail {
    shared: Arc<Mutex<(VecDeque<String>, bool)>>,
}

impl StderrTail {
    /// Starts a thread that keeps the last [`STDERR_LINES`] lines of `stderr` until it closes.
    /// Reading it also keeps a chatty program from blocking on a full pipe.
    fn follow(stderr: impl std::io::Read + Send + 'static) -> StderrTail {
        let tail = StderrTail::default();
        let shared = Arc::clone(&tail.shared);
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stderr);
            let mut buf = Vec::new();
            loop {
                buf.clear();
                match reader.read_until(b'\n', &mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                let mut line = String::from_utf8_lossy(&buf).trim_end().to_string();
                if line.is_empty() {
                    continue;
                }
                if line.len() > STDERR_LINE_MAX {
                    let mut cut = STDERR_LINE_MAX;
                    while !line.is_char_boundary(cut) {
                        cut -= 1;
                    }
                    line.truncate(cut);
                    line.push('…');
                }
                let mut s = shared.lock().unwrap_or_else(|e| e.into_inner());
                if s.0.len() == STDERR_LINES {
                    s.0.pop_front();
                }
                s.0.push_back(line);
            }
            shared.lock().unwrap_or_else(|e| e.into_inner()).1 = true;
        });
        tail
    }

    /// The lines so far. With `wait`, first gives the thread a moment to reach the end of the
    /// stream (the program has exited, so the end is near).
    fn lines(&self, wait: bool) -> Vec<String> {
        let until = Instant::now() + Duration::from_millis(200);
        loop {
            let s = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            if s.1 || !wait || Instant::now() >= until {
                return s.0.iter().cloned().collect();
            }
            drop(s);
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for Analyzer {
    fn drop(&mut self) {
        // Closing stdin ends the program; kill it if it does not go.
        self.stdin.take();
        let until = Instant::now() + EXIT_GRACE;
        while Instant::now() < until {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(all(test, unix))]
mod tests;
