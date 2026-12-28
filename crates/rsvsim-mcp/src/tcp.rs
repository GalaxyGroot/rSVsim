//! Local TCP: an open `rsvsim-vision` window serves MCP clients on this
//! computer.
//!
//! Who can talk to the socket can run rsvsim commands, so:
//! - it listens on 127.0.0.1 only;
//! - a client's first line must be the server's random token (128 bits),
//!   else the connection is closed; port and token are in
//!   `rsvsim-vision-<pid>.json`, readable by the user only, deleted when the
//!   server stops;
//! - one client at a time (others are told so); off unless the user starts
//!   it (File ▸ MCP Server, or `rsvsim vision --mcp-serve`).
//!
//! After the token line (reply `ok`) the connection carries MCP as stdio
//! does. `rsvsim mcp --attach` ([`attach`]) bridges a client's stdio to it.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use serde_json::{Value, json};

use crate::read_line;
use crate::remote::{Remote, Window};

/// How long a client may take to send the token.
const TOKEN_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a call may still run after the client's input ended.
const GRACE: Duration = Duration::from_secs(10);
/// How often the server looks for a new client.
const POLL: Duration = Duration::from_millis(50);

/// The client being served.
#[derive(Default)]
struct Current {
    stream: Option<TcpStream>,
    gone: Arc<AtomicBool>,
}

/// A running server; stopped (and its file deleted) when dropped.
pub struct TcpServer {
    /// The port on 127.0.0.1.
    pub port: u16,
    /// The connection file.
    pub info: PathBuf,
    stop: Arc<AtomicBool>,
    current: Arc<Mutex<Current>>,
    thread: Option<JoinHandle<()>>,
}

/// 32 hex digits from the system's random source (`/dev/urandom`, else the keys of std's
/// `RandomState`, which the operating system seeds).
fn new_token() -> String {
    let mut bytes = [0u8; 16];
    let got = std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .is_ok();
    if !got {
        use std::hash::{BuildHasher, Hasher, RandomState};
        for chunk in bytes.chunks_mut(8) {
            // std seeds the keys once per thread and counts up, so take each from a
            // thread of its own
            let v = std::thread::spawn(|| {
                RandomState::new().build_hasher().finish()
            })
            .join()
            .unwrap_or_else(|_| RandomState::new().build_hasher().finish());
            for (b, v) in chunk.iter_mut().zip(v.to_le_bytes()) {
                *b = v;
            }
        }
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Equal, without an early exit (the time does not tell how much of a guess was right).
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Write the connection file, readable by the user only (on Windows by the rights of the
/// user's folder).
fn write_info(path: &Path, body: &str) -> io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let mut f = o.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    f.write_all(body.as_bytes())
}

impl TcpServer {
    /// Serve `window` on 127.0.0.1, on `port` or (0) on one the system chooses; the
    /// connection file goes in `dir`.
    pub fn start(
        window: Window,
        dir: &Path,
        port: u16,
    ) -> Result<TcpServer, String> {
        let listener = TcpListener::bind(SocketAddr::from((
            Ipv4Addr::LOCALHOST,
            port,
        )))
        .map_err(|e| match e.kind() {
            io::ErrorKind::AddrInUse => {
                format!(
                    "port {port} is in use: choose another, or leave it empty"
                )
            }
            _ => format!("can't open port {port}: {e}"),
        })?;
        let id = format!("rsvsim-vision-{}", std::process::id());
        let info = dir.join(format!("{id}.json"));
        let started = || -> io::Result<TcpServer> {
            listener.set_nonblocking(true)?;
            let port = listener.local_addr()?.port();
            let token = new_token();
            let body = json!({
                "server_id": id,
                "host": "127.0.0.1",
                "port": port,
                "token": token,
                "pid": std::process::id(),
            });
            write_info(&info, &format!("{body:#}\n"))?;
            let stop = Arc::new(AtomicBool::new(false));
            let current = Arc::new(Mutex::new(Current::default()));
            let (stop2, current2) = (stop.clone(), current.clone());
            let thread = std::thread::Builder::new()
                .name("rsvsim-mcp".into())
                .spawn(move || {
                    accept_loop(&listener, &window, &token, &stop2, &current2)
                })?;
            Ok(TcpServer {
                port,
                info: info.clone(),
                stop,
                current,
                thread: Some(thread),
            })
        };
        started().map_err(|e| {
            let _ = std::fs::remove_file(&info);
            format!("can't start the server ({}): {e}", info.display())
        })
    }

    /// Whether a client is connected.
    pub fn connected(&self) -> bool {
        self.current.lock().is_ok_and(|c| c.stream.is_some())
    }
}

impl Drop for TcpServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        hang_up(&self.current);
        let _ = std::fs::remove_file(&self.info);
    }
}

