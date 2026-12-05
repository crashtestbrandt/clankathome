//! The project manifest: how maintainers opt in and say what they want.
//!
//! Parsing is strict on purpose. A client that cannot fully understand a
//! manifest must skip the project, because silently ignoring a field it does
//! not know could mean ignoring a limit the maintainers set.

use anyhow::{Context, Result, bail};
use globset::{Glob, GlobSet, GlobSetBuilder};
use serde::Deserialize;

use crate::types::WorkKind;

pub const SCHEMA: u32 = 1;

/// Where a manifest may live in a project's default branch, in lookup order.
pub const MANIFEST_PATHS: [&str; 2] = [".github/clank.toml", "clank.toml"];

/// Paths no donated change may touch, whatever the manifest says: CI
/// definitions (which run with the project's secrets) and the manifest itself.
pub const ALWAYS_DENIED: [&str; 4] = [".github/workflows/**", ".github/actions/**", ".github/clank.toml", "clank.toml"];

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub schema: u32,
    #[serde(default)]
    pub project: Project,
    #[serde(default)]
    pub policy: Policy,
    #[serde(default)]
    pub agent: AgentHints,
    #[serde(default)]
    pub paths: Paths,
    #[serde(default)]
    pub work: Work,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    pub summary: Option<String>,
    pub contact: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Policy {
    /// Open donated pull requests allowed at once, across all donors.
    pub max_open_prs: u32,
    /// How long a claim holds an issue before other donors may take it.
    pub claim_ttl_hours: u32,
    /// Attempts allowed per issue and work kind, counting abandoned ones.
    pub max_attempts: u32,
    /// Agent kinds the project accepts. Empty means any.
    pub agents: Vec<String>,
}

