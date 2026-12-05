//! The one door out of clank's sandbox while dependencies are fetched.
//!
//! A sandboxed command has no network of its own. While clank runs a
//! project's setup it starts this proxy and lets the sandbox reach nothing
//! else. The proxy tunnels HTTPS (`CONNECT`) to the hosts the project asked
//! for and the donor allows, and refuses everything else, keeping a note of
//! what was refused so a failed setup can say which host it wanted.
//!
//! On macOS the proxy listens on a loopback port and the sandbox profile
//! permits that port alone. On Linux the sandbox has its own empty network
//! namespace, so the proxy listens on a Unix socket inside the scratch
//! directory and a small relay inside the sandbox forwards a loopback port
//! to it.

use std::collections::BTreeSet;
use std::fs::File;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[cfg_attr(not(unix), allow(unused_imports))]
use anyhow::{Context, Result};

/// Where a sandboxed command finds the proxy.
#[derive(Debug, Clone, PartialEq)]
pub enum Endpoint {
    /// A port on the loopback interface.
    Tcp(u16),
    /// A Unix socket, for sandboxes with no shared loopback.
    Unix(PathBuf),
}

/// A two-way byte stream that can be read and written from separate threads.
trait Conn: Read + Write + Send + Sized + 'static {
    fn dup(&self) -> std::io::Result<Self>;
    fn done_writing(&self);
}

impl Conn for TcpStream {
    fn dup(&self) -> std::io::Result<Self> {
        self.try_clone()
    }
    fn done_writing(&self) {
        let _ = self.shutdown(Shutdown::Write);
    }
}

#[cfg(unix)]
impl Conn for std::os::unix::net::UnixStream {
    fn dup(&self) -> std::io::Result<Self> {
        self.try_clone()
    }
    fn done_writing(&self) {
        let _ = self.shutdown(Shutdown::Write);
    }
}

/// Copy both directions until each side has finished.
fn splice<A: Conn, B: Conn>(a: A, b: B) {
    let (Ok(mut a_read), Ok(mut b_write)) = (a.dup(), b.dup()) else { return };
    let up = std::thread::spawn(move || {
        let _ = std::io::copy(&mut a_read, &mut b_write);
        b_write.done_writing();
    });
    let (mut b_read, mut a_write) = (b, a);
    let _ = std::io::copy(&mut b_read, &mut a_write);
    a_write.done_writing();
    let _ = up.join();
}

struct Shared {
    /// `host` (port 443 implied) or `host:port`.
    allowed: Vec<String>,
    denied: Mutex<BTreeSet<String>>,
    log: Mutex<Option<File>>,
}

impl Shared {
    fn note(&self, line: &str) {
        if let Some(f) = self.log.lock().unwrap().as_mut() {
            let _ = writeln!(f, "[proxy] {line}");
        }
    }

    fn permits(&self, host: &str, port: u16) -> bool {
        let host = host.to_ascii_lowercase();
        let exact = format!("{host}:{port}");
        self.allowed.iter().any(|a| {
            let a = a.to_ascii_lowercase();
            a == exact || (port == 443 && a == host)
        })
    }
}

/// Read up to the blank line that ends an HTTP request head.
fn read_head(conn: &mut impl Read) -> Option<String> {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() > 8192 || conn.read(&mut byte).ok()? == 0 {
            return None;
        }
        head.push(byte[0]);
    }
    String::from_utf8(head).ok()
}

fn serve<C: Conn>(mut conn: C, shared: &Shared) {
    let Some(head) = read_head(&mut conn) else { return };
    let mut words = head.lines().next().unwrap_or_default().split_whitespace();
    let (method, target) = (words.next().unwrap_or_default(), words.next().unwrap_or_default());
    let refuse = |mut conn: C, what: &str| {
        shared.denied.lock().unwrap().insert(what.to_string());
        shared.note(&format!("refused {what}"));
        let _ = conn.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    };
    if !method.eq_ignore_ascii_case("CONNECT") {
        // Plain HTTP is not tunnelled: package registries are HTTPS.
        let host = target.strip_prefix("http://").unwrap_or(target).split(['/', ':']).next().unwrap_or_default();
        return refuse(conn, &format!("{host} (not HTTPS)"));
    }
    let Some((host, port)) = target.rsplit_once(':').and_then(|(h, p)| Some((h, p.parse::<u16>().ok()?))) else {
        return refuse(conn, target);
    };
    if !shared.permits(host, port) {
        return refuse(conn, if port == 443 { host } else { target });
    }
    let upstream = (host, port)
        .to_socket_addrs()
        .ok()
        .and_then(|mut addrs| addrs.find_map(|a| TcpStream::connect_timeout(&a, Duration::from_secs(15)).ok()));
    let Some(upstream) = upstream else {
        shared.note(&format!("could not reach {host}"));
        let _ = conn.write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return;
    };
    shared.note(&format!("tunnel to {host}"));
    if conn.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n").is_ok() {
        splice(conn, upstream);
    }
}

pub struct Proxy {
    endpoint: Endpoint,
    shared: Arc<Shared>,
    stop: Arc<AtomicBool>,
}

