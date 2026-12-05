//! Adapters for the donor's own agent CLIs.
//!
//! Each adapter runs the CLI headless inside its sandbox, with a scrubbed
//! environment, none of the donor's personal agent configuration (MCP servers,
//! hooks, memory), and no way to answer a permission prompt.

use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use chrono::{DateTime, TimeZone, Utc};
use serde_json::{Value, json};

use crate::budget::{Headroom, LimitWindow};
use crate::config::{AgentCfg, SandboxCfg};

pub struct AgentRequest<'a> {
    pub prompt: &'a str,
    pub workdir: &'a Path,
    /// Domains the sandbox may reach, already filtered by the donor's list.
    pub network: &'a [String],
    /// Extra environment for the agent and the tools it drives, such as
    /// where fetched dependencies are.
    pub env: &'a [(String, String)],
    /// Transcript of the run, kept for the donor to inspect.
    pub log: &'a Path,
}

#[derive(Debug, Default)]
pub struct AgentRun {
    pub ok: bool,
    pub final_text: String,
    pub error: Option<String>,
    pub cost_usd: Option<f64>,
    pub headroom: Option<Headroom>,
    pub duration: Duration,
}

pub trait Agent: Send + Sync {
    /// What the donor calls this agent. Two agents of one kind have
    /// different names.
    fn name(&self) -> &str;
    fn kind(&self) -> &str;
    fn run(&self, req: &AgentRequest) -> Result<AgentRun>;
    /// Current subscription usage, if this agent can report it.
    fn headroom(&self) -> Result<Option<Headroom>>;
}

/// Every agent the config names, in name order.
pub fn build_team(cfg: &crate::config::Config, home: &Path) -> Result<Vec<Box<dyn Agent>>> {
    cfg.team().iter().map(|(name, agent)| build_named(name, agent, &cfg.sandbox, home)).collect()
}

/// An agent named after its kind.
pub fn build(cfg: &AgentCfg, sandbox: &SandboxCfg, home: &Path) -> Result<Box<dyn Agent>> {
    build_named(&cfg.kind, cfg, sandbox, home)
}

pub fn build_named(name: &str, cfg: &AgentCfg, sandbox: &SandboxCfg, home: &Path) -> Result<Box<dyn Agent>> {
    let common = Common {
        name: name.to_string(),
        env: cfg.env.clone().into_iter().collect(),
        model: cfg.resolved_model(),
        timeout: Duration::from_secs(cfg.timeout_minutes * 60),
        env_passthrough: cfg.env_passthrough.clone(),
    };
    Ok(match cfg.kind.as_str() {
        "claude" => Box::new(Claude {
            common,
            max_turns: cfg.max_turns,
            deny_read: sandbox.deny_read_paths(),
            loopback: sandbox.loopback,
            probe_dir: home.join("probe").join(name),
        }),
        "codex" => Box::new(Codex { common }),
        "command" => Box::new(CommandAgent { common, argv: cfg.command.clone() }),
        other => bail!("unknown agent kind `{other}`"),
    })
}

struct Common {
    name: String,
    /// Variables set for this agent, such as the login directory of a
    /// second account.
    env: Vec<(String, String)>,
    model: Option<String>,
    timeout: Duration,
    env_passthrough: Vec<String>,
}

/// Variables an agent and the toolchains it drives need. Everything else,
/// including API keys and forge tokens, is dropped: donated work runs on the
/// subscription login the CLI already holds, and the agent gets no GitHub access.
const ENV_ALLOW: [&str; 16] = [
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "TERM",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TMPDIR",
    "CARGO_HOME",
    "RUSTUP_HOME",
    "GOPATH",
    "GOROOT",
    "JAVA_HOME",
    "CODEX_HOME",
];