impl Default for Policy {
    fn default() -> Self {
        Policy { max_open_prs: 3, claim_ttl_hours: 24, max_attempts: 2, agents: Vec::new() }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct AgentHints {
    /// Guidance from the maintainers, passed to the agent with every unit.
    pub instructions: Option<String>,
    /// Pre-work: commands that prepare a fresh checkout (install dependencies,
    /// generate code). Run inside the sandbox before anything else.
    pub setup: Vec<String>,
    /// Post-work: commands that must pass before a fix is proposed. Run
    /// inside the sandbox, and reported one by one.
    pub check: Vec<String>,
    /// Domains the build and tests need (package registries, typically).
    pub network: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Paths {
    /// Globs that donated changes must not touch.
    pub deny: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Work {
    pub fix: Option<FixWork>,
    pub triage: Option<LabelWork>,
    pub review: Option<LabelWork>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct FixWork {
    pub label: Option<String>,
    pub max_diff_lines: u32,
    pub draft: bool,
}

impl Default for FixWork {
    fn default() -> Self {
        FixWork { label: None, max_diff_lines: 500, draft: true }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct LabelWork {
    pub label: Option<String>,
}

fn valid_label(l: &str) -> bool {
    !l.trim().is_empty() && l.len() <= 50 && !l.chars().any(|c| c.is_control() || c == ',')
}

fn valid_domain(d: &str) -> bool {
    let d = d.strip_prefix("*.").unwrap_or(d);
    !d.is_empty()
        && d.len() <= 253
        && d.contains('.')
        && d.split('.').all(|p| {
            !p.is_empty()
                && !p.starts_with('-')
                && !p.ends_with('-')
                && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
}

impl Manifest {
    /// Parse and validate. Any error means the project must be skipped.
    pub fn parse(text: &str) -> Result<Manifest> {
        let m: Manifest = toml::from_str(text).context("manifest is not valid")?;
        m.validate()?;
        Ok(m)
    }

    fn validate(&self) -> Result<()> {
        if self.schema != SCHEMA {
            bail!("manifest schema {} is not supported (this client understands {SCHEMA})", self.schema);
        }
        let p = &self.policy;
        if !(1..=168).contains(&p.claim_ttl_hours) {
            bail!("policy.claim_ttl_hours must be between 1 and 168");
        }
        if p.max_attempts == 0 {
            bail!("policy.max_attempts must be at least 1");
        }
        for kind in WorkKind::ALL {
            if let Some(label) = self.label(kind)
                && !valid_label(&label)
            {
                bail!("work.{kind}.label `{label}` is not a usable label name");
            }
        }
        if let Some(fix) = &self.work.fix
            && fix.max_diff_lines == 0
        {
            bail!("work.fix.max_diff_lines must be at least 1");
        }
        for d in &self.agent.network {
            if !valid_domain(d) {
                bail!("agent.network entry `{d}` is not a domain name");
            }
        }
        for c in self.agent.setup.iter().chain(&self.agent.check) {
            if c.trim().is_empty() || c.contains('\n') {
                bail!("agent.setup and agent.check entries must be single-line commands");
            }
        }
        if self.agent.instructions.as_deref().is_some_and(|i| i.len() > 8000) {
            bail!("agent.instructions is longer than 8000 characters");
        }
        self.path_rules()?;
        Ok(())
    }

    /// The label that marks work of this kind, or None if the kind is off.
    pub fn label(&self, kind: WorkKind) -> Option<String> {
        let (enabled, label) = match kind {
            WorkKind::Fix => (self.work.fix.is_some(), self.work.fix.as_ref().and_then(|w| w.label.clone())),
            WorkKind::Triage => (self.work.triage.is_some(), self.work.triage.as_ref().and_then(|w| w.label.clone())),
            WorkKind::Review => (self.work.review.is_some(), self.work.review.as_ref().and_then(|w| w.label.clone())),
        };
        enabled.then(|| label.unwrap_or_else(|| format!("clank:{kind}")))
    }

    pub fn enabled_kinds(&self) -> Vec<WorkKind> {
        WorkKind::ALL.into_iter().filter(|k| self.label(*k).is_some()).collect()
    }

    pub fn accepts_agent(&self, kind: &str) -> bool {
        self.policy.agents.is_empty() || self.policy.agents.iter().any(|a| a == kind)
    }

    pub fn path_rules(&self) -> Result<PathRules> {
        let mut b = GlobSetBuilder::new();
        let mut patterns = Vec::new();
        for pat in ALWAYS_DENIED.iter().copied().chain(self.paths.deny.iter().map(String::as_str)) {
            b.add(Glob::new(pat).with_context(|| format!("paths.deny entry `{pat}` is not a valid glob"))?);
            patterns.push(pat.to_string());
        }
        Ok(PathRules { set: b.build()?, patterns })
    }
}

/// Compiled deny list for a project.
#[derive(Debug, Clone)]
pub struct PathRules {
    set: GlobSet,
    pub patterns: Vec<String>,
}

impl PathRules {
    pub fn is_denied(&self, path: &str) -> bool {
        self.set.is_match(path)
    }
}

/// A commented starter manifest for `clank manifest init`.
pub const STARTER: &str = r#"# clank@home project manifest.
# Commit this as .github/clank.toml (or clank.toml) on your default branch to
# opt in. Delete it to opt out: clients re-read it before every unit of work.
# To be found by donors who have not listed you, also add the GitHub topic
# `clankathome` to the repository.
schema = 1

[project]
summary = "One line about what this project is"
contact = "@your-handle"          # who to ask about donated work here

[policy]
max_open_prs = 3                  # open donated PRs at once, across all donors
claim_ttl_hours = 24              # how long one donor may hold an issue
max_attempts = 2                  # attempts per issue, including abandoned ones
agents = []                       # e.g. ["claude"]; empty accepts any agent

[agent]
# Guidance handed to the agent with every unit of work.
instructions = """
Keep changes minimal. Match the existing code style.
"""
# Pre-work: download everything the build needs. This is the only step with a
# network; the agent and the checks run without one.
setup = ["cargo fetch --locked"]
# Post-work: every one of these must pass, built from clean, before a fix is proposed.
check = ["cargo test --locked"]
# Hosts setup downloads from. Donors only allow well-known package registries.
# Run `clank manifest try owner/name` to see whether this all works.
network = ["crates.io", "static.crates.io", "index.crates.io"]

[paths]
# Globs donated changes may not touch. CI workflows and this file are always denied.
deny = ["Cargo.lock"]

# Each [work.*] table you include turns that kind of work on.
# Apply the label to an issue or PR to offer it to donors.

[work.fix]                        # labeled issue -> draft pull request
label = "clank:fix"
max_diff_lines = 500
draft = true

[work.triage]                     # labeled bug report -> reproduction report comment
label = "clank:triage"

[work.review]                     # labeled pull request -> review comment
label = "clank:review"
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_example_file_is_the_starter() {
        assert_eq!(include_str!("../examples/clank.toml"), STARTER, "regenerate with `clank manifest init`");
    }

    #[test]
    fn starter_manifest_is_valid() {
        let m = Manifest::parse(STARTER).unwrap();
        assert_eq!(m.enabled_kinds(), WorkKind::ALL.to_vec());
        assert_eq!(m.label(WorkKind::Fix).as_deref(), Some("clank:fix"));
    }

    #[test]
    fn empty_work_table_enables_with_defaults() {
        let m = Manifest::parse("schema = 1\n[work.triage]\n").unwrap();
        assert_eq!(m.enabled_kinds(), vec![WorkKind::Triage]);
        assert_eq!(m.label(WorkKind::Triage).as_deref(), Some("clank:triage"));
        assert_eq!(m.label(WorkKind::Fix), None);
    }

    #[test]
    fn unknown_fields_and_schemas_are_rejected() {
        assert!(Manifest::parse("schema = 1\n[policy]\nmax_open_pr = 1\n").is_err());
        assert!(Manifest::parse("schema = 2\n").is_err());
        assert!(Manifest::parse("schema = 1\n[agent]\nnetwork = [\"http://x\"]\n").is_err());
    }

    #[test]
    fn workflows_are_always_denied() {
        let m = Manifest::parse("schema = 1\n[paths]\ndeny = [\"docs/**\"]\n").unwrap();
        let rules = m.path_rules().unwrap();
        assert!(rules.is_denied(".github/workflows/ci.yml"));
        assert!(rules.is_denied("docs/a/b.md"));
        assert!(rules.is_denied("clank.toml"));
        assert!(!rules.is_denied("src/lib.rs"));
    }
}