impl Proxy {
    /// Start a proxy that tunnels to `allowed` hosts only. With `socket`, it
    /// listens on that Unix socket; otherwise on a loopback port. Refusals
    /// and tunnels are appended to `log`.
    pub fn start(allowed: &[String], socket: Option<&Path>, log: Option<&Path>) -> Result<Proxy> {
        let log = match log {
            Some(path) => {
                if let Some(dir) = path.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                Some(std::fs::OpenOptions::new().create(true).append(true).open(path)?)
            }
            None => None,
        };
        let shared =
            Arc::new(Shared { allowed: allowed.to_vec(), denied: Mutex::new(BTreeSet::new()), log: Mutex::new(log) });
        let stop = Arc::new(AtomicBool::new(false));
        let endpoint = match socket {
            #[cfg(unix)]
            Some(path) => {
                let _ = std::fs::remove_file(path);
                let listener = std::os::unix::net::UnixListener::bind(path)
                    .with_context(|| format!("could not listen on {}", path.display()))?;
                let (shared, stop) = (shared.clone(), stop.clone());
                std::thread::spawn(move || {
                    for conn in listener.incoming() {
                        if stop.load(Ordering::SeqCst) {
                            break;
                        }
                        if let Ok(conn) = conn {
                            let shared = shared.clone();
                            std::thread::spawn(move || serve(conn, &shared));
                        }
                    }
                });
                Endpoint::Unix(path.to_path_buf())
            }
            #[cfg(not(unix))]
            Some(_) => anyhow::bail!("Unix sockets are not available on this platform"),
            None => {
                let listener = TcpListener::bind(("127.0.0.1", 0))?;
                let port = listener.local_addr()?.port();
                let (shared, stop) = (shared.clone(), stop.clone());
                std::thread::spawn(move || {
                    for conn in listener.incoming() {
                        if stop.load(Ordering::SeqCst) {
                            break;
                        }
                        if let Ok(conn) = conn {
                            let shared = shared.clone();
                            std::thread::spawn(move || serve(conn, &shared));
                        }
                    }
                });
                Endpoint::Tcp(port)
            }
        };
        Ok(Proxy { endpoint, shared, stop })
    }

    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    /// Hosts that were asked for and refused, in name order.
    pub fn refused(&self) -> Vec<String> {
        self.shared.denied.lock().unwrap().iter().cloned().collect()
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wake the listener so it sees the flag.
        match &self.endpoint {
            Endpoint::Tcp(port) => {
                let _ = TcpStream::connect(("127.0.0.1", *port));
            }
            Endpoint::Unix(path) => {
                #[cfg(unix)]
                let _ = std::os::unix::net::UnixStream::connect(path);
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

/// The port the in-sandbox relay listens on. The sandbox has a network
/// namespace to itself, so the number cannot collide with anything.
pub const RELAY_PORT: u16 = 3128;

/// Inside a sandbox with no shared loopback: forward `127.0.0.1:RELAY_PORT`
/// to the proxy's Unix socket, run `argv`, and return its exit code.
#[cfg(unix)]
pub fn relay_and_run(socket: &Path, argv: &[String]) -> Result<i32> {
    let listener = TcpListener::bind(("127.0.0.1", RELAY_PORT)).context("could not listen inside the sandbox")?;
    let socket = socket.to_path_buf();
    std::thread::spawn(move || {
        for conn in listener.incoming().flatten() {
            let socket = socket.clone();
            std::thread::spawn(move || {
                if let Ok(up) = std::os::unix::net::UnixStream::connect(&socket) {
                    splice(conn, up);
                }
            });
        }
    });
    let (program, args) = argv.split_first().context("nothing to run")?;
    let status = std::process::Command::new(program).args(args).status()?;
    Ok(status.code().unwrap_or(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn upstream() -> u16 {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut conn in listener.incoming().flatten() {
                let mut buf = [0u8; 4];
                let _ = conn.read_exact(&mut buf);
                let _ = conn.write_all(b"pong");
            }
        });
        port
    }

    fn connect(proxy: u16, target: &str) -> (String, TcpStream) {
        let mut conn = TcpStream::connect(("127.0.0.1", proxy)).unwrap();
        write!(conn, "CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n").unwrap();
        let head = read_head(&mut conn).unwrap();
        (head.lines().next().unwrap().to_string(), conn)
    }

    /// Whether this process may listen on loopback and connect to itself.
    /// Inside a sandbox, such as the one a donated unit runs in, it may not.
    fn loopback_works() -> bool {
        let Ok(listener) = TcpListener::bind(("127.0.0.1", 0)) else { return false };
        listener.local_addr().is_ok_and(|a| TcpStream::connect_timeout(&a, Duration::from_secs(2)).is_ok())
    }

    #[test]
    fn tunnels_to_allowed_hosts_and_refuses_the_rest() {
        if !loopback_works() {
            eprintln!("skipping: loopback is not available here");
            return;
        }
        let up = upstream();
        let proxy = Proxy::start(&[format!("127.0.0.1:{up}"), "crates.io".into()], None, None).unwrap();
        let Endpoint::Tcp(port) = *proxy.endpoint() else { panic!("expected a port") };

        let (status, mut conn) = connect(port, &format!("127.0.0.1:{up}"));
        assert!(status.contains("200"), "{status}");
        conn.write_all(b"ping").unwrap();
        let mut reply = [0u8; 4];
        conn.read_exact(&mut reply).unwrap();
        assert_eq!(&reply, b"pong");

        assert!(connect(port, "evil.example:443").0.contains("403"));
        assert!(connect(port, "crates.io:22").0.contains("403"), "a bare host allows port 443 only");
        let mut plain = TcpStream::connect(("127.0.0.1", port)).unwrap();
        plain.write_all(b"GET http://crates.io/ HTTP/1.1\r\nHost: crates.io\r\n\r\n").unwrap();
        assert!(read_head(&mut plain).unwrap().contains("403"), "plain HTTP is refused");

        assert_eq!(proxy.refused(), ["crates.io (not HTTPS)", "crates.io:22", "evil.example"]);
    }

    #[test]
    fn host_matching_ignores_case() {
        let s = Shared { allowed: vec!["Crates.IO".into()], denied: Mutex::default(), log: Mutex::new(None) };
        assert!(s.permits("crates.io", 443));
        assert!(!s.permits("static.crates.io", 443), "subdomains are not implied");
    }
}