impl Common {
    fn command(&self, program: &str) -> Command {
        let mut cmd = Command::new(program);
        cmd.env_clear();
        for key in ENV_ALLOW.iter().copied().chain(self.env_passthrough.iter().map(String::as_str)) {
            if let Some(v) = std::env::var_os(key) {
                cmd.env(key, v);
            }
        }
        cmd.envs(self.env.iter().map(|(k, v)| (k, v)));
        cmd
    }
}

struct ProcOutput {
    status: Option<ExitStatus>,
    timed_out: bool,
    duration: Duration,
}

/// Run a child with `input` on stdin, calling `on_line` for each stdout line.
/// Stdout is also copied to `log`; stderr goes to `<log>.stderr`.
fn run_process(
    mut cmd: Command,
    input: &str,
    timeout: Duration,
    log: &Path,
    mut on_line: impl FnMut(&str),
) -> Result<ProcOutput> {
    if let Some(dir) = log.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut log_file = File::create(log)?;
    let stderr_file = File::create(log.with_extension("stderr"))?;
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::from(stderr_file));
    let program = cmd.get_program().to_string_lossy().into_owned();
    let mut child = cmd.spawn().with_context(|| format!("could not start `{program}`"))?;
    let started = Instant::now();

    let mut stdin = child.stdin.take().expect("piped stdin");
    let input = input.to_string();
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(input.as_bytes());
    });

    let stdout = child.stdout.take().expect("piped stdout");
    let (tx, rx) = mpsc::channel::<String>();
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });

    let mut timed_out = false;
    loop {
        match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(line) => {
                let _ = writeln!(log_file, "{line}");
                on_line(&line);
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if started.elapsed() > timeout {
            timed_out = true;
            let _ = child.kill();
            break;
        }
    }
    let status = child.wait().ok();
    let _ = writer.join();
    let _ = reader.join();
    Ok(ProcOutput { status, timed_out, duration: started.elapsed() })
}

fn failure(out: &ProcOutput, log: &Path) -> Option<String> {
    if out.timed_out {
        return Some("timed out".into());
    }
    match out.status {
        Some(s) if s.success() => None,
        Some(s) => Some(format!("exited with {s}; see {}", log.with_extension("stderr").display())),
        None => Some("could not be waited on".into()),
    }
}

// ---------------------------------------------------------------- Claude Code

struct Claude {
    common: Common,
    max_turns: u32,
    deny_read: Vec<String>,
    loopback: bool,
    probe_dir: PathBuf,
}

/// Read a `rate_limit_event` from Claude Code's stream-json output.
pub fn claude_headroom(event: &Value) -> Option<Headroom> {
    let info = event.get("rate_limit_info")?;
    let mut h = Headroom {
        overage: info["isUsingOverage"].as_bool().unwrap_or(false),
        limited: info["status"].as_str().is_some_and(|s| s == "rejected"),
        windows: Vec::new(),
    };
    for (name, w) in info["unifiedWindows"].as_object().into_iter().flatten() {
        let length = if name.contains("five_hour") {
            chrono::Duration::hours(5)
        } else if name.contains("seven_day") {
            chrono::Duration::days(7)
        } else {
            continue;
        };
        let (Some(utilization), Some(resets)) = (w["utilization"].as_f64(), w["resetsAt"].as_i64()) else {
            continue;
        };
        let Some(resets_at) = Utc.timestamp_opt(resets, 0).single() else {
            continue;
        };
        h.windows.push(LimitWindow { name: name.clone(), utilization, resets_at, length });
    }
    Some(h)
}

impl Claude {
    fn base(&self) -> Command {
        let mut cmd = self.common.command("claude");
        cmd.args(["-p", "--output-format", "stream-json", "--verbose"]);
        // No CLAUDE.md, hooks, skills, plugins or MCP servers: neither the
        // donor's own nor any the checked-out repository ships.
        cmd.args(["--safe-mode", "--strict-mcp-config", "--no-session-persistence"]);
        // Nothing can answer a prompt, so anything that would ask is denied.
        cmd.args(["--permission-prompts", "none"]);
        cmd
    }

