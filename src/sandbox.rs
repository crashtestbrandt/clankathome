//! A sandbox clank owns, for running a project's commands itself.
//!
//! The agent CLIs bring their own sandboxes, but those only contain the
//! agent. To check an agent's work independently, clank has to run the
//! project's commands too, and those are code from the internet.
//!
//! Inside the sandbox a command can write only to the checkout and a scratch
//! directory, cannot read the donor's credentials, and has no network. The
//! one exception is while dependencies are fetched: then the dependency
//! cache is writable too, and the sandbox can reach clank's own proxy, which
//! passes traffic to the allowed package registries and nothing else. On
//! macOS this is Seatbelt (`sandbox-exec`); on Linux, bubblewrap (`bwrap`).
//! Where neither is available there is no sandbox, and clank does not run
//! project commands at all.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

use crate::proxy::{Endpoint, RELAY_PORT};

/// Environment a sandboxed command gets. Everything else is dropped.
const ENV_ALLOW: [&str; 14] = [
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "TERM",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "CARGO_HOME",
    "RUSTUP_HOME",
    "GOPATH",
    "GOROOT",
    "JAVA_HOME",
];

/// Tell common build tools not to try the network, so they fail fast with a
/// clear message when something was not fetched beforehand.
pub const OFFLINE_HINTS: [(&str, &str); 5] = [
    ("CARGO_NET_OFFLINE", "true"),
    ("npm_config_offline", "true"),
    ("PIP_NO_INDEX", "1"),
    ("GOPROXY", "off"),
    ("HEX_OFFLINE", "1"),
];

/// The names build tools read a proxy from.
const PROXY_VARS: [&str; 4] = ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy"];

pub struct Sandbox {
    /// The checkout: the one place a command may write.
    tree: PathBuf,
    /// A scratch directory, given to the command as `TMPDIR`.
    scratch: PathBuf,
    /// Paths the command may not read.
    deny_read: Vec<PathBuf>,
    /// Further directories the command may write.
    writable: Vec<PathBuf>,
    /// Extra environment, such as where the dependency cache is.
    env: Vec<(String, String)>,
    /// The proxy the command may reach, if any. Without one there is no network.
    proxy: Option<Endpoint>,
    /// Whether commands may connect to this machine's loopback interface.
    loopback: bool,
    /// Linux only: the sandbox shares the process list of whatever it runs
    /// in, because a private one could not be mounted. Set by `probe`.
    shared_proc: AtomicBool,
    /// The clank executable, which relays to the proxy from inside a Linux sandbox.
    helper: Option<PathBuf>,
}

/// What happened when a command ran.
#[derive(Debug, Clone, PartialEq)]
pub struct Ran {
    pub ok: bool,
    pub timed_out: bool,
    pub duration: Duration,
}

fn expand(path: &str) -> Option<PathBuf> {
    match path.strip_prefix("~/") {
        Some(rest) => std::env::var_os("HOME").map(|h| PathBuf::from(h).join(rest)),
        None => Some(PathBuf::from(path)),
    }
}

/// A string literal in the sandbox profile language.
fn quoted(path: &Path) -> String {
    format!("\"{}\"", path.display().to_string().replace('\\', "\\\\").replace('"', "\\\""))
}

impl Sandbox {
    /// A sandbox around `tree`. `scratch` is created if needed.
    pub fn new(tree: &Path, scratch: &Path, deny_read: &[String]) -> Result<Sandbox> {
        std::fs::create_dir_all(scratch)?;
        Ok(Sandbox {
            tree: tree.canonicalize().with_context(|| format!("no checkout at {}", tree.display()))?,
            scratch: scratch.canonicalize()?,
            deny_read: deny_read.iter().filter_map(|p| expand(p)).collect(),
            writable: Vec::new(),
            env: Vec::new(),
            proxy: None,
            loopback: false,
            shared_proc: AtomicBool::new(false),
            helper: None,
        })
    }