/// Disconnect the client.
fn hang_up(current: &Mutex<Current>) {
    if let Ok(c) = current.lock() {
        c.gone.store(true, Ordering::SeqCst);
        if let Some(s) = &c.stream {
            let _ = s.shutdown(Shutdown::Both);
        }
    }
}

fn accept_loop(
    listener: &TcpListener,
    window: &Window,
    token: &str,
    stop: &AtomicBool,
    current: &Arc<Mutex<Current>>,
) {
    while !stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, peer)) if peer.ip().is_loopback() => {
                let (window, token, current) =
                    (window.clone(), token.to_string(), current.clone());
                let _ = std::thread::Builder::new()
                    .name("rsvsim-mcp-client".into())
                    .spawn(move || client(stream, window, &token, &current));
            }
            Ok(_) => {} // dropped: closes the connection
            Err(_) => std::thread::sleep(POLL),
        }
    }
}

/// One client: the token, then MCP until it disconnects or the server stops.
fn client(
    stream: TcpStream,
    window: Window,
    token: &str,
    current: &Mutex<Current>,
) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(TOKEN_TIMEOUT))?;
    let mut out = stream.try_clone()?;
    let mut input = BufReader::new(stream.try_clone()?);
    let first = read_line(&mut input, 256)?;
    if !matches!(&first, Some(Ok(t)) if same(t.trim().as_bytes(), token.as_bytes()))
    {
        return out.write_all(b"error: bad token\n");
    }
    // the client's turn ends when it disconnects, so look for that while a call runs
    let gone = Arc::new(AtomicBool::new(false));
    {
        let Ok(mut c) = current.lock() else {
            return Ok(());
        };
        if c.stream.is_some() {
            return out.write_all(b"error: another client is connected\n");
        }
        c.gone = gone.clone();
        c.stream = Some(stream.try_clone()?);
    }
    let serve = || -> io::Result<()> {
        out.write_all(b"ok\n")?;
        input.get_ref().set_read_timeout(None)?;
        let mut lines = Lines::new(input, gone.clone());
        crate::serve(
            &mut Remote::new(window, gone.clone()),
            &mut lines,
            &mut out,
        )
    };
    let r = serve();
    if let Ok(mut c) = current.lock() {
        c.stream = None;
    }
    let _ = stream.shutdown(Shutdown::Both);
    r
}

/// The client's input, read on its own thread so that `gone` is set when the client
/// disconnects while a call runs.
struct Lines {
    rx: std::sync::mpsc::Receiver<Vec<u8>>,
    buf: Vec<u8>,
    at: usize,
}

impl Lines {
    fn new(mut input: BufReader<TcpStream>, gone: Arc<AtomicBool>) -> Lines {
        // bounded: a client that sends without reading is not buffered without end
        let (tx, rx) = std::sync::mpsc::sync_channel(64);
        std::thread::spawn(move || {
            let tx = tx;
            loop {
                let n = match input.fill_buf() {
                    // the replies to what it sent are still wanted
                    Ok([]) => {
                        drop(tx);
                        std::thread::sleep(GRACE);
                        break;
                    }
                    Ok(b) => {
                        if tx.send(b.to_vec()).is_err() {
                            break;
                        }
                        b.len()
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => 0,
                    Err(_) => break,
                };
                input.consume(n);
            }
            gone.store(true, Ordering::SeqCst);
        });
        Lines {
            rx,
            buf: Vec::new(),
            at: 0,
        }
    }
}

impl Read for Lines {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let b = self.fill_buf()?;
        let n = b.len().min(out.len());
        for (o, b) in out.iter_mut().zip(b) {
            *o = *b;
        }
        self.consume(n);
        Ok(n)
    }
}