    fn collect(&self, cmd: Command, prompt: &str, timeout: Duration, log: &Path) -> Result<AgentRun> {
        let mut run = AgentRun::default();
        let mut result: Option<Value> = None;
        let out = run_process(cmd, prompt, timeout, log, |line| {
            let Ok(v) = serde_json::from_str::<Value>(line) else {
                return;
            };
            match v["type"].as_str() {
                Some("rate_limit_event") => run.headroom = claude_headroom(&v).or(run.headroom.take()),
                Some("result") => result = Some(v),
                _ => {}
            }
        })?;
        run.duration = out.duration;
        run.error = failure(&out, log);
        if let Some(r) = result {
            run.final_text = r["result"].as_str().unwrap_or_default().to_string();
            run.cost_usd = r["total_cost_usd"].as_f64();
            if r["is_error"].as_bool().unwrap_or(false) {
                let why = r["subtype"].as_str().unwrap_or("error");
                run.error = Some(format!("claude reported {why}"));
            }
        } else if run.error.is_none() {
            run.error = Some("claude produced no result".into());
        }
        run.ok = run.error.is_none();
        Ok(run)
    }
}

impl Agent for Claude {
    fn name(&self) -> &str {
        &self.common.name
    }
    fn kind(&self) -> &str {
        "claude"
    }

    fn run(&self, req: &AgentRequest) -> Result<AgentRun> {
        let settings = json!({
            // Clank writes its own disclosure; the CLI's would be a second one.
            "attribution": { "commit": "", "pr": "" },
            "sandbox": {
                "enabled": true,
                "autoAllowBashIfSandboxed": true,
                "allowUnsandboxedCommands": false,
                "network": { "allowedDomains": req.network, "allowLocalBinding": self.loopback },
                "filesystem": { "denyRead": self.deny_read },
            }
        });
        let mut cmd = self.base();
        cmd.args(["--permission-mode", "acceptEdits"]);
        cmd.args(["--tools", "Read,Edit,Write,Glob,Grep,Bash"]);
        // Shell commands are pre-approved, because nobody is there to approve
        // them and a project's checks must be runnable. What contains them is
        // the sandbox: with allowUnsandboxedCommands off, every command runs
        // inside it, confined to the work tree and the allowed domains.
        cmd.args(["--allowedTools", "Bash"]);
        cmd.args(["--settings", &settings.to_string()]);
        cmd.args(["--max-turns", &self.max_turns.to_string()]);
        if let Some(m) = &self.common.model {
            cmd.args(["--model", m]);
        }
        cmd.current_dir(req.workdir);
        cmd.envs(req.env.iter().map(|(k, v)| (k, v)));
        self.collect(cmd, req.prompt, self.common.timeout, req.log)
    }

    /// Claude Code reports usage alongside any response, so ask the cheapest
    /// model a one-word question and read the rate-limit event.
    fn headroom(&self) -> Result<Option<Headroom>> {
        std::fs::create_dir_all(&self.probe_dir)?;
        let mut cmd = self.base();
        cmd.args(["--model", "haiku", "--max-turns", "1", "--tools", ""]);
        cmd.current_dir(&self.probe_dir);
        let log = self.probe_dir.join("probe.jsonl");
        let run = self.collect(cmd, "Reply with the single word: ok", Duration::from_secs(90), &log)?;
        if let Some(e) = &run.error
            && run.headroom.is_none()
        {
            bail!("usage probe failed: {e}");
        }
        Ok(run.headroom)
    }
}

// ---------------------------------------------------------------------- Codex

struct Codex {
    common: Common,
}

fn find_key<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    match v {
        Value::Object(map) => map.get(key).or_else(|| map.values().find_map(|c| find_key(c, key))),
        Value::Array(items) => items.iter().find_map(|c| find_key(c, key)),
        _ => None,
    }
}