    /// Also let commands write to `dir`, which is created if needed.
    pub fn writable(mut self, dir: &Path) -> Result<Sandbox> {
        std::fs::create_dir_all(dir)?;
        self.writable.push(dir.canonicalize()?);
        Ok(self)
    }

    /// Let commands connect to the loopback interface. On Linux the sandbox
    /// has a loopback of its own, so this changes nothing there. On macOS it
    /// is this machine's, with whatever else is listening on it.
    pub fn loopback(mut self, allow: bool) -> Sandbox {
        self.loopback = allow;
        self
    }

    /// Add to the environment commands run with.
    pub fn env(mut self, vars: &[(String, String)]) -> Sandbox {
        self.env.extend(vars.iter().cloned());
        self
    }

    /// Let commands reach `proxy` and nothing else. On Linux `helper`, the
    /// clank executable, is needed to carry the traffic out of the sandbox.
    pub fn through(mut self, proxy: &Endpoint, helper: Option<&Path>) -> Sandbox {
        self.proxy = Some(proxy.clone());
        self.helper = helper.map(Path::to_path_buf);
        self
    }

    fn writable_dirs(&self) -> impl Iterator<Item = &PathBuf> {
        [&self.tree, &self.scratch].into_iter().chain(&self.writable)
    }

    /// The Seatbelt profile. Later rules win, so this allows by default and
    /// then takes away the network, all writes but two directories, and reads
    /// of the denied paths.
    fn seatbelt_profile(&self) -> String {
        let mut p = String::from("(version 1)\n(allow default)\n(deny network*)\n(deny file-write*)\n");
        // Listening on the loopback interface reaches nothing, and some tools
        // need it: Mix takes its build lock by binding a port. Connecting to
        // a loopback port is denied unless the donor allows it, because that
        // reaches whatever else this machine is serving.
        p.push_str(
            "(allow network-bind (local ip \"localhost:*\"))\n(allow network-inbound (local ip \"localhost:*\"))\n",
        );
        if self.loopback {
            p.push_str("(allow network-outbound (remote ip \"localhost:*\"))\n");
        }
        if let Some(Endpoint::Tcp(port)) = &self.proxy {
            p.push_str(&format!("(allow network-outbound (remote ip \"localhost:{port}\"))\n"));
        }
        let dirs: Vec<String> = self.writable_dirs().map(|d| format!("(subpath {})", quoted(d))).collect();
        p.push_str(&format!(
            "(allow file-write* {} (literal \"/dev/null\") (literal \"/dev/tty\") (subpath \"/dev/fd\"))\n",
            dirs.join(" ")
        ));
        for path in &self.deny_read {
            // Deny both the name as given and what it resolves to.
            let mut targets = vec![path.clone()];
            if let Ok(real) = path.canonicalize()
                && &real != path
            {
                targets.push(real);
            }
            for t in targets {
                p.push_str(&format!("(deny file-read* (subpath {}))\n", quoted(&t)));
            }
        }
        p
    }

    /// The bubblewrap arguments that precede the command.
    fn bwrap_args(&self) -> Vec<String> {
        let s = |p: &Path| p.display().to_string();
        // The whole filesystem read-only, then the two writable directories on
        // top. /tmp is deliberately left read-only like everything else:
        // commands get the scratch directory as TMPDIR, and a private /tmp
        // would make writes "succeed" into a filesystem that is thrown away.
        let mut args: Vec<String> = ["--ro-bind", "/", "/", "--dev", "/dev"].iter().map(|a| a.to_string()).collect();
        // A process list of its own, so a command sees only what it started.
        // Inside a container that mount is refused; the command then sees the
        // container's list, which the read-only bind of `/` already carries.
        if !self.shared_proc.load(Ordering::Relaxed) {
            args.extend(["--proc".to_string(), "/proc".to_string()]);
        }
        for dir in self.writable_dirs() {
            args.extend(["--bind".to_string(), s(dir), s(dir)]);
        }
        for path in self.deny_read.iter().filter(|p| p.exists()) {
            if path.is_dir() {
                args.extend(["--tmpfs".to_string(), s(path)]);
            } else {
                args.extend(["--ro-bind".to_string(), "/dev/null".to_string(), s(path)]);
            }
        }
        args.extend(["--unshare-net", "--unshare-pid", "--die-with-parent", "--new-session"].map(String::from));
        args
    }

