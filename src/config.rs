//! Donor configuration: what to donate, when, and to whom.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::budget::Window;
use crate::types::{RepoId, WorkKind};

/// How far the client may go without a person looking at the result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    /// Post nothing. Results are written to the outbox for inspection only.
    #[default]
    DryRun,
    /// Claim work publicly, but hold each result until `clank outbox submit`.
    Queue,
    /// Claim and post results unattended.
    Auto,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub mode: Mode,
    /// The one agent to drive, when `agents` names none.
    pub agent: AgentCfg,
    /// Agents to drive, by a name of the donor's choosing. Each is a
    /// subscription to donate from, with usage of its own. When this is
    /// empty, `agent` is the only one.
    #[serde(deserialize_with = "named_agents")]
    pub agents: BTreeMap<String, AgentCfg>,
    pub budget: BudgetCfg,
    pub headroom: HeadroomCfg,
    pub work: WorkCfg,
    pub sandbox: SandboxCfg,
    pub projects: ProjectsCfg,
    pub discover: DiscoverCfg,
    /// Per-project overrides, keyed by `owner/name`.
    pub project: BTreeMap<String, ProjectOverride>,
}

/// The GitHub topic a project adds to be found by any donor.
pub const DEFAULT_TOPIC: &str = "clankathome";

/// Finding projects nobody listed: public repositories that carry a topic.
///
/// A topic is only a way to be found. A discovered project still needs a
/// valid manifest, and because nobody vetted it, its results are never posted
/// unattended unless the donor says so for that project by name.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct DiscoverCfg {
    pub enabled: bool,
    /// Topics to scan. Add narrower ones for a tailored pool.
    pub topics: Vec<String>,
    /// Ignore repositories with fewer stars: a cheap filter against throwaways.
    pub min_stars: u32,
    /// Most repositories to take per topic.
    pub limit: u32,
}

impl Default for DiscoverCfg {
    fn default() -> Self {
        DiscoverCfg { enabled: false, topics: vec![DEFAULT_TOPIC.to_string()], min_stars: 10, limit: 30 }
    }
}

/// What a donor wants to do differently for one project.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ProjectOverride {
    /// Kinds of work to offer this project, instead of `work.kinds`.
    pub kinds: Option<Vec<WorkKind>>,
    /// How much supervision this project's results get, instead of `mode`.
    pub mode: Option<Mode>,
    /// A cap on units for this project alone, within the overall budget.
    pub max_units_per_week: Option<u32>,
    /// The agents, by name, that may work on this project, instead of all.
    pub agents: Option<Vec<String>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct AgentCfg {
    /// `claude`, `codex`, or `command`.
    pub kind: String,
    /// The model to ask the agent CLI for. Unset means clank's default for
    /// that agent, the tier below its most capable. `"cli"` means whatever
    /// the CLI itself would pick.
    pub model: Option<String>,
    pub timeout_minutes: u64,
    pub max_turns: u32,
    /// For `kind = "command"`: argv of a program that reads the prompt on
    /// stdin, works in the current directory, and prints its final answer.
    pub command: Vec<String>,
    /// Extra environment variables to pass through to the agent.
    pub env_passthrough: Vec<String>,
    /// Variables to set for the agent. This is how two agents of one kind
    /// use different accounts: point each at its own login directory with
    /// `CLAUDE_CONFIG_DIR` or `CODEX_HOME`.
    pub env: BTreeMap<String, String>,
}

/// Read `[agents.<name>]` tables. An agent's `kind` defaults to its name, so
/// `[agents.codex]` needs nothing inside it.
fn named_agents<'de, D: serde::Deserializer<'de>>(d: D) -> Result<BTreeMap<String, AgentCfg>, D::Error> {
    use serde::de::Error;
    let raw = BTreeMap::<String, toml::Table>::deserialize(d)?;
    raw.into_iter()
        .map(|(name, mut table)| {
            table.entry("kind").or_insert_with(|| toml::Value::String(name.clone()));
            let agent = table.try_into::<AgentCfg>().map_err(|e| D::Error::custom(format!("[agents.{name}]: {e}")))?;
            Ok((name, agent))
        })
        .collect()
}