/// Read a `rate_limits` snapshot as Codex records it in session files.
pub fn codex_headroom(limits: &Value) -> Headroom {
    let mut h = Headroom { limited: !limits["rate_limit_reached_type"].is_null(), ..Default::default() };
    for name in ["primary", "secondary"] {
        let w = &limits[name];
        let (Some(used), Some(minutes), Some(resets)) =
            (w["used_percent"].as_f64(), w["window_minutes"].as_i64(), w["resets_at"].as_i64())
        else {
            continue;
        };
        let Some(resets_at) = Utc.timestamp_opt(resets, 0).single() else {
            continue;
        };
        h.windows.push(LimitWindow {
            name: format!("{name} ({}h)", minutes / 60),
            utilization: used / 100.0,
            resets_at,
            length: chrono::Duration::minutes(minutes),
        });
    }
    h
}

fn newest_first(dir: &Path) -> Vec<PathBuf> {
    let mut entries: Vec<PathBuf> =
        std::fs::read_dir(dir).into_iter().flatten().filter_map(|e| e.ok().map(|e| e.path())).collect();
    entries.sort();
    entries.reverse();
    entries
}

/// Session files live at `sessions/YYYY/MM/DD/rollout-<timestamp>-<id>.jsonl`,
/// so sorting names at each level finds the most recent first.
fn latest_codex_limits(sessions: &Path) -> Option<Value> {
    let mut inspected = 0;
    for year in newest_first(sessions) {
        for month in newest_first(&year) {
            for day in newest_first(&month) {
                for file in newest_first(&day) {
                    inspected += 1;
                    if inspected > 20 {
                        return None;
                    }
                    let Ok(text) = std::fs::read_to_string(&file) else {
                        continue;
                    };
                    for line in text.lines().rev().filter(|l| l.contains("\"rate_limits\"")) {
                        if let Ok(v) = serde_json::from_str::<Value>(line)
                            && let Some(limits) = find_key(&v, "rate_limits")
                            && limits.is_object()
                        {
                            return Some(limits.clone());
                        }
                    }
                }
            }
        }
    }
    None
}

impl Agent for Codex {
    fn name(&self) -> &str {
        &self.common.name
    }
    fn kind(&self) -> &str {
        "codex"
    }

    fn run(&self, req: &AgentRequest) -> Result<AgentRun> {
        let last = req.log.with_extension("last.md");
        let _ = std::fs::remove_file(&last);
        let mut cmd = self.common.command("codex");
        // workspace-write confines writes to the work tree and keeps the
        // network off. Dependencies are fetched by clank beforehand; where
        // clank has no sandbox to do that, builds that need to download
        // will fail under this adapter.
        cmd.args(["exec", "--json", "--color", "never", "--sandbox", "workspace-write"]);
        // Skip the donor's config (MCP servers, profiles) and any exec rules.
        cmd.args(["--ignore-user-config", "--ignore-rules", "--skip-git-repo-check"]);
        cmd.arg("-C").arg(req.workdir).arg("-o").arg(&last);
        if let Some(m) = &self.common.model {
            cmd.args(["-m", m]);
        }
        cmd.arg("-").current_dir(req.workdir);
        cmd.envs(req.env.iter().map(|(k, v)| (k, v)));

        let out = run_process(cmd, req.prompt, self.common.timeout, req.log, |_| {})?;
        let final_text = std::fs::read_to_string(&last).unwrap_or_default();
        let mut error = failure(&out, req.log);
        if error.is_none() && final_text.trim().is_empty() {
            error = Some("codex produced no final message".into());
        }
        Ok(AgentRun {
            ok: error.is_none(),
            final_text,
            error,
            cost_usd: None,
            headroom: self.headroom().ok().flatten(),
            duration: out.duration,
        })
    }

