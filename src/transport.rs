//! Newline-delimited JSON-RPC transports.
//!
//! The [`Transport`] trait deliberately deals in whole lines so that framing is
//! enforced in one place: a line longer than [`MAX_MESSAGE_BYTES`] is rejected
//! while reading, before any JSON parser sees it.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::error::McpError;

/// Maximum size of a single JSON-RPC frame, in bytes.
///
/// The limit applies in both directions: outbound frames larger than this are
/// refused, and inbound reads stop at this bound (plus one byte to detect an
/// over-limit line).
pub const MAX_MESSAGE_BYTES: usize = 1_048_576;

/// Maximum number of argv entries accepted for a spawned server.
pub const MAX_ARGS: usize = 64;

/// Maximum byte length of a single argv entry.
pub const MAX_ARG_BYTES: usize = 4096;

/// A bidirectional line transport carrying JSON-RPC 2.0 frames.
///
/// Implementations must enforce [`MAX_MESSAGE_BYTES`] in both directions.
/// `recv_line` returns `Ok(None)` on a clean end of stream.
pub trait Transport {
    /// Send one frame (without trailing newline; the transport adds framing).
    ///
    /// # Errors
    ///
    /// Returns [`McpError::MessageTooLarge`] if the frame is over the limit, or
    /// [`McpError::Transport`] on I/O failure.
    fn send_line(&mut self, line: &str) -> Result<(), McpError>;

    /// Receive one frame, blocking until it is available or the peer closes.
    ///
    /// # Errors
    ///
    /// Returns [`McpError::MessageTooLarge`] if the peer sent an over-limit
    /// line, [`McpError::Transport`] on I/O failure, or [`McpError::Closed`] if
    /// the transport is already shut down.
    fn recv_line(&mut self) -> Result<Option<String>, McpError>;

    /// Receive one frame, giving up after `timeout`.
    ///
    /// # Errors
    ///
    /// As [`Transport::recv_line`], plus [`McpError::TransportTimeout`] when the
    /// deadline elapses.
    fn recv_line_timeout(&mut self, timeout: Duration) -> Result<Option<String>, McpError>;
}

/// Events sent from the reader thread to the transport owner.
enum ReadEvent {
    Line(String),
    Oversized,
    Eof,
    Failed(String),
}

/// A transport that spawns a child process and speaks newline-delimited
/// JSON-RPC over its stdin/stdout.
///
/// The program must be an absolute path: there is no `PATH` lookup and no
/// shell. Arguments are passed as an argv array, never interpolated into a
/// command string.
pub struct StdioTransport {
    child: Child,
    stdin: ChildStdin,
    events: Receiver<ReadEvent>,
    reader: Option<JoinHandle<()>>,
    closed: bool,
}

impl StdioTransport {
    /// Spawn `program` with `args` and wrap its stdin/stdout.
    ///
    /// # Errors
    ///
    /// Returns [`McpError::InvalidEndpoint`] when the program is empty, not
    /// absolute, or contains a NUL byte, when more than [`MAX_ARGS`] arguments
    /// are supplied, or when an argument is longer than [`MAX_ARG_BYTES`] or
    /// contains a NUL byte. Returns [`McpError::Transport`] if spawning fails.
    pub fn new(program: &Path, args: &[String]) -> Result<Self, McpError> {
        validate_endpoint(program, args)?;
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(McpError::transport)?;
        let stdin = child.stdin.take().ok_or(McpError::InvalidEndpoint {
            reason: "child stdin was not piped",
        })?;
        let stdout = child.stdout.take().ok_or(McpError::InvalidEndpoint {
            reason: "child stdout was not piped",
        })?;
        let (tx, events) = mpsc::channel();
        let reader = thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                match read_bounded_line(&mut reader) {
                    Ok(Some(line)) => {
                        if tx.send(ReadEvent::Line(line)).is_err() {
                            return;
                        }
                    }
                    Ok(None) => {
                        let _ = tx.send(ReadEvent::Eof);
                        return;
                    }
                    Err(LineError::Oversized) => {
                        let _ = tx.send(ReadEvent::Oversized);
                        return;
                    }
                    Err(LineError::Io(message)) => {
                        let _ = tx.send(ReadEvent::Failed(message));
                        return;
                    }
                }
            }
        });
        Ok(Self {
            child,
            stdin,
            events,
            reader: Some(reader),
            closed: false,
        })
    }

    /// The child process id, useful for diagnostics.
    #[must_use]
    pub fn pid(&self) -> u32 {
        self.child.id()
    }
}

