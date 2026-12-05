//! Dependencies: fetched by clank, with no agent present.
//!
//! A project's `setup` commands download what its build needs. Clank runs
//! them itself, in its own sandbox, before the agent starts. During that
//! step the sandbox can reach the package registries the project asked for
//! and the donor allows, through clank's proxy, and can write to a cache
//! directory kept for that project. Afterwards the agent works with the
//! network off and the cache read-only. The rebuild that checks its work
//! also has no network, and gets a throwaway copy of the cache, because some
//! tools write to their cache even when they download nothing.
//!
//! So the agent never has a network, and nothing that runs after the fetch
//! can change what a later build reads from the cache.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use crate::config::SandboxCfg;
use crate::manifest::Manifest;
use crate::proxy::Proxy;
use crate::sandbox::{OFFLINE_HINTS, Sandbox};

static HELPER: OnceLock<PathBuf> = OnceLock::new();

/// Tell this module where the clank executable is. A Linux sandbox runs it
/// inside itself to carry traffic to the proxy. The first call wins.
pub fn set_helper(exe: &Path) {
    let _ = HELPER.set(exe.to_path_buf());
}

fn helper() -> Option<PathBuf> {
    HELPER.get().cloned().or_else(|| std::env::current_exe().ok())
}

/// Where each build tool is told to keep downloads, under the cache directory.
const CACHE_VARS: [(&str, &str); 7] = [
    ("CARGO_HOME", "cargo"),
    ("HEX_HOME", "hex"),
    ("npm_config_cache", "npm"),
    ("PIP_CACHE_DIR", "pip"),
    ("GOMODCACHE", "go/mod"),
    ("NUGET_PACKAGES", "nuget"),
    ("BUNDLE_USER_HOME", "bundler"),
];

/// The directories clank keeps beside a project's checkout.
pub struct Dirs {
    pub tree: PathBuf,
    pub scratch: PathBuf,
    pub cache: PathBuf,
}

impl Dirs {
    pub fn beside(tree: &Path) -> Dirs {
        let root = tree.parent().unwrap_or(tree);
        Dirs { tree: tree.to_path_buf(), scratch: root.join("scratch"), cache: root.join("cache") }
    }

    /// Environment that points build tools at the cache.
    pub fn cache_env(&self) -> Vec<(String, String)> {
        env_for(&self.cache)
    }

    /// Environment for anything that works after the fetch: the cache, and
    /// a hint to each tool not to try the network.
    pub fn offline_env(&self) -> Vec<(String, String)> {
        let mut env = self.cache_env();
        env.extend(OFFLINE_HINTS.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        env
    }

    fn base(&self, cfg: &SandboxCfg) -> Option<Sandbox> {
        std::fs::create_dir_all(&self.cache).ok()?;
        let sandbox = Sandbox::new(&self.tree, &self.scratch, &cfg.deny_read_paths()).ok()?;
        sandbox.probe().ok()?;
        Some(sandbox.loopback(cfg.loopback))
    }

    /// A sandbox with no network for building from clean, or `None` where
    /// this machine has no sandbox clank can use. Its cache is a copy made
    /// now, inside the scratch directory, so writes to it are thrown away.
    pub fn rebuild(&self, cfg: &SandboxCfg) -> Option<Sandbox> {
        let sandbox = self.base(cfg)?;
        let copy = self.scratch.join("cache");
        if copy.exists() {
            std::fs::remove_dir_all(&copy).ok()?;
        }
        copy_tree(&self.cache, &copy).ok()?;
        Some(sandbox.env(&env_for(&copy)))
    }
}

fn env_for(cache: &Path) -> Vec<(String, String)> {
    // The cache may not exist yet; name it by the path it will have.
    let cache = cache.canonicalize().unwrap_or_else(|_| cache.to_path_buf());
    CACHE_VARS.iter().map(|(var, sub)| (var.to_string(), cache.join(sub).display().to_string())).collect()
}

/// Copy a directory, sharing file contents with the original where the
/// filesystem can (APFS, Btrfs, XFS), so the copy is quick and takes no space.
fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    let flags: &[&str] = if cfg!(target_os = "macos") { &["-Rc"] } else { &["-R", "--reflink=auto"] };
    let status = std::process::Command::new("cp").args(flags).arg(from).arg(to).status()?;
    if status.success() { Ok(()) } else { Err(std::io::Error::other("the dependency cache could not be copied")) }
}

