//! Unsafe-free IPC transport for process mode.
//!
//! Uses Unix domain sockets on Unix (placed in a private `0700` directory with
//! a path kept under the 104-byte macOS `sun_path` limit, falling back to
//! `/tmp`) and loopback TCP (`127.0.0.1:0`, `TCP_NODELAY`) on Windows. Both
//! transports share the same framing, deadline-aware reader, and disconnect
//! classification, and both are unit-tested here.

use std::collections::hash_map::RandomState;
use std::fmt::Write as _;
use std::fs;
use std::hash::BuildHasher as _;
use std::io::{self, ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
#[cfg(unix)]
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Upper bound on a single IPC line (64 MiB), guarding against runaway frames
/// from a corrupted worker.
const MAX_LINE_BYTES: usize = 64 * 1024 * 1024;

/// Maximum wait slice when also watching a cancellation flag so unwind
/// teardown interrupts blocked reads promptly without busy-waiting.
const CANCEL_SLICE: Duration = Duration::from_millis(100);

/// Minimum `SO_RCVTIMEO` slice passed to the OS so sub-millisecond remainders
/// never truncate to zero (which is either `InvalidInput` or infinite wait).
const MIN_READ_TIMEOUT: Duration = Duration::from_millis(1);

/// Maximum `SO_RCVTIMEO` slice passed to the OS so `timeval` never overflows.
const MAX_READ_TIMEOUT: Duration = Duration::from_secs(3600);

/// Monotonic counter mixed into auth tokens and socket directory names so
/// rapid spawns never collide.
static TOKEN_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Generate a fresh 128-bit lowercase hexadecimal token (32 characters) for
/// authenticating a worker connection. Never touches draw [`crate::Rng`].
pub(crate) fn auth_token() -> String {
    let count = TOKEN_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = u64::from(std::process::id());
    let a = RandomState::new().hash_one((pid, count, 0u8));
    let b = RandomState::new().hash_one((pid, count, 1u8));
    format!("{a:016x}{b:016x}")
}

/// Generate a fresh 8-character lowercase hexadecimal suffix for short temp
/// directory names.
pub(crate) fn short_hex() -> String {
    let count = TOKEN_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = u64::from(std::process::id());
    #[allow(clippy::cast_possible_truncation)]
    let value = RandomState::new().hash_one((pid, count, 2u8)) as u32;
    format!("{value:08x}")
}

/// Encode an arbitrary OS [`Path`] into lowercase ASCII hex so it travels
/// losslessly on a single IPC line or CLI argument regardless of spaces,
/// newlines, or non-UTF-8 bytes.
pub(crate) fn encode_path(path: &Path) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt as _;
        encode_bytes_hex(path.as_os_str().as_bytes())
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt as _;
        let mut out = String::new();
        for unit in path.as_os_str().encode_wide() {
            let _ = write!(out, "{unit:04x}");
        }
        out
    }
    #[cfg(not(any(unix, windows)))]
    {
        encode_bytes_hex(path.to_string_lossy().as_bytes())
    }
}

/// Decode an OS [`PathBuf`] encoded by [`encode_path`].
pub(crate) fn decode_path(hex: &str) -> Result<PathBuf, String> {
    #[cfg(unix)]
    {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt as _;
        let bytes = decode_bytes_hex(hex)?;
        Ok(PathBuf::from(OsString::from_vec(bytes)))
    }
    #[cfg(windows)]
    {
        use std::ffi::OsString;
        use std::os::windows::ffi::OsStringExt as _;
        if !hex.len().is_multiple_of(4) {
            return Err("invalid hex-encoded Windows path length".to_string());
        }
        let mut units = Vec::with_capacity(hex.len() / 4);
        for &[b0, b1, b2, b3] in hex.as_bytes().as_chunks::<4>().0 {
            let unit = (u16::from(hex_nibble(b0)?) << 12)
                | (u16::from(hex_nibble(b1)?) << 8)
                | (u16::from(hex_nibble(b2)?) << 4)
                | u16::from(hex_nibble(b3)?);
            units.push(unit);
        }
        Ok(PathBuf::from(OsString::from_wide(&units)))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let bytes = decode_bytes_hex(hex)?;
        let text = String::from_utf8(bytes)
            .map_err(|_| "invalid UTF-8 path".to_string())?;
        Ok(PathBuf::from(text))
    }
}