impl std::fmt::Debug for StdioTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StdioTransport")
            .field("pid", &self.child.id())
            .field("closed", &self.closed)
            .finish()
    }
}

impl Transport for StdioTransport {
    fn send_line(&mut self, line: &str) -> Result<(), McpError> {
        if self.closed {
            return Err(McpError::Closed);
        }
        if line.len() > MAX_MESSAGE_BYTES {
            return Err(McpError::MessageTooLarge {
                limit: MAX_MESSAGE_BYTES,
            });
        }
        if line.contains('\n') {
            return Err(McpError::Protocol {
                reason: "outbound frame contains a newline",
            });
        }
        self.stdin
            .write_all(line.as_bytes())
            .and_then(|()| self.stdin.write_all(b"\n"))
            .and_then(|()| self.stdin.flush())
            .map_err(McpError::transport)
    }

    fn recv_line(&mut self) -> Result<Option<String>, McpError> {
        if self.closed {
            return Err(McpError::Closed);
        }
        match self.events.recv() {
            Ok(event) => self.apply_event(event),
            Err(_) => {
                self.closed = true;
                Err(McpError::Closed)
            }
        }
    }

    fn recv_line_timeout(&mut self, timeout: Duration) -> Result<Option<String>, McpError> {
        if self.closed {
            return Err(McpError::Closed);
        }
        match self.events.recv_timeout(timeout) {
            Ok(event) => self.apply_event(event),
            Err(RecvTimeoutError::Timeout) => Err(McpError::TransportTimeout),
            Err(RecvTimeoutError::Disconnected) => {
                self.closed = true;
                Err(McpError::Closed)
            }
        }
    }
}

impl StdioTransport {
    fn apply_event(&mut self, event: ReadEvent) -> Result<Option<String>, McpError> {
        match event {
            ReadEvent::Line(line) => Ok(Some(line)),
            ReadEvent::Oversized => {
                self.closed = true;
                Err(McpError::MessageTooLarge {
                    limit: MAX_MESSAGE_BYTES,
                })
            }
            ReadEvent::Eof => {
                self.closed = true;
                Ok(None)
            }
            ReadEvent::Failed(message) => {
                self.closed = true;
                Err(McpError::transport(message))
            }
        }
    }
}

impl Drop for StdioTransport {
    fn drop(&mut self) {
        // Best effort: terminate the child so no orphan server survives.
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(handle) = self.reader.take() {
            let _ = handle.join();
        }
    }
}

/// Why a bounded line read failed.
enum LineError {
    Oversized,
    Io(String),
}

/// Read one newline-terminated line, refusing to buffer more than
/// [`MAX_MESSAGE_BYTES`] bytes.
fn read_bounded_line<R: BufRead>(reader: &mut R) -> Result<Option<String>, LineError> {
    let mut buf: Vec<u8> = Vec::new();
    let limit = (MAX_MESSAGE_BYTES as u64) + 1;
    let read = reader
        .by_ref()
        .take(limit)
        .read_until(b'\n', &mut buf)
        .map_err(|error| LineError::Io(error.to_string()))?;
    if read == 0 {
        return Ok(None);
    }
    if buf.len() > MAX_MESSAGE_BYTES {
        return Err(LineError::Oversized);
    }
    while matches!(buf.last(), Some(b'\n') | Some(b'\r')) {
        buf.pop();
    }
    String::from_utf8(buf)
        .map(Some)
        .map_err(|_| LineError::Io("frame is not valid UTF-8".to_owned()))
}

