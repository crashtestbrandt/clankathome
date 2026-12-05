//! Workspaces: a checkout the agent may scribble in, with the real git
//! directory kept out of its reach.
//!
//! The agent can write anywhere in the work tree. If the git directory lived
//! there too, a prompt-injected agent could plant a hook or a config entry and
//! have clank run it, unsandboxed, on the next `git commit`. So the git
//! directory sits beside the tree, every command names it explicitly, and hooks
//! are disabled outright.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};

use crate::types::RepoId;

pub struct Workspace {
    pub git_dir: PathBuf,
    pub tree: PathBuf,
}

/// One staged change relative to HEAD.
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub path: String,
    pub added: u32,
    pub deleted: u32,
    pub binary: bool,
    /// A symlink or submodule entry.
    pub special: bool,
}

const SAFE: [&str; 8] = [
    "-c",
    "core.hooksPath=/dev/null",
    "-c",
    "core.fsmonitor=false",
    "-c",
    "commit.gpgsign=false",
    "-c",
    "advice.detachedHead=false",
];

fn run(mut cmd: Command, what: &str) -> Result<String> {
    cmd.env("GIT_TERMINAL_PROMPT", "0").stdin(Stdio::null());
    let out = cmd.output().context("could not run git")?;
    if !out.status.success() {
        bail!("git {what} failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

impl Workspace {
    /// Clone `url` on first use; later calls reuse the clone.
    pub fn prepare(root: &Path, repo: &RepoId, url: &str) -> Result<Workspace> {
        let dir = root.join(repo.slug());
        std::fs::create_dir_all(&dir)?;
        let dir = dir.canonicalize()?;
        let ws = Workspace { git_dir: dir.join("git"), tree: dir.join("tree") };
        if !ws.git_dir.join("HEAD").exists() {
            let _ = std::fs::remove_dir_all(&ws.git_dir);
            let _ = std::fs::remove_dir_all(&ws.tree);
            let mut cmd = Command::new("git");
            cmd.args(SAFE).args(["clone", "--quiet", "--no-tags", "--separate-git-dir"]);
            cmd.arg(&ws.git_dir).arg(url).arg(&ws.tree);
            run(cmd, "clone").with_context(|| format!("cloning {repo}"))?;
        }
        std::fs::create_dir_all(&ws.tree)?;
        // Agent CLIs leave their own scratch directories in the tree. Keep
        // them out of proposed changes.
        std::fs::create_dir_all(ws.git_dir.join("info"))?;
        std::fs::write(ws.git_dir.join("info").join("exclude"), ".claude/\n.codex/\n")?;
        ws.restore_pointer()?;
        Ok(ws)
    }

    /// The change on `branch` as a bare unified diff.
    pub fn patch(&self, branch: &str) -> Result<String> {
        self.git(&["show", "--patch", "--format=", &format!("refs/heads/{branch}")])
    }

    /// The commit on `branch` as a patch, for the donor to read before posting.
    pub fn show(&self, branch: &str) -> Result<String> {
        self.git(&["show", "--stat", "--patch", "--format=%an <%ae>%n%s%n", &format!("refs/heads/{branch}")])
    }

    /// Rewrite the tree's `.git` pointer file, in case an agent replaced it.
    /// Clank never reads it (it passes --git-dir), but the agent's own
    /// read-only `git diff` and `git log` do.
    fn restore_pointer(&self) -> Result<()> {
        let pointer = self.tree.join(".git");
        if pointer.is_dir() {
            std::fs::remove_dir_all(&pointer)?;
        }
        std::fs::write(&pointer, format!("gitdir: {}\n", self.git_dir.display()))?;
        Ok(())
    }

    fn git(&self, args: &[&str]) -> Result<String> {
        let mut cmd = Command::new("git");
        cmd.arg("--git-dir").arg(&self.git_dir).arg("--work-tree").arg(&self.tree);
        cmd.args(SAFE).args(args).current_dir(&self.tree);
        run(cmd, args.first().copied().unwrap_or("command"))
    }

    /// Fetch, then put the tree on a new `branch` at `start`, with nothing
    /// left over from earlier runs.
    pub fn checkout_fresh(&self, branch: &str, start: &str) -> Result<()> {
        self.restore_pointer()?;
        self.git(&["fetch", "--quiet", "--prune", "origin"])?;
        self.git(&["checkout", "--quiet", "--force", "-B", branch, start])?;
        self.git(&["reset", "--quiet", "--hard", start])?;
        self.git(&["clean", "-fdxq"])?;
        self.restore_pointer()
    }

    /// Remove everything git does not track, ignored files included: build
    /// output, installed dependencies, anything else left lying around.
    /// Staged changes are tracked, so they stay.
    pub fn clean_untracked(&self) -> Result<()> {
        self.git(&["clean", "-fdxq"])?;
        self.restore_pointer()
    }

    /// Fetch a pull request's head and return a ref naming it.
    pub fn fetch_pr(&self, number: u64) -> Result<String> {
        let local = format!("refs/clank/pr-{number}");
        self.git(&["fetch", "--quiet", "--force", "origin", &format!("pull/{number}/head:{local}")])?;
        Ok(local)
    }

    /// Stage everything the agent left behind and describe it.
    pub fn stage_all(&self) -> Result<Vec<Change>> {
        self.restore_pointer()?;
        self.git(&["add", "-A", "--", "."])?;
        let numstat = self.git(&["diff", "--cached", "--no-renames", "--numstat", "-z"])?;
        let raw = self.git(&["diff", "--cached", "--no-renames", "--raw", "-z"])?;

        // --raw -z: ":<old mode> <new mode> <old sha> <new sha> <status>\0<path>\0"
        let mut special = std::collections::HashSet::new();
        let mut fields = raw.split('\0');
        while let (Some(meta), Some(path)) = (fields.next(), fields.next()) {
            let new_mode = meta.split(' ').nth(1).unwrap_or_default();
            if new_mode == "120000" || new_mode == "160000" {
                special.insert(path.to_string());
            }
        }

        let mut changes = Vec::new();
        for record in numstat.split('\0').filter(|r| !r.is_empty()) {
            let mut parts = record.splitn(3, '\t');
            let (Some(a), Some(d), Some(path)) = (parts.next(), parts.next(), parts.next()) else {
                continue;
            };
            changes.push(Change {
                path: path.to_string(),
                added: a.parse().unwrap_or(0),
                deleted: d.parse().unwrap_or(0),
                binary: a == "-",
                special: special.contains(path),
            });
        }
        Ok(changes)
    }

    /// Commit what is staged. Falls back to a GitHub noreply identity when
    /// the donor has no git identity configured.
    pub fn commit(&self, message: &str, donor: &str) -> Result<()> {
        let name = format!("user.name={donor}");
        let email = format!("user.email={donor}@users.noreply.github.com");
        let mut args = Vec::new();
        if self.git(&["config", "user.email"]).map(|e| e.trim().is_empty()).unwrap_or(true) {
            args.extend(["-c", name.as_str(), "-c", email.as_str()]);
        }
        args.extend(["commit", "--quiet", "--no-verify", "-m", message]);
        self.git(&args)?;
        Ok(())
    }

    pub fn push(&self, url: &str, branch: &str, with_gh_auth: bool) -> Result<()> {
        let refspec = format!("refs/heads/{branch}:refs/heads/{branch}");
        let mut args = Vec::new();
        if with_gh_auth {
            // Use the donor's gh login for this push only, whatever helper is configured.
            args.extend(["-c", "credential.helper=", "-c", "credential.helper=!gh auth git-credential"]);
        }
        args.extend(["push", "--quiet", url, refspec.as_str()]);
        self.git(&args)?;
        Ok(())
    }

    pub fn has_branch(&self, branch: &str) -> bool {
        self.git(&["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")]).is_ok()
    }
}