    /// Codex does not print usage in exec mode, but it records the latest
    /// snapshot in its session files. This is as fresh as the last Codex run.
    fn headroom(&self) -> Result<Option<Headroom>> {
        let configured = self.common.env.iter().find(|(k, _)| k == "CODEX_HOME").map(|(_, v)| v.into());
        let home = match configured.or_else(|| std::env::var_os("CODEX_HOME")) {
            Some(h) => PathBuf::from(h),
            None => PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?).join(".codex"),
        };
        Ok(latest_codex_limits(&home.join("sessions")).map(|l| codex_headroom(&l)))
    }
}

// ------------------------------------------------------------- Custom command

/// Any program that reads the prompt on stdin, works in the current
/// directory, and prints its final answer. Clank adds no sandbox here: the
/// command is responsible for confining itself.
struct CommandAgent {
    common: Common,
    argv: Vec<String>,
}

impl Agent for CommandAgent {
    fn name(&self) -> &str {
        &self.common.name
    }
    fn kind(&self) -> &str {
        "command"
    }

    fn run(&self, req: &AgentRequest) -> Result<AgentRun> {
        let mut cmd = self.common.command(&self.argv[0]);
        cmd.args(&self.argv[1..]).current_dir(req.workdir);
        cmd.envs(req.env.iter().map(|(k, v)| (k, v)));
        cmd.env("CLANK_NETWORK", req.network.join(","));
        let mut lines = Vec::new();
        let out = run_process(cmd, req.prompt, self.common.timeout, req.log, |l| lines.push(l.to_string()))?;
        let error = failure(&out, req.log);
        Ok(AgentRun {
            ok: error.is_none(),
            final_text: lines.join("\n"),
            error,
            cost_usd: None,
            headroom: None,
            duration: out.duration,
        })
    }

    fn headroom(&self) -> Result<Option<Headroom>> {
        Ok(None)
    }
}

/// When the reported windows were read, for display.
pub fn describe(h: &Headroom, now: DateTime<Utc>) -> Vec<String> {
    h.windows
        .iter()
        .map(|w| {
            let left = w.resets_at - now;
            let when = if left <= chrono::Duration::zero() {
                "already reset".to_string()
            } else if left.num_hours() >= 48 {
                format!("resets in {}d", left.num_days())
            } else {
                format!("resets in {}h{:02}m", left.num_hours(), left.num_minutes() % 60)
            };
            format!("{}: {:.0}% used, {when}", w.name, w.utilization * 100.0)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_claude_rate_limit_events() {
        let event: Value = serde_json::from_str(
            r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed","resetsAt":1796515200,
            "rateLimitType":"seven_day","isUsingOverage":false,"unifiedWindows":{
            "seven_day":{"utilization":0.03,"resetsAt":1796515200,"status":"allowed"},
            "five_hour":{"utilization":0.4,"resetsAt":1796000000,"status":"allowed"},
            "mystery":{"utilization":0.9,"resetsAt":1796000000}}}}"#,
        )
        .unwrap();
        let h = claude_headroom(&event).unwrap();
        assert!(!h.overage && !h.limited);
        assert_eq!(h.windows.len(), 2, "unknown window names are skipped");
        let week = h.windows.iter().find(|w| w.name == "seven_day").unwrap();
        assert_eq!(week.utilization, 0.03);
        assert_eq!(week.length, chrono::Duration::days(7));
    }

    #[test]
    fn reads_codex_rate_limit_snapshots() {
        let limits: Value = serde_json::from_str(
            r#"{"limit_id":"codex","primary":{"used_percent":2.0,"window_minutes":10080,"resets_at":1794253523},
            "secondary":null,"rate_limit_reached_type":null}"#,
        )
        .unwrap();
        let h = codex_headroom(&limits);
        assert!(!h.limited);
        assert_eq!(h.windows.len(), 1);
        assert_eq!(h.windows[0].utilization, 0.02);
        assert_eq!(h.windows[0].length, chrono::Duration::days(7));
    }
}