/// Validate a program path and argv array before spawning.
///
/// # Errors
///
/// See [`StdioTransport::new`].
pub fn validate_endpoint(program: &Path, args: &[String]) -> Result<(), McpError> {
    if program.as_os_str().is_empty() {
        return Err(McpError::InvalidEndpoint {
            reason: "program must not be empty",
        });
    }
    if !program.is_absolute() {
        return Err(McpError::InvalidEndpoint {
            reason: "program must be an absolute path",
        });
    }
    if program.to_string_lossy().contains('\0') {
        return Err(McpError::InvalidEndpoint {
            reason: "program must not contain NUL",
        });
    }
    if args.len() > MAX_ARGS {
        return Err(McpError::InvalidEndpoint {
            reason: "too many arguments",
        });
    }
    for arg in args {
        if arg.len() > MAX_ARG_BYTES {
            return Err(McpError::InvalidEndpoint {
                reason: "argument exceeds the length limit",
            });
        }
        if arg.contains('\0') {
            return Err(McpError::InvalidEndpoint {
                reason: "argument must not contain NUL",
            });
        }
    }
    Ok(())
}

/// A scripted, in-memory transport for tests.
///
/// Inbound frames are popped from a queue in order; outbound frames are
/// recorded. When the queue is empty `recv_line` returns `Ok(None)` (clean end
/// of stream) unless `timeout_on_recv` is set, in which case it reports a
/// transport timeout so deadline handling can be tested without blocking.
#[derive(Debug, Default)]
pub struct MockTransport {
    inbound: VecDeque<Result<String, McpError>>,
    outbound: Vec<String>,
    timeout_on_recv: bool,
    closed: bool,
}

impl MockTransport {
    /// Create a transport that will yield `lines` on successive reads.
    #[must_use]
    pub fn new<I, S>(lines: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            inbound: lines.into_iter().map(|line| Ok(line.into())).collect(),
            ..Self::default()
        }
    }

    /// Queue a raw inbound frame.
    pub fn push_line(&mut self, line: impl Into<String>) {
        self.inbound.push_back(Ok(line.into()));
    }

    /// Queue an inbound error to be returned by the next read.
    pub fn push_error(&mut self, error: McpError) {
        self.inbound.push_back(Err(error));
    }

    /// Make every read report [`McpError::TransportTimeout`].
    pub fn set_timeout_on_recv(&mut self, enabled: bool) {
        self.timeout_on_recv = enabled;
    }

    /// Frames sent by the client, in order.
    #[must_use]
    pub fn outbound(&self) -> &[String] {
        &self.outbound
    }

    /// Parse the last outbound frame as a request, if any.
    ///
    /// # Errors
    ///
    /// Returns an error if nothing was sent or the frame is not a request.
    pub fn last_request(&self) -> Result<crate::jsonrpc::RequestFrame, McpError> {
        let line = self.outbound.last().ok_or(McpError::Closed)?;
        crate::jsonrpc::parse_request_frame(line)
    }

    /// Number of inbound frames still queued.
    #[must_use]
    pub fn queued(&self) -> usize {
        self.inbound.len()
    }
}

impl Transport for MockTransport {
    fn send_line(&mut self, line: &str) -> Result<(), McpError> {
        if self.closed {
            return Err(McpError::Closed);
        }
        if line.len() > MAX_MESSAGE_BYTES {
            return Err(McpError::MessageTooLarge {
                limit: MAX_MESSAGE_BYTES,
            });
        }
        self.outbound.push(line.to_owned());
        Ok(())
    }

    fn recv_line(&mut self) -> Result<Option<String>, McpError> {
        if self.closed {
            return Err(McpError::Closed);
        }
        if self.timeout_on_recv {
            return Err(McpError::TransportTimeout);
        }
        match self.inbound.pop_front() {
            Some(Ok(line)) => {
                if line.len() > MAX_MESSAGE_BYTES {
                    self.closed = true;
                    return Err(McpError::MessageTooLarge {
                        limit: MAX_MESSAGE_BYTES,
                    });
                }
                Ok(Some(line))
            }
            Some(Err(error)) => Err(error),
            None => {
                self.closed = true;
                Ok(None)
            }
        }
    }

    fn recv_line_timeout(&mut self, _timeout: Duration) -> Result<Option<String>, McpError> {
        // Scripted transports never block, so the deadline is not consulted.
        self.recv_line()
    }
}