/// The model clank asks for when the config names none: one tier below the
/// agent's most capable. Donated work is mostly small and well-scoped, and
/// the top tier spends an allowance fastest.
///
/// Claude Code's `opus` alias follows new releases. Codex has no alias, so
/// its entry is a model name and has to be revised when the lineup changes.
pub fn default_model(agent_kind: &str) -> Option<&'static str> {
    match agent_kind {
        "claude" => Some("opus"),
        "codex" => Some("gpt-6.2-sol"),
        _ => None,
    }
}

impl AgentCfg {
    /// The model to pass to the agent CLI, or `None` to pass nothing.
    pub fn resolved_model(&self) -> Option<String> {
        match self.model.as_deref() {
            Some("cli") => None,
            Some(m) => Some(m.to_string()),
            None => default_model(&self.kind).map(str::to_string),
        }
    }
}

impl Default for AgentCfg {
    fn default() -> Self {
        AgentCfg {
            kind: "claude".into(),
            model: None,
            timeout_minutes: 30,
            max_turns: 80,
            command: Vec::new(),
            env: BTreeMap::new(),
            env_passthrough: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct BudgetCfg {
    pub max_units_per_day: u32,
    pub max_units_per_week: u32,
    /// Local-time windows in which donating is allowed, e.g.
    /// `"22:00-07:00"` or `"sat,sun 00:00-24:00"`. Empty means any time.
    pub windows: Vec<String>,
    /// How long the daemon sleeps when there is nothing to do.
    pub poll_minutes: u64,
}

impl Default for BudgetCfg {
    fn default() -> Self {
        BudgetCfg { max_units_per_day: 3, max_units_per_week: 12, windows: Vec::new(), poll_minutes: 20 }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct HeadroomCfg {
    /// Ask the agent CLI how much of the subscription is used before donating.
    pub enabled: bool,
    /// Refuse to donate when usage cannot be read.
    pub require: bool,
    /// Fraction of the weekly allowance to keep clear of the usage pace line.
    pub reserve: f64,
    /// Do not start a unit when a short (hours-long) window is fuller than this.
    pub max_short_window: f64,
}

impl Default for HeadroomCfg {
    fn default() -> Self {
        HeadroomCfg { enabled: true, require: false, reserve: 0.15, max_short_window: 0.5 }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct WorkCfg {
    /// The kinds of work this donor is willing to do.
    pub kinds: Vec<WorkKind>,
}

impl Default for WorkCfg {
    fn default() -> Self {
        WorkCfg { kinds: WorkKind::ALL.to_vec() }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SandboxCfg {
    /// Domains a project may ask the sandbox to reach. A manifest's request
    /// is intersected with this list; anything else is dropped.
    pub allowed_domains: Vec<String>,
    /// Domains allowed on top of `allowed_domains`, so one can be added
    /// without restating the defaults.
    pub extra_domains: Vec<String>,
    /// Let a project's commands connect to the loopback interface, which
    /// test suites that start a local server need. On macOS that is this
    /// machine's loopback, so they could also reach anything else serving
    /// on it; on Linux the sandbox has its own.
    pub loopback: bool,
    /// Extra paths the agent's shell must not read.
    pub deny_read: Vec<String>,
    /// Re-run a project's checks in clank's own sandbox after the agent
    /// finishes, and refuse a fix whose checks do not pass there.
    pub verify: bool,
    /// How long all of a project's checks may take when re-run. This is a
    /// build from clean, so allow for a full compile.
    pub verify_timeout_minutes: u64,
    /// How long all of a project's setup commands may take.
    pub setup_timeout_minutes: u64,
}

pub const DEFAULT_ALLOWED_DOMAINS: [&str; 14] = [
    "crates.io",
    "static.crates.io",
    "index.crates.io",
    "registry.npmjs.org",
    "pypi.org",
    "files.pythonhosted.org",
    "proxy.golang.org",
    "sum.golang.org",
    "rubygems.org",
    "repo.maven.apache.org",
    "hex.pm",
    "repo.hex.pm",
    "builds.hex.pm",
    "api.nuget.org",
];

pub const DEFAULT_DENY_READ: [&str; 10] = [
    "~/.ssh",
    "~/.aws",
    "~/.gnupg",
    "~/.config/gh",
    "~/.netrc",
    "~/.docker",
    "~/.kube",
    "~/.npmrc",
    "~/.cargo/credentials.toml",
    "~/.config/gcloud",
];

impl Default for SandboxCfg {
    fn default() -> Self {
        SandboxCfg {
            allowed_domains: DEFAULT_ALLOWED_DOMAINS.iter().map(|s| s.to_string()).collect(),
            extra_domains: Vec::new(),
            loopback: false,
            deny_read: Vec::new(),
            verify: true,
            verify_timeout_minutes: 30,
            setup_timeout_minutes: 15,
        }
    }
}

impl SandboxCfg {
    /// The domains a project asked for that this donor permits.
    pub fn permitted<'a>(&self, requested: &'a [String]) -> (Vec<String>, Vec<&'a str>) {
        let mut allowed = Vec::new();
        let mut dropped = Vec::new();
        for d in requested {
            if self.allowed_domains.iter().chain(&self.extra_domains).any(|a| a == d) {
                allowed.push(d.clone());
            } else {
                dropped.push(d.as_str());
            }
        }
        (allowed, dropped)
    }

    pub fn deny_read_paths(&self) -> Vec<String> {
        DEFAULT_DENY_READ.iter().map(|s| s.to_string()).chain(self.deny_read.iter().cloned()).collect()
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ProjectsCfg {
    /// Projects chosen by the donor. Served before registry projects.
    pub repos: Vec<RepoId>,
    /// Curated lists: a local file, or `github:owner/repo[/path/to/registry.toml]`.
    pub registries: Vec<String>,
    /// Only take registry projects carrying at least one of these tags.
    pub tags: Vec<String>,
}

impl Config {
    pub fn load(path: &Path) -> Result<Config> {
        if !path.exists() {
            bail!("no config at {} (run `clank init` to write one)", path.display());
        }
        let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        Self::parse(&text).with_context(|| format!("in {}", path.display()))
    }

    pub fn parse(text: &str) -> Result<Config> {
        let cfg: Config = toml::from_str(text)?;
        cfg.validate()?;
        Ok(cfg)
    }

    /// Validate a config that was built in code rather than parsed.
    pub fn validated(cfg: Config) -> Result<Config> {
        cfg.validate()?;
        Ok(cfg)
    }

    /// The agents to drive, each with its name. Never empty.
    pub fn team(&self) -> Vec<(String, AgentCfg)> {
        if self.agents.is_empty() {
            vec![(self.agent.kind.clone(), self.agent.clone())]
        } else {
            self.agents.iter().map(|(name, agent)| (name.clone(), agent.clone())).collect()
        }
    }

    /// Whether the agent called `name` may work on `repo`.
    /// The kind of the first agent, for questions that need one answer.
    pub fn first_kind(&self) -> String {
        self.team().remove(0).1.kind
    }

    pub fn agent_may_work(&self, name: &str, repo: &RepoId) -> bool {
        self.overrides(repo).and_then(|o| o.agents.as_ref()).is_none_or(|allowed| allowed.iter().any(|a| a == name))
    }

    fn validate(&self) -> Result<()> {
        let team = self.team();
        for (name, agent) in &team {
            let at = if self.agents.is_empty() { "agent".to_string() } else { format!("agents.{name}") };
            if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
                bail!("[agents.{name}]: a name is letters, digits, hyphens and underscores");
            }
            match agent.kind.as_str() {
                "claude" | "codex" => {}
                "command" if !agent.command.is_empty() => {}
                "command" => bail!("{at}.kind = \"command\" needs {at}.command"),
                other => bail!("{at}.kind `{other}` is not one of claude, codex, command"),
            }
            if agent.timeout_minutes == 0 {
                bail!("{at}.timeout_minutes must be at least 1");
            }
        }
        // Two agents of one kind on one login would draw on one allowance
        // while clank counted two.
        for (i, (name, agent)) in team.iter().enumerate() {
            if let Some((other, _)) =
                team[..i].iter().find(|(_, a)| a.kind == agent.kind && a.kind != "command" && a.env == agent.env)
            {
                bail!(
                    "[agents.{name}] and [agents.{other}] are both `{}` on the same account: give one an `env` that points at another login",
                    agent.kind
                );
            }
        }
        for (repo, o) in &self.project {
            for a in o.agents.iter().flatten() {
                if !team.iter().any(|(name, _)| name == a) {
                    bail!("[project.\"{repo}\"] names agent `{a}`, which is not configured");
                }
            }
        }
        self.windows()?;
        for (name, v) in [("reserve", self.headroom.reserve), ("max_short_window", self.headroom.max_short_window)] {
            if !(0.0..=1.0).contains(&v) {
                bail!("headroom.{name} must be between 0 and 1");
            }
        }
        if self.work.kinds.is_empty() {
            bail!("work.kinds is empty: nothing to donate to");
        }
        for t in &self.discover.topics {
            if t.is_empty() || !t.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
                bail!("discover.topics entry `{t}` is not a GitHub topic (lowercase letters, digits and hyphens)");
            }
        }
        for key in self.project.keys() {
            key.parse::<RepoId>().with_context(|| format!("[project.\"{key}\"]"))?;
        }
        Ok(())
    }

    fn overrides(&self, repo: &RepoId) -> Option<&ProjectOverride> {
        self.project.get(&repo.to_string())
    }

    /// The kinds of work this donor offers `repo`.
    pub fn kinds_for(&self, repo: &RepoId) -> Vec<WorkKind> {
        self.overrides(repo).and_then(|o| o.kinds.clone()).unwrap_or_else(|| self.work.kinds.clone())
    }

    /// How results for `repo` are handled. A project found by topic search
    /// is held to `queue` at most, unless it has a mode of its own.
    pub fn mode_for(&self, repo: &RepoId, discovered: bool) -> Mode {
        match self.overrides(repo).and_then(|o| o.mode) {
            Some(explicit) => explicit,
            None if discovered && self.mode == Mode::Auto => Mode::Queue,
            None => self.mode,
        }
    }

    pub fn weekly_cap_for(&self, repo: &RepoId) -> Option<u32> {
        self.overrides(repo).and_then(|o| o.max_units_per_week)
    }

    pub fn windows(&self) -> Result<Vec<Window>> {
        self.budget.windows.iter().map(|w| Window::parse(w)).collect()
    }
}

/// Where config, the ledger, workspaces and the outbox live.
pub fn clank_home(explicit: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(p) = explicit {
        return Ok(p);
    }
    if let Some(p) = std::env::var_os("CLANK_HOME") {
        return Ok(PathBuf::from(p));
    }
    let home = std::env::var_os("HOME").context("HOME is not set")?;
    Ok(PathBuf::from(home).join(".clankathome"))
}

/// The config written by `clank init`.
pub fn starter(agent_kind: &str) -> String {
    let other_kind = if agent_kind == "codex" { "claude" } else { "codex" };
    format!(
        r#"# clank@home donor configuration.

# How far clank may go without you looking:
#   "dry-run"  post nothing; results land in the outbox for inspection only
#   "queue"    claim work publicly, hold results until `clank outbox submit <id>`
#   "auto"     claim and post results unattended
mode = "dry-run"

# The agents to donate from. Each table is one subscription, with usage of
# its own; add a table to donate from another. The name after the dot is
# yours to choose, and is the agent's kind unless `kind` says otherwise.
[agents.{agent_kind}]
# kind = "{agent_kind}"           # "claude", "codex", or "command"
# model = "sonnet"            # unset: one tier below the agent's best (claude: opus,
                              # codex: gpt-6.2-sol). "cli": the CLI's own default.
timeout_minutes = 30

# [agents.{other_kind}]
#
# A second account of the same kind needs its own login directory:
# [agents.work-claude]
# kind = "claude"
# env = {{ CLAUDE_CONFIG_DIR = "/path/to/that/login" }}

[budget]
max_units_per_day = 3
max_units_per_week = 12
# Local-time windows when donating is allowed; empty means any time.
# windows = ["22:00-07:00", "sat,sun 00:00-24:00"]
windows = []

[headroom]
# "Leftover" means: weekly usage is at least `reserve` below the pace that
# would spend the allowance exactly at reset, and the short window is under
# `max_short_window` so you are never locked out when you sit down to work.
enabled = true
reserve = 0.15
max_short_window = 0.5
require = false               # true: never donate when usage can't be read

[work]
kinds = ["fix", "triage", "review"]

[sandbox]
# After the agent finishes a fix, rebuild it from clean in clank's own sandbox
# (no network, writes confined to the checkout), re-run the project's checks,
# and refuse the fix unless they pass.
verify = true
# A project's setup may download from the common package registries. To let
# projects that ask for it reach other hosts while fetching, list them here.
# The agent itself never gets a network.
extra_domains = []            # e.g. ["github.com"] for git dependencies
# Some test suites start a server and connect to it. On macOS, allowing that
# also lets a project's commands reach anything else listening on this
# machine (a development database, say). Linux needs no setting.
loopback = false

[projects]
# Projects you choose. Each must have opted in with a clank.toml manifest.
repos = []
# Curated lists: a local registry.toml or "github:owner/repo".
registries = []
tags = []                     # only take registry projects with one of these tags

[discover]
# Also find projects nobody listed: public repos carrying a GitHub topic.
# They still need a valid manifest, are tried after your picks and registries,
# and are never posted unattended unless you give them a mode by name below.
enabled = false
topics = ["clankathome"]      # add narrower topics for a tailored pool
min_stars = 10

# Treat one project differently. Anything left out falls back to the settings above.
# [project."owner/name"]
# kinds = ["triage"]          # only reproduce bugs for this one
# mode = "auto"               # trust it enough to post unattended
# max_units_per_week = 2
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_model_is_one_tier_below_the_best() {
        let mut agent = AgentCfg::default();
        assert_eq!(agent.resolved_model().as_deref(), Some("opus"));
        agent.kind = "codex".into();
        assert_eq!(agent.resolved_model().as_deref(), Some("gpt-6.2-sol"));
        agent.model = Some("gpt-6-luna".into());
        assert_eq!(agent.resolved_model().as_deref(), Some("gpt-6-luna"), "a named model wins");
        agent.model = Some("cli".into());
        assert_eq!(agent.resolved_model(), None, "`cli` leaves the choice to the CLI");
        agent = AgentCfg { kind: "command".into(), ..AgentCfg::default() };
        assert_eq!(agent.resolved_model(), None);
    }

    #[test]
    fn several_agents_are_named_tables() {
        let cfg = Config::parse(
            r#"
            [agents.claude]
            [agents.codex]
            model = "gpt-6-luna"
            [agents.work-claude]
            kind = "claude"
            env = { CLAUDE_CONFIG_DIR = "/home/ada/.claude-work" }
            [project."a/b"]
            agents = ["codex"]
            "#,
        )
        .unwrap();
        let team = cfg.team();
        assert_eq!(
            team.iter().map(|(n, a)| (n.as_str(), a.kind.as_str())).collect::<Vec<_>>(),
            [("claude", "claude"), ("codex", "codex"), ("work-claude", "claude")]
        );
        assert_eq!(team[1].1.resolved_model().as_deref(), Some("gpt-6-luna"));
        let repo: RepoId = "a/b".parse().unwrap();
        assert!(cfg.agent_may_work("codex", &repo) && !cfg.agent_may_work("claude", &repo));
        assert!(cfg.agent_may_work("claude", &"c/d".parse().unwrap()));

        // With no [agents] tables, [agent] is the team.
        assert_eq!(Config::default().team().len(), 1);
        // Two agents on one login would spend one allowance twice.
        let same = Config::parse("[agents.a]\nkind = \"claude\"\n[agents.b]\nkind = \"claude\"\n").unwrap_err();
        assert!(format!("{same:#}").contains("same account"), "{same:#}");
        assert!(Config::parse("[agents.x]\nkind = \"nope\"\n").is_err());
        assert!(Config::parse("[project.\"a/b\"]\nagents = [\"ghost\"]\n").is_err());
    }

    #[test]
    fn starter_config_parses_and_defaults_to_dry_run() {
        for kind in ["claude", "codex"] {
            let cfg = Config::parse(&starter(kind)).unwrap();
            assert_eq!(cfg.mode, Mode::DryRun);
            let team = cfg.team();
            assert_eq!(team.len(), 1, "one agent, and the commented example stays a comment");
            assert_eq!((team[0].0.as_str(), team[0].1.kind.as_str()), (kind, kind));
        }
        assert_eq!(Config::parse("").unwrap().mode, Mode::DryRun);
    }

    #[test]
    fn project_overrides_fall_back_to_the_defaults() {
        let cfg = Config::parse(
            "mode = \"queue\"\n[project.\"a/b\"]\nkinds = [\"triage\"]\nmode = \"auto\"\nmax_units_per_week = 2\n",
        )
        .unwrap();
        let (special, other): (RepoId, RepoId) = ("a/b".parse().unwrap(), "c/d".parse().unwrap());
        assert_eq!(cfg.kinds_for(&special), vec![WorkKind::Triage]);
        assert_eq!(cfg.mode_for(&special, false), Mode::Auto);
        assert_eq!(cfg.weekly_cap_for(&special), Some(2));
        assert_eq!(cfg.kinds_for(&other), WorkKind::ALL.to_vec());
        assert_eq!(cfg.mode_for(&other, false), Mode::Queue);
        assert_eq!(cfg.weekly_cap_for(&other), None);
        assert!(Config::parse("[project.\"not a repo\"]\n").is_err());
    }

    #[test]
    fn discovered_projects_are_never_posted_unattended_by_default() {
        let cfg = Config::parse("mode = \"auto\"\n[project.\"trusted/one\"]\nmode = \"auto\"\n").unwrap();
        let (found, trusted): (RepoId, RepoId) = ("random/repo".parse().unwrap(), "trusted/one".parse().unwrap());
        assert_eq!(cfg.mode_for(&found, false), Mode::Auto, "a picked or listed project follows the global mode");
        assert_eq!(cfg.mode_for(&found, true), Mode::Queue, "a discovered one is held for review");
        assert_eq!(cfg.mode_for(&trusted, true), Mode::Auto, "unless the donor named it");
        assert_eq!(Config::default().discover.topics, [DEFAULT_TOPIC]);
        assert!(!Config::default().discover.enabled);
        assert!(Config::parse("[discover]\ntopics = [\"Not A Topic\"]\n").is_err());
    }

    #[test]
    fn bad_values_are_rejected() {
        assert!(Config::parse("[agent]\nkind = \"gpt\"\n").is_err());
        assert!(Config::parse("[agent]\nkind = \"command\"\n").is_err());
        assert!(Config::parse("[budget]\nwindows = [\"25:00-01:00\"]\n").is_err());
        assert!(Config::parse("[headroom]\nreserve = 2.0\n").is_err());
    }

    #[test]
    fn manifest_domains_are_intersected_with_the_donor_list() {
        let s = SandboxCfg::default();
        let req = vec!["crates.io".to_string(), "evil.example".to_string()];
        let (ok, dropped) = s.permitted(&req);
        assert_eq!(ok, vec!["crates.io"]);
        assert_eq!(dropped, vec!["evil.example"]);
    }
}