#[cfg(not(windows))]
fn encode_bytes_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

#[cfg(not(windows))]
fn decode_bytes_hex(hex: &str) -> Result<Vec<u8>, String> {
    if !hex.len().is_multiple_of(2) {
        return Err("odd hex length".to_string());
    }
    let mut out = Vec::with_capacity(hex.len() / 2);
    for &[hi_b, lo_b] in hex.as_bytes().as_chunks::<2>().0 {
        let hi = hex_nibble(hi_b)?;
        let lo = hex_nibble(lo_b)?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

fn hex_nibble(byte: u8) -> Result<u8, String> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err("invalid hex digit".to_string()),
    }
}

/// Bidirectional IPC stream between supervisor and worker.
pub(crate) enum Stream {
    #[cfg(unix)]
    Unix(UnixStream),
    Tcp(TcpStream),
}

impl Stream {
    /// Connect to a listener address produced by [`Listener::addr`].
    pub(crate) fn connect(addr: &str) -> io::Result<Stream> {
        #[cfg(unix)]
        if let Some(hex_path) = addr.strip_prefix("unix:") {
            let path = decode_path(hex_path)
                .map_err(|msg| io::Error::new(ErrorKind::InvalidInput, msg))?;
            return Ok(Stream::Unix(UnixStream::connect(path)?));
        }
        if let Some(socket_addr) = addr.strip_prefix("tcp:") {
            let stream = TcpStream::connect(socket_addr)?;
            stream.set_nodelay(true)?;
            return Ok(Stream::Tcp(stream));
        }
        Err(io::Error::new(
            ErrorKind::InvalidInput,
            format!("unrecognized worker address '{addr}'"),
        ))
    }

    pub(crate) fn set_read_timeout(
        &self,
        timeout: Option<Duration>,
    ) -> io::Result<()> {
        match self {
            #[cfg(unix)]
            Stream::Unix(s) => s.set_read_timeout(timeout),
            Stream::Tcp(s) => s.set_read_timeout(timeout),
        }
    }

    /// Write all bytes to the underlying unbuffered stream.
    pub(crate) fn send_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.write_all(bytes)
    }
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            #[cfg(unix)]
            Stream::Unix(s) => s.read(buf),
            Stream::Tcp(s) => s.read(buf),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            #[cfg(unix)]
            Stream::Unix(s) => s.write(buf),
            Stream::Tcp(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            #[cfg(unix)]
            Stream::Unix(s) => s.flush(),
            Stream::Tcp(s) => s.flush(),
        }
    }
}

enum ListenerKind {
    #[cfg(unix)]
    Unix {
        listener: UnixListener,
        dir: PathBuf,
        socket: PathBuf,
    },
    #[cfg_attr(unix, allow(dead_code))]
    Tcp(TcpListener),
}

/// Non-blocking IPC listener owned by a supervisor thread; cleans up its
/// Unix socket directory on drop.
pub(crate) struct Listener {
    kind: ListenerKind,
    addr: String,
    /// Scratch directory for worker stdout/stderr capture files (removed on
    /// drop). On Unix this is the same private directory holding `s.sock`.
    scratch_dir: PathBuf,
    owns_scratch_dir: bool,
}

impl Listener {
    /// Bind the platform default transport (Unix domain socket on Unix,
    /// loopback TCP on Windows).
    pub(crate) fn bind() -> io::Result<Listener> {
        #[cfg(unix)]
        {
            Listener::bind_unix()
        }
        #[cfg(not(unix))]
        {
            Listener::bind_tcp()
        }
    }

    /// Bind a Unix domain socket under a short private `0700` directory,
    /// falling back to `/tmp` when `std::env::temp_dir()` would exceed the
    /// 104-byte macOS `sun_path` limit.
    #[cfg(unix)]
    pub(crate) fn bind_unix() -> io::Result<Listener> {
        let dir = create_short_socket_dir()?;
        let socket = dir.join("s.sock");
        let listener = match UnixListener::bind(&socket) {
            Ok(listener) => listener,
            Err(error) => {
                let _ = fs::remove_dir_all(&dir);
                return Err(error);
            }
        };
        if let Err(error) = listener.set_nonblocking(true) {
            let _ = fs::remove_file(&socket);
            let _ = fs::remove_dir_all(&dir);
            return Err(error);
        }
        let addr = format!("unix:{}", encode_path(&socket));
        Ok(Listener {
            kind: ListenerKind::Unix {
                listener,
                dir: dir.clone(),
                socket,
            },
            addr,
            scratch_dir: dir,
            owns_scratch_dir: false,
        })
    }