/// How pre-work went.
#[derive(Debug, PartialEq)]
pub enum Prepared {
    /// Setup ran, or there was none to run. The agent needs no network.
    Ready,
    /// This machine has no sandbox clank can use, so the agent must run setup.
    NoSandbox,
    /// A setup command failed. The reason is fit to show a person.
    Failed(String),
}

/// Run `commands` in order within `budget`, appending output to `log`.
/// `Err` names the command that failed.
pub fn run_all(sandbox: &Sandbox, commands: &[String], budget: Duration, log: &Path) -> Result<(), String> {
    let mut left = budget;
    for command in commands {
        match sandbox.run(command, left, log) {
            Ok(ran) if ran.ok => left = left.saturating_sub(ran.duration),
            Ok(ran) if ran.timed_out => return Err(format!("`{command}` did not finish in time")),
            Ok(_) => return Err(format!("`{command}` failed")),
            Err(e) => return Err(format!("`{command}` could not be run ({e:#})")),
        }
    }
    Ok(())
}

/// Pre-work: run the project's setup commands with the registries it asked
/// for reachable, and nothing else.
pub fn fetch(cfg: &SandboxCfg, manifest: &Manifest, dirs: &Dirs, log: &Path) -> Prepared {
    let Some(sandbox) = dirs.base(cfg) else { return Prepared::NoSandbox };
    let setup = &manifest.agent.setup;
    if setup.is_empty() {
        return Prepared::Ready;
    }
    let (permitted, dropped) = cfg.permitted(&manifest.agent.network);
    // A Linux sandbox cannot see this machine's loopback, so the proxy
    // listens on a socket in the scratch directory, which the sandbox can.
    let socket = cfg!(target_os = "linux").then(|| dirs.scratch.join(format!("proxy-{}.sock", std::process::id())));
    let proxy = match Proxy::start(&permitted, socket.as_deref(), Some(log)) {
        Ok(p) => p,
        Err(e) => return Prepared::Failed(format!("the dependency proxy could not start ({e:#})")),
    };
    let sandbox = match sandbox.writable(&dirs.cache) {
        Ok(s) => s.env(&dirs.cache_env()).through(proxy.endpoint(), helper().as_deref()),
        Err(e) => return Prepared::Failed(format!("the dependency cache could not be created ({e:#})")),
    };
    let budget = Duration::from_secs(cfg.setup_timeout_minutes.max(1) * 60);
    match run_all(&sandbox, setup, budget, log) {
        Ok(()) => Prepared::Ready,
        Err(what) => {
            let mut why = format!("setup command {what} (see {})", log.display());
            let refused = proxy.refused();
            if !refused.is_empty() {
                why.push_str(&format!("; it was refused access to {}", refused.join(", ")));
                let yours: Vec<&str> = dropped.iter().copied().filter(|d| refused.iter().any(|r| r == d)).collect();
                if !yours.is_empty() {
                    why.push_str(&format!(
                        " (the project asks for {}, which your sandbox.allowed_domains does not include)",
                        yours.join(", ")
                    ));
                }
            }
            Prepared::Failed(why)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cache_sits_beside_the_checkout() {
        let dirs = Dirs::beside(Path::new("/w/owner__repo/tree"));
        assert_eq!(dirs.cache, Path::new("/w/owner__repo/cache"));
        let env = dirs.offline_env();
        assert!(env.contains(&("CARGO_HOME".into(), "/w/owner__repo/cache/cargo".into())));
        assert!(env.contains(&("HEX_OFFLINE".into(), "1".into())));
    }
}