    /// `sh -c <script>` wrapped in the platform's sandbox, with a scrubbed
    /// environment and the checkout as its working directory.
    fn command(&self, script: &str) -> Result<Command> {
        let mut cmd = if cfg!(target_os = "macos") {
            let mut c = Command::new("/usr/bin/sandbox-exec");
            c.arg("-p").arg(self.seatbelt_profile());
            c
        } else if cfg!(target_os = "linux") {
            let mut c = Command::new("bwrap");
            c.args(self.bwrap_args());
            c
        } else {
            bail!("clank has no sandbox on this platform");
        };
        // A Linux sandbox has a network namespace of its own, so the proxy is
        // reached through a relay that clank runs inside it.
        let relayed = cfg!(target_os = "linux") && self.proxy.is_some();
        if relayed {
            let (Some(Endpoint::Unix(socket)), Some(helper)) = (&self.proxy, &self.helper) else {
                bail!("the sandbox needs the clank executable and a socket to reach the proxy");
            };
            cmd.arg(helper).arg("sandbox-relay").arg(socket).arg("--");
        }
        cmd.args(["sh", "-c", script]).current_dir(&self.tree);
        cmd.env_clear();
        for key in ENV_ALLOW {
            if let Some(v) = std::env::var_os(key) {
                cmd.env(key, v);
            }
        }
        cmd.env("TMPDIR", &self.scratch);
        cmd.envs(self.env.iter().map(|(k, v)| (k, v)));
        match &self.proxy {
            None => {
                cmd.envs(OFFLINE_HINTS);
            }
            Some(endpoint) => {
                let port = match endpoint {
                    Endpoint::Tcp(port) if !relayed => *port,
                    _ => RELAY_PORT,
                };
                for var in PROXY_VARS {
                    cmd.env(var, format!("http://127.0.0.1:{port}"));
                }
            }
        }
        Ok(cmd)
    }

    /// Whether the sandbox works here: it must run a command, and it must
    /// stop that command writing outside the checkout.
    ///
    /// On Linux inside a container, a private process list cannot be mounted.
    /// The probe then settles for the container's, which is weaker: see
    /// [`Sandbox::describe`].
    pub fn probe(&self) -> Result<()> {
        match self.probe_once() {
            Err(_) if cfg!(target_os = "linux") && !self.shared_proc.load(Ordering::Relaxed) => {
                self.shared_proc.store(true, Ordering::Relaxed);
                self.probe_once().inspect_err(|_| self.shared_proc.store(false, Ordering::Relaxed))
            }
            other => other,
        }
    }

    /// What this sandbox is, for a person. Call after a successful `probe`.
    pub fn describe(&self) -> String {
        if cfg!(target_os = "macos") {
            "Seatbelt".into()
        } else if self.shared_proc.load(Ordering::Relaxed) {
            "bubblewrap, inside a container: project commands can see this user's other processes".into()
        } else {
            "bubblewrap".into()
        }
    }

    fn probe_once(&self) -> Result<()> {
        let canary =
            self.scratch.parent().unwrap_or(&self.scratch).join(format!(".clank-probe-{}", std::process::id()));
        let script = format!("echo x > {} 2>/dev/null; exit 0", quoted(&canary));
        let status = self
            .command(&script)?
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .context("the sandbox tool could not be started")?;
        let leaked = canary.exists();
        let _ = std::fs::remove_file(&canary);
        if !status.success() {
            bail!("the sandbox tool refused to run a command");
        }
        if leaked {
            bail!("the sandbox did not stop a write outside the checkout");
        }
        Ok(())
    }