    /// Bind a loopback TCP listener (`127.0.0.1:0`) with a private scratch
    /// directory for capture files.
    #[cfg_attr(unix, allow(dead_code))]
    pub(crate) fn bind_tcp() -> io::Result<Listener> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let local = listener.local_addr()?;
        let scratch_dir = create_scratch_dir()?;
        Ok(Listener {
            kind: ListenerKind::Tcp(listener),
            addr: format!("tcp:{local}"),
            scratch_dir,
            owns_scratch_dir: true,
        })
    }

    /// Address string passed to `--minigun-worker`.
    pub(crate) fn addr(&self) -> &str {
        &self.addr
    }

    /// Directory where this supervisor places temporary capture files.
    pub(crate) fn scratch_dir(&self) -> &Path {
        &self.scratch_dir
    }

    /// Non-blocking accept: returns `Ok(None)` on `WouldBlock`, or a blocking
    /// [`Stream`] (with `TCP_NODELAY` enabled on TCP) once a peer connects.
    pub(crate) fn try_accept(&self) -> io::Result<Option<Stream>> {
        match &self.kind {
            #[cfg(unix)]
            ListenerKind::Unix { listener, .. } => match listener.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(false)?;
                    Ok(Some(Stream::Unix(stream)))
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => Ok(None),
                Err(error) => Err(error),
            },
            ListenerKind::Tcp(listener) => match listener.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(false)?;
                    stream.set_nodelay(true)?;
                    Ok(Some(Stream::Tcp(stream)))
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => Ok(None),
                Err(error) => Err(error),
            },
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        match &self.kind {
            #[cfg(unix)]
            ListenerKind::Unix { dir, socket, .. } => {
                let _ = fs::remove_file(socket);
                let _ = fs::remove_dir_all(dir);
            }
            ListenerKind::Tcp(_) => {
                if self.owns_scratch_dir {
                    let _ = fs::remove_dir_all(&self.scratch_dir);
                }
            }
        }
    }
}