impl BufRead for Lines {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.at >= self.buf.len() {
            self.at = 0;
            // an error: the client is gone, the end of the input
            self.buf = self.rx.recv().unwrap_or_default();
        }
        Ok(self.buf.get(self.at..).unwrap_or_default())
    }
    fn consume(&mut self, n: usize) {
        self.at += n;
    }
}

/// A server's connection file.
struct Found {
    id: String,
    port: u16,
    token: String,
    file: PathBuf,
    written: std::time::SystemTime,
}

/// The connection files in `dir`, the newest first.
fn servers(dir: &Path) -> Vec<Found> {
    let mut v = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let file = e.path();
        if file.extension().is_none_or(|x| x != "json") {
            continue;
        }
        let Some(j) = std::fs::read_to_string(&file)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        else {
            continue;
        };
        let text =
            |k: &str| j.get(k).and_then(Value::as_str).map(str::to_string);
        let port = j
            .get("port")
            .and_then(Value::as_u64)
            .and_then(|p| u16::try_from(p).ok());
        if let (Some(id), Some(port), Some(token)) =
            (text("server_id"), port, text("token"))
        {
            v.push(Found {
                id,
                port,
                token,
                written: e
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(std::time::UNIX_EPOCH),
                file,
            });
        }
    }
    v.sort_by_key(|f| std::cmp::Reverse(f.written));
    v
}

/// Connect to a window's server (by id, else the newest one that answers) and send the token.
pub fn connect(dir: &Path, server: Option<&str>) -> Result<TcpStream, String> {
    for f in servers(dir) {
        if server.is_some_and(|id| id != f.id) {
            continue;
        }
        let mut s = match TcpStream::connect(SocketAddr::from((
            Ipv4Addr::LOCALHOST,
            f.port,
        ))) {
            Ok(s) => s,
            Err(e) => {
                // left behind by a window that did not end normally
                if e.kind() == io::ErrorKind::ConnectionRefused {
                    let _ = std::fs::remove_file(&f.file);
                }
                continue;
            }
        };
        let mut hello = || -> io::Result<String> {
            s.set_nodelay(true)?;
            s.set_read_timeout(Some(TOKEN_TIMEOUT))?;
            s.write_all(format!("{}\n", f.token).as_bytes())?;
            // byte by byte: what follows belongs to the client
            let mut line = Vec::new();
            let mut b = [0u8; 1];
            while line.len() < 256 && s.read(&mut b)? == 1 && b != *b"\n" {
                line.extend_from_slice(&b);
            }
            s.set_read_timeout(None)?;
            Ok(String::from_utf8_lossy(&line).trim().to_string())
        };
        return match hello() {
            Ok(a) if a == "ok" => Ok(s),
            Ok(a) => Err(format!("{} refused the connection: {a}", f.id)),
            Err(e) => Err(format!("{} did not answer: {e}", f.id)),
        };
    }
    Err(format!(
        "no {} in {}: start one with File > MCP Server in the \
         rsvsim vision window, or open the window with \
         `rsvsim vision --mcp-serve`",
        match server {
            Some(id) => format!("window server \"{id}\""),
            None => "window server".into(),
        },
        dir.display()
    ))
}

/// Bridge `input` / `output` (an MCP client's stdio) to a window's server.
pub fn attach(
    dir: &Path,
    server: Option<&str>,
    mut input: impl Read + Send + 'static,
    mut output: impl Write,
) -> Result<(), String> {
    let mut down = connect(dir, server)?;
    let mut up = down.try_clone().map_err(|e| e.to_string())?;
    std::thread::spawn(move || {
        let _ = io::copy(&mut input, &mut up);
        let _ = up.shutdown(Shutdown::Write);
    });
    let mut buf = [0u8; 16384];
    loop {
        let n = match down.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => {
                return Err(format!("the window closed the connection: {e}"));
            }
        };
        output
            .write_all(buf.get(..n).unwrap_or_default())
            .and_then(|_| output.flush())
            .map_err(|e| e.to_string())?;
    }
}