    /// Run a shell command to completion or `timeout`, appending its output
    /// to `log`.
    pub fn run(&self, script: &str, timeout: Duration, log: &Path) -> Result<Ran> {
        if let Some(dir) = log.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let out = std::fs::OpenOptions::new().create(true).append(true).open(log)?;
        let err: File = out.try_clone()?;
        {
            use std::io::Write;
            writeln!(&out, "$ {script}")?;
        }
        let mut child =
            self.command(script)?.stdin(Stdio::null()).stdout(Stdio::from(out)).stderr(Stdio::from(err)).spawn()?;
        let started = Instant::now();
        loop {
            if let Some(status) = child.try_wait()? {
                return Ok(Ran { ok: status.success(), timed_out: false, duration: started.elapsed() });
            }
            if started.elapsed() > timeout {
                let _ = child.kill();
                let _ = child.wait();
                return Ok(Ran { ok: false, timed_out: true, duration: started.elapsed() });
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sandbox in a temp directory, or None where this machine has none
    /// (for example inside another sandbox, or on CI without bubblewrap).
    fn sandbox(dir: &Path, deny: &[String]) -> Option<Sandbox> {
        std::fs::create_dir_all(dir.join("tree")).unwrap();
        let sb = Sandbox::new(&dir.join("tree"), &dir.join("scratch"), deny).unwrap();
        match sb.probe() {
            Ok(()) => Some(sb),
            Err(e) if std::env::var_os("CLANK_REQUIRE_SANDBOX").is_some() => {
                panic!("a sandbox is required here and does not work: {e:#}")
            }
            Err(e) => {
                eprintln!("skipping: no working sandbox here ({e:#})");
                None
            }
        }
    }

    #[test]
    fn commands_are_confined_to_the_checkout() {
        let dir = tempfile::tempdir().unwrap();
        let secret = dir.path().join("secrets");
        std::fs::create_dir_all(&secret).unwrap();
        std::fs::write(secret.join("token"), "hunter2").unwrap();
        let Some(sb) = sandbox(dir.path(), &[secret.display().to_string()]) else { return };
        let log = dir.path().join("log.txt");
        let run = |script: &str| sb.run(script, Duration::from_secs(20), &log).unwrap();

        assert!(run("echo inside > made.txt && test -f made.txt").ok, "writes in the checkout work");
        assert!(run("echo tmp > \"$TMPDIR/t\"").ok, "the scratch directory is writable");
        assert!(!run("echo out > ../escaped.txt").ok, "writes outside are refused");
        assert!(!dir.path().join("escaped.txt").exists());
        assert!(!run(&format!("cat {}", quoted(&secret.join("token")))).ok, "denied paths cannot be read");
        assert!(run("test -z \"$GH_TOKEN$ANTHROPIC_API_KEY$OPENAI_API_KEY\"").ok, "no credentials in the environment");
        assert!(!run("exit 3").ok);

        let slow = sb.run("sleep 30", Duration::from_millis(400), &log).unwrap();
        assert!(slow.timed_out && !slow.ok);
        let text = std::fs::read_to_string(&log).unwrap();
        assert!(text.contains("$ exit 3"), "the log records each command");
    }

    #[test]
    fn the_network_is_off() {
        let dir = tempfile::tempdir().unwrap();
        let Some(sb) = sandbox(dir.path(), &[]) else { return };
        // Connecting to a listener on this machine needs no outside network,
        // so a failure here is the sandbox and not the test environment.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let script = format!("exec 3<>/dev/tcp/127.0.0.1/{port}");
        let ran = Sandbox::command(&sb, &format!("bash -c '{script}'")).unwrap().output().unwrap();
        assert!(!ran.status.success(), "a sandboxed command reached a local socket");
    }

    #[test]
    fn profiles_quote_awkward_paths() {
        assert_eq!(quoted(Path::new("/a/b \"c\"")), "\"/a/b \\\"c\\\"\"");
    }
}