/// Create a private `0700` directory whose `s.sock` child fits within 96 bytes
/// (staying safely under macOS's 104-byte `sun_path` limit).
#[cfg(unix)]
fn create_short_socket_dir() -> io::Result<PathBuf> {
    use std::os::unix::ffi::OsStrExt as _;
    use std::os::unix::fs::DirBuilderExt as _;

    let pid = std::process::id();
    let candidate_root = std::env::temp_dir();
    let probe = candidate_root
        .join(format!("mg-{pid}-00000000"))
        .join("s.sock");
    let root = if probe.as_os_str().as_bytes().len() <= 96 {
        candidate_root
    } else {
        PathBuf::from("/tmp")
    };
    let mut builder = fs::DirBuilder::new();
    builder.mode(0o700);
    loop {
        let dir = root.join(format!("mg-{pid}-{}", short_hex()));
        match builder.create(&dir) {
            Ok(()) => return Ok(dir),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
}

#[cfg_attr(unix, allow(dead_code))]
fn create_scratch_dir() -> io::Result<PathBuf> {
    let pid = std::process::id();
    let root = std::env::temp_dir();
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    loop {
        let dir = root.join(format!("mg-cap-{pid}-{}", short_hex()));
        match builder.create(&dir) {
            Ok(()) => return Ok(dir),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
}

/// Outcome of reading one `\n`-terminated line from a [`LineReader`].
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ReadLine {
    /// A complete line (without trailing `\n` or `\r\n`).
    Line(String),
    /// Peer closed the connection or reset/aborted/broke the pipe. Any
    /// incomplete trailing bytes without `\n` are discarded.
    Eof,
    /// `deadline` expired before a complete line arrived.
    TimedOut,
    /// The shared cancellation flag was set before a complete line arrived.
    Cancelled,
}

/// Buffered, deadline-aware line reader over a [`Stream`].
///
/// Treats `ConnectionReset`, `ConnectionAborted`, and `BrokenPipe` as crash
/// EOF (discarding any incomplete trailing fragment without `\n`), and preserves
/// buffered lines across timeouts.
pub(crate) struct LineReader {
    stream: Stream,
    buf: Vec<u8>,
    pos: usize,
    current_timeout: Option<Duration>,
}

impl LineReader {
    pub(crate) fn new(stream: Stream) -> LineReader {
        LineReader {
            stream,
            buf: Vec::with_capacity(4096),
            pos: 0,
            current_timeout: None,
        }
    }

    pub(crate) fn stream_mut(&mut self) -> &mut Stream {
        &mut self.stream
    }

    pub(crate) fn into_stream(self) -> Stream {
        self.stream
    }

    /// Take the next `\n`-terminated line already buffered in memory, if any.
    fn take_buffered_line(&mut self) -> io::Result<Option<String>> {
        let slice = &self.buf[self.pos..];
        let Some(rel) = slice.iter().position(|&b| b == b'\n') else {
            return Ok(None);
        };
        let end = self.pos + rel;
        let line_end = if end > self.pos && self.buf[end - 1] == b'\r' {
            end - 1
        } else {
            end
        };
        let line = std::str::from_utf8(&self.buf[self.pos..line_end])
            .map(ToString::to_string)
            .map_err(|error| io::Error::new(ErrorKind::InvalidData, error))?;
        self.pos = end + 1;
        if self.pos == self.buf.len() {
            self.buf.clear();
            self.pos = 0;
        } else if self.pos >= 4096 {
            self.buf.drain(..self.pos);
            self.pos = 0;
        }
        Ok(Some(line))
    }

    /// Read one complete `\n`-terminated line, stopping if `deadline` expires
    /// or `cancelled` becomes `true`.
    pub(crate) fn read_line_until(
        &mut self,
        deadline: Option<Instant>,
        cancelled: Option<&AtomicBool>,
    ) -> io::Result<ReadLine> {
        let mut chunk = [0u8; 4096];
        loop {
            if let Some(line) = self.take_buffered_line()? {
                return Ok(ReadLine::Line(line));
            }
            if cancelled.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                return Ok(ReadLine::Cancelled);
            }
            let slice = match deadline {
                Some(dl) => {
                    let remaining =
                        dl.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Ok(ReadLine::TimedOut);
                    }
                    let capped = if cancelled.is_some() {
                        remaining.min(CANCEL_SLICE)
                    } else {
                        remaining.min(MAX_READ_TIMEOUT)
                    };
                    Some(capped.max(MIN_READ_TIMEOUT))
                }
                None => cancelled.map(|_| CANCEL_SLICE),
            };
            if slice != self.current_timeout {
                match self.stream.set_read_timeout(slice) {
                    Ok(()) => self.current_timeout = slice,
                    // On macOS, setsockopt(SO_RCVTIMEO) on a peer-closed Unix
                    // socket returns EINVAL; fall through so read() observes
                    // EOF cleanly.
                    Err(error)
                        if matches!(
                            error.kind(),
                            ErrorKind::InvalidInput
                                | ErrorKind::NotConnected
                                | ErrorKind::ConnectionReset
                                | ErrorKind::ConnectionAborted
                                | ErrorKind::BrokenPipe
                        ) => {}
                    Err(error) => return Err(error),
                }
            }
            match self.stream.read(&mut chunk) {
                Ok(0) => {
                    // Discard incomplete trailing fragment without '\n'.
                    self.buf.clear();
                    self.pos = 0;
                    return Ok(ReadLine::Eof);
                }
                Ok(n) => {
                    if (self.buf.len() - self.pos) + n > MAX_LINE_BYTES {
                        return Err(io::Error::new(
                            ErrorKind::InvalidData,
                            "IPC line exceeded maximum size",
                        ));
                    }
                    self.buf.extend_from_slice(&chunk[..n]);
                }
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(error)
                    if matches!(
                        error.kind(),
                        ErrorKind::WouldBlock | ErrorKind::TimedOut
                    ) =>
                {
                    if deadline.is_some_and(|dl| Instant::now() >= dl) {
                        return Ok(ReadLine::TimedOut);
                    }
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        ErrorKind::ConnectionReset
                            | ErrorKind::ConnectionAborted
                            | ErrorKind::BrokenPipe
                    ) =>
                {
                    self.buf.clear();
                    self.pos = 0;
                    return Ok(ReadLine::Eof);
                }
                Err(error) => return Err(error),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;
    use std::path::PathBuf;
    use std::sync::atomic::AtomicBool;
    use std::time::{Duration, Instant};

    use super::{
        LineReader, Listener, ReadLine, Stream, auth_token, decode_path,
        encode_path,
    };

    fn exercise_line_reader(mut writer: Stream, mut reader: LineReader) {
        // Multi-line single write, CRLF stripping, and partial write + EOF.
        writer
            .write_all(b"D 0 0 1 2 3 4\nA 0\r\nP\npartial_without_newline")
            .expect("write");
        assert_eq!(
            reader.read_line_until(None, None).expect("line 1"),
            ReadLine::Line("D 0 0 1 2 3 4".into())
        );
        assert_eq!(
            reader.read_line_until(None, None).expect("line 2"),
            ReadLine::Line("A 0".into())
        );
        assert_eq!(
            reader.read_line_until(None, None).expect("line 3"),
            ReadLine::Line("P".into())
        );

        // Timeout fires cleanly while partial bytes sit in buffer.
        let deadline = Instant::now() + Duration::from_millis(25);
        assert_eq!(
            reader
                .read_line_until(Some(deadline), None)
                .expect("timeout"),
            ReadLine::TimedOut
        );

        // Cancellation flag stops read cleanly.
        let cancelled = AtomicBool::new(true);
        assert_eq!(
            reader
                .read_line_until(None, Some(&cancelled))
                .expect("cancelled"),
            ReadLine::Cancelled
        );

        // Closing the writer turns the trailing incomplete fragment into EOF.
        drop(writer);
        assert_eq!(
            reader.read_line_until(None, None).expect("eof"),
            ReadLine::Eof
        );
    }

    #[cfg(unix)]
    #[test]
    fn unix_pair_framing_partial_eof_and_timeouts() {
        let (a, b) = std::os::unix::net::UnixStream::pair().expect("pair");
        exercise_line_reader(Stream::Unix(a), LineReader::new(Stream::Unix(b)));
    }

    #[cfg(unix)]
    #[test]
    fn unix_listener_connect_and_cleanup_on_drop() {
        let listener = Listener::bind_unix().expect("bind unix");
        let dir = listener.scratch_dir().to_path_buf();
        assert!(dir.is_dir());
        assert!(listener.addr().starts_with("unix:"));
        assert!(listener.try_accept().expect("nonblocking").is_none());

        let client = Stream::connect(listener.addr()).expect("connect");
        let server = loop {
            if let Some(s) = listener.try_accept().expect("accept") {
                break s;
            }
            std::thread::sleep(Duration::from_millis(1));
        };
        exercise_line_reader(client, LineReader::new(server));

        drop(listener);
        assert!(!dir.exists());
    }

    #[test]
    fn tcp_listener_framing_timeout_and_cleanup_on_drop() {
        let listener = Listener::bind_tcp().expect("bind tcp");
        let dir = listener.scratch_dir().to_path_buf();
        assert!(dir.is_dir());
        assert!(listener.addr().starts_with("tcp:127.0.0.1:"));
        assert!(listener.try_accept().expect("nonblocking").is_none());

        let client = Stream::connect(listener.addr()).expect("connect");
        let server = loop {
            if let Some(s) = listener.try_accept().expect("accept") {
                break s;
            }
            std::thread::sleep(Duration::from_millis(1));
        };
        exercise_line_reader(client, LineReader::new(server));

        drop(listener);
        assert!(!dir.exists());
    }

    #[test]
    fn tokens_are_distinct_32_hex_and_paths_round_trip() {
        let a = auth_token();
        let b = auth_token();
        assert_eq!(a.len(), 32);
        assert_eq!(b.len(), 32);
        assert_ne!(a, b);
        assert!(a.bytes().all(|c| c.is_ascii_hexdigit()));

        for text in [
            ".minigun/temporary/abc",
            "/tmp/with spaces/and\nnewline/caf\u{e9}",
            "C:\\Users\\test\\dir",
        ] {
            let path = PathBuf::from(text);
            let encoded = encode_path(&path);
            assert!(!encoded.contains('\n') && !encoded.contains(' '));
            assert_eq!(decode_path(&encoded).expect("decode"), path);
        }
        assert!(decode_path("abc").is_err());
        assert!(decode_path("zz").is_err());
    }
}
