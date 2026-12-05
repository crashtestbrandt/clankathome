//! One unit of work, end to end.
//!
//! ```text
//! gate ─▶ claim ─▶ pre-work ─▶ work ─▶ post-work ─▶ outbox ─▶ submit
//!         (public)  checkout,   agent   verify the    hold or   PR or
//!                   setup       runs    result        post      comment
//! ```
//!
//! Clank does the work on either side of the agent itself. Before: a clean
//! checkout, then the project's `agent.setup` commands in clank's own
//! sandbox, which is the only time anything can reach a package registry.
//! After: an inspection of what was actually produced and, for a fix, the
//! project's `agent.check` commands again, built from clean with no network.
//! Where a machine has no sandbox clank can use, the agent runs setup inside
//! its own, and its report of the checks is all there is.

use std::path::{Path, PathBuf};

use anyhow::Result;
use chrono::{DateTime, Duration, Local, Utc};
use serde::{Deserialize, Serialize};

use crate::agent::{Agent, AgentRequest, AgentRun};
use crate::budget::{Headroom, Ledger, LedgerEntry, check_budget, check_headroom, in_windows, paused};
use crate::config::{Config, Mode};
use crate::deps::{self, Dirs, Prepared};
use crate::forge::Forge;
use crate::git::Workspace;
use crate::outbox::{self, Entry, Outbox, State};
use crate::protocol::{Marker, claim_winner};
use crate::types::{RepoId, Verdict, WorkKind};
use crate::work::{self, BRANCH_PREFIX, Unit};

pub struct Ctx<'a> {
    pub cfg: &'a Config,
    pub home: &'a Path,
    pub forge: &'a dyn Forge,
    pub agent: &'a dyn Agent,
    pub donor: String,
    /// Called with a short description as a unit moves through its phases.
    pub progress: &'a dyn Fn(&str),
}

#[derive(Debug)]
pub enum Outcome {
    /// Nothing was posted; the result is in the outbox for inspection.
    DryRun(Entry),
    /// Held for the donor. The note says why, if auto-submit was attempted.
    Queued(Entry, Option<String>),
    Submitted(Entry),
    /// The attempt produced nothing worth posting.
    Abandoned(String),
    /// Another donor claimed the unit first.
    LostClaim,
}

/// Should clank start a unit now? Cheap checks first; the usage probe, which
/// costs a tiny request, only runs if they pass.
pub fn gate(ctx: &Ctx, now: DateTime<Utc>) -> Result<Verdict> {
    Ok(gate_detail(ctx, now)?.0)
}

/// The gate's decision, plus the usage figures if they were read on the way.
pub fn gate_detail(ctx: &Ctx, now: DateTime<Utc>) -> Result<(Verdict, Option<Headroom>)> {
    let shared = shared_gate(ctx.cfg, ctx.home, 0, now)?;
    if !shared.ok {
        return Ok((shared, None));
    }
    Ok(usage_gate(ctx.cfg, ctx.agent, &shared, now))
}

/// The limits every agent shares: the pause, the time windows and the unit
/// caps. `in_flight` counts units being worked right now, which are not in
/// the ledger yet but will be.
pub fn shared_gate(cfg: &Config, home: &Path, in_flight: usize, now: DateTime<Utc>) -> Result<Verdict> {
    match paused(home, now) {
        Some(Some(until)) => {
            let until = until.with_timezone(&Local).format("%a %H:%M");
            return Ok(Verdict::no(format!("paused until {until} (`clank resume` to continue)")));
        }
        Some(None) => return Ok(Verdict::no("paused (`clank resume` to continue)")),
        None => {}
    }
    if !in_windows(&cfg.windows()?, now.with_timezone(&Local)) {
        return Ok(Verdict::no("outside the configured donation windows"));
    }
    let mut entries = Ledger::new(home).entries()?;
    let placeholder: RepoId = "in/flight".parse()?;
    entries.extend((0..in_flight).map(|_| LedgerEntry {
        ts: now,
        repo: placeholder.clone(),
        kind: WorkKind::Fix,
        number: 0,
        agent: String::new(),
        outcome: String::new(),
        duration_s: 0,
        cost_usd: None,
    }));
    Ok(check_budget(&cfg.budget, &entries, now))
}

/// One agent's own limit: whether its subscription has usage to spare.
/// `shared` is the passing verdict from [`shared_gate`].
pub fn usage_gate(
    cfg: &Config,
    agent: &dyn Agent,
    shared: &Verdict,
    now: DateTime<Utc>,
) -> (Verdict, Option<Headroom>) {
    if !cfg.headroom.enabled {
        return (shared.clone(), None);
    }
    let budget = shared;
    let unknown = |why: String| {
        if cfg.headroom.require {
            Verdict::no(format!("{why}, and headroom.require is set"))
        } else {
            Verdict::yes(format!("{}; {why}, relying on the unit caps", budget.reason))
        }
    };
    match agent.headroom() {
        Ok(Some(h)) => {
            let v = check_headroom(&h, &cfg.headroom, now);
            let v = if v.ok { Verdict::yes(format!("{}; {}", budget.reason, v.reason)) } else { v };
            (v, Some(h))
        }
        Ok(None) => (unknown("subscription usage is not reported by this agent".into()), None),
        Err(e) => (unknown(format!("subscription usage could not be read ({e:#})")), None),
    }
}

/// The projects `agent_name` may look for work in right now: under their
/// weekly share, open to that agent, and not being worked by another one.
/// Two agents never share a project's checkout.
pub fn open_projects(
    cfg: &Config,
    home: &Path,
    agent_name: &str,
    ledger: &[LedgerEntry],
    repos: Vec<RepoId>,
    now: DateTime<Utc>,
) -> Vec<RepoId> {
    let busy: Vec<RepoId> = inflight_all(home).into_iter().filter(|f| f.slot != agent_name).map(|f| f.repo).collect();
    within_project_caps(cfg, ledger, repos, now)
        .into_iter()
        .filter(|repo| cfg.agent_may_work(agent_name, repo) && !busy.contains(repo))
        .collect()
}

/// Drop projects that have had their per-project share for the week.
pub fn within_project_caps(
    cfg: &Config,
    ledger: &[LedgerEntry],
    repos: Vec<RepoId>,
    now: DateTime<Utc>,
) -> Vec<RepoId> {
    let week_ago = now - Duration::days(7);
    repos
        .into_iter()
        .filter(|repo| match cfg.weekly_cap_for(repo) {
            Some(cap) => (ledger.iter().filter(|e| &e.repo == repo && e.ts > week_ago).count() as u32) < cap,
            None => true,
        })
        .collect()
}

// ------------------------------------------------------ interrupted attempts

/// A note left on disk while a unit is being worked. If clank is killed, the
/// laptop sleeps through the claim, or the power goes, the next start finds
/// it and releases the claim instead of leaving the issue blocked.
#[derive(Debug, Serialize, Deserialize)]
pub struct InFlight {
    pub repo: RepoId,
    pub kind: WorkKind,
    pub number: u64,
    pub claim_comment: Option<u64>,
    /// The agent's kind, as written in the claim.
    pub agent: String,
    /// The agent's name in the donor's config. Each agent works one unit at
    /// a time, so this also names the note's file.
    #[serde(default)]
    pub slot: String,
    pub started: DateTime<Utc>,
}

fn inflight_dir(home: &Path) -> PathBuf {
    home.join("inflight")
}

/// Where an agent's note lives. Versions before agents had names kept one
/// note, `inflight.json`; it reads back with an empty name.
fn inflight_path(home: &Path, agent_name: &str) -> PathBuf {
    if agent_name.is_empty() {
        home.join("inflight.json")
    } else {
        inflight_dir(home).join(format!("{agent_name}.json"))
    }
}

/// Every unit being worked right now, by agent name.
pub fn inflight_all(home: &Path) -> Vec<InFlight> {
    let notes = std::fs::read_dir(inflight_dir(home)).into_iter().flatten().filter_map(|e| Some(e.ok()?.path()));
    let mut found: Vec<InFlight> = notes
        .chain([inflight_path(home, "")])
        .filter_map(|path| serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok())
        .collect();
    found.sort_by(|a, b| a.slot.cmp(&b.slot));
    found
}

/// Clean up after attempts that never finished, whichever agents they
/// belonged to. Returns what was found.
pub fn recover(ctx: &Ctx) -> Vec<InFlight> {
    let left = inflight_all(ctx.home);
    for unit in &left {
        if let Some(comment) = unit.claim_comment {
            let _ = outbox::release(ctx.forge, &unit.repo, comment, unit.kind, &ctx.donor, &unit.agent);
        }
        let _ = std::fs::remove_file(inflight_path(ctx.home, &unit.slot));
    }
    left
}

// --------------------------------------------------------------------- claim

fn claim(ctx: &Ctx, unit: &Unit, now: DateTime<Utc>) -> Result<Option<(u64, DateTime<Utc>)>> {
    let expires = now + Duration::hours(unit.manifest.policy.claim_ttl_hours as i64);
    let marker =
        Marker::Claim { kind: unit.kind, donor: ctx.donor.clone(), agent: ctx.agent.kind().to_string(), expires };
    let body = format!(
        "{}\n🤖 **clank@home** · @{}'s `{}` agent is attempting this ({}). Other donors will skip it until {}.",
        marker.render(),
        ctx.donor,
        ctx.agent.kind(),
        unit.kind,
        expires.format("%b %-d %H:%M UTC")
    );
    (ctx.progress)("claiming it on GitHub");
    let id = ctx.forge.post_comment(&unit.repo, unit.item.number, &body)?;
    // Two donors can post at the same moment. Re-read: the earliest claim wins.
    let comments = ctx.forge.comments(&unit.repo, unit.item.number)?;
    if claim_winner(&comments, unit.kind, now).is_some_and(|c| c.id == id) {
        Ok(Some((id, expires)))
    } else {
        let _ = ctx.forge.delete_comment(&unit.repo, id);
        Ok(None)
    }
}

// ----------------------------------------------------------------- post-work

/// Four base-36 characters that tell apart attempts at the same item.
fn short_tag(seconds: i64) -> String {
    const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut n = seconds.rem_euclid(36i64.pow(4)) as usize;
    let mut out = [b'0'; 4];
    for slot in out.iter_mut().rev() {
        *slot = DIGITS[n % 36];
        n /= 36;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn clip_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max { s.to_string() } else { s.chars().take(max - 1).chain(['…']).collect() }
}

/// Post-work: decide whether the agent's output is something to post.
/// `Err(reason)` means abandon. Nothing here trusts the agent's prose: the
/// status and check lines are parsed, and the change is read from git.
fn evaluate(
    ctx: &Ctx,
    unit: &Unit,
    ws: &Workspace,
    run: &AgentRun,
    prepared: bool,
    entry: &mut Entry,
) -> Result<Result<(), String>> {
    if !run.ok {
        return Ok(Err(format!("the agent run failed: {}", run.error.as_deref().unwrap_or("unknown error"))));
    }
    let Some(report) = work::parse_result(&run.final_text) else {
        return Ok(Err("the agent did not report a result".into()));
    };
    entry.status = report.status.clone();
    if !work::is_result(unit.kind, &report.status) {
        return Ok(Err(format!("the agent reported `{}`", report.status)));
    }
    if report.body.trim().is_empty() {
        return Ok(Err("the agent reported a result with no explanation".into()));
    }
    let body = work::defang_mentions(&clip_chars(&report.body, 30_000));
    let checks = work::checks_section(&report);
    let tail = |verified: bool| {
        let footer = work::footer(unit.kind, ctx.agent.kind(), &ctx.donor, &entry.label, verified);
        if checks.is_empty() { footer } else { format!("{checks}\n{footer}") }
    };
    let n = unit.item.number;

    if unit.kind != WorkKind::Fix {
        entry.body = format!("{body}\n\n{}", tail(false));
        return Ok(Ok(()));
    }

    let fix = unit.manifest.work.fix.clone().unwrap_or_default();
    let rules = unit.manifest.path_rules()?;
    let changes = ws.stage_all()?;
    if changes.is_empty() {
        return Ok(Err("the agent reported a fix but changed no files".into()));
    }
    if let Some(c) = changes.iter().find(|c| rules.is_denied(&c.path)) {
        return Ok(Err(format!("the change touches a protected path ({})", c.path)));
    }
    if let Some(c) = changes.iter().find(|c| c.binary || c.special) {
        return Ok(Err(format!("the change adds a binary file, symlink or submodule ({})", c.path)));
    }
    let lines: u32 = changes.iter().map(|c| c.added + c.deleted).sum();
    if lines > fix.max_diff_lines {
        return Ok(Err(format!("the change is {lines} lines; the project allows {}", fix.max_diff_lines)));
    }
    if let Some(unmet) = work::unmet_check(&unit.manifest, &report) {
        return Ok(Err(unmet));
    }
    // The agent says the checks pass. See for ourselves.
    let verified = match verify(ctx, unit, ws, prepared, &entry.log) {
        Verification::Passed => true,
        Verification::Skipped => false,
        Verification::Failed(why) => return Ok(Err(why)),
    };
    // The change was staged before the checks ran, so whatever building and
    // testing left in the tree is not part of what gets committed.
    let tail = tail(verified);
    entry.verified = verified;
    // A project may have a convention for titles; the agent proposes one if so.
    let title = report
        .title
        .as_deref()
        .map(work::defang_mentions)
        .unwrap_or_else(|| format!("Fix #{n}: {}", clip_chars(&unit.item.title.replace(['\n', '\r'], " "), 100)));
    ws.commit(
        &format!(
            "{title}\n\nWritten by an AI agent ({}) through clank@home, on usage donated by @{}.",
            ctx.agent.kind(),
            ctx.donor
        ),
        &ctx.donor,
    )?;
    entry.title = title;
    // The agent often opens with the closing keyword itself; say it once.
    let closes = format!("Fixes #{n}.");
    let body = body.trim_start().strip_prefix(&closes).map_or(body.as_str(), str::trim_start);
    entry.body = format!("{closes}\n\n{body}\n\n{tail}");
    entry.draft = fix.draft;
    entry.changes = changes.iter().map(|c| format!("{} +{} -{}", c.path, c.added, c.deleted)).collect();
    Ok(Ok(()))
}

enum Verification {
    Passed,
    /// Not attempted: nothing to run, switched off, or no sandbox here.
    Skipped,
    Failed(String),
}

/// Post-work, by clank itself: build the staged change from clean and run
/// the project's checks, in clank's own sandbox with the network off.
///
/// Everything untracked goes first, build output and installed dependencies
/// included, so nothing the agent left outside the change can affect the
/// outcome. Setup then runs again, offline, against the read-only cache.
fn verify(ctx: &Ctx, unit: &Unit, ws: &Workspace, prepared: bool, agent_log: &Path) -> Verification {
    let checks = &unit.manifest.agent.check;
    if checks.is_empty() || !ctx.cfg.sandbox.verify || !prepared {
        return Verification::Skipped;
    }
    let Some(sandbox) = Dirs::beside(&ws.tree).rebuild(&ctx.cfg.sandbox) else {
        return Verification::Skipped;
    };
    (ctx.progress)("rebuilding from clean and re-running the checks");
    if ws.clean_untracked().is_err() {
        return Verification::Skipped;
    }
    let log = agent_log.with_extension("verify.log");
    let budget = std::time::Duration::from_secs(ctx.cfg.sandbox.verify_timeout_minutes.max(1) * 60);
    let started = std::time::Instant::now();
    if let Err(what) = deps::run_all(&sandbox, &unit.manifest.agent.setup, budget, &log) {
        return Verification::Failed(format!(
            "setup command {what} when clank rebuilt from clean with no network (see {})",
            log.display()
        ));
    }
    match deps::run_all(&sandbox, checks, budget.saturating_sub(started.elapsed()), &log) {
        Ok(()) => Verification::Passed,
        Err(what) => Verification::Failed(format!("check {what} when clank re-ran it (see {})", log.display())),
    }
}

fn attempt(ctx: &Ctx, unit: &Unit, mode: Mode, claimed: Option<(u64, DateTime<Utc>)>) -> Result<Outcome> {
    let n = unit.item.number;
    let now = Utc::now();
    let stamp = now.format("%Y%m%d-%H%M%S").to_string();
    let id = format!("{}-{}-{n}-{}", unit.repo.name, unit.kind, short_tag(now.timestamp()));
    let claim_comment = claimed.map(|(id, _)| id);

    // Pre-work: a checkout with nothing left over from earlier runs.
    (ctx.progress)("preparing a clean checkout");
    let ws = Workspace::prepare(&ctx.home.join("work"), &unit.repo, &ctx.forge.git_url(&unit.repo))?;
    let default_head = format!("origin/{}", unit.default_branch);
    let (branch, base_ref) = match unit.kind {
        WorkKind::Fix => {
            let branch = format!("{BRANCH_PREFIX}fix-{n}-{stamp}");
            ws.checkout_fresh(&branch, &default_head)?;
            (Some(branch), None)
        }
        WorkKind::Triage => {
            ws.checkout_fresh("clank/scratch", &default_head)?;
            (None, None)
        }
        WorkKind::Review => {
            let pr = ctx.forge.pr_detail(&unit.repo, n)?;
            let head = ws.fetch_pr(n)?;
            ws.checkout_fresh("clank/scratch", &head)?;
            (None, Some(pr.base_ref))
        }
    };

    // Pre-work, continued: fetch dependencies, with no agent present.
    let log = ctx.home.join("logs").join(format!("{id}.jsonl"));
    let dirs = Dirs::beside(&ws.tree);
    if !unit.manifest.agent.setup.is_empty() {
        (ctx.progress)("fetching dependencies");
    }
    let prepared = match deps::fetch(&ctx.cfg.sandbox, &unit.manifest, &dirs, &log.with_extension("setup.log")) {
        Prepared::Ready => true,
        Prepared::NoSandbox => false,
        // No agent ran, so nothing was spent and nothing goes in the ledger.
        Prepared::Failed(why) => {
            if let Some(c) = claim_comment {
                let _ = outbox::release(ctx.forge, &unit.repo, c, unit.kind, &ctx.donor, ctx.agent.kind());
            }
            return Ok(Outcome::Abandoned(why));
        }
    };

    // Work: the agent, in its sandbox. With dependencies in place it gets no
    // network at all; otherwise it runs setup itself with the allowed domains.
    let (network, env) = if prepared {
        (Vec::new(), dirs.offline_env())
    } else {
        (ctx.cfg.sandbox.permitted(&unit.manifest.agent.network).0, Vec::new())
    };
    let prompt = work::prompt(unit, &network, prepared, base_ref.as_deref())?;
    (ctx.progress)(&format!("{} is working on it", ctx.agent.kind()));
    let run =
        ctx.agent.run(&AgentRequest { prompt: &prompt, workdir: &ws.tree, network: &network, env: &env, log: &log })?;

    (ctx.progress)("checking what it produced");
    let mut entry = Entry {
        id,
        created: now,
        state: if mode == Mode::DryRun { State::DryRun } else { State::Pending },
        repo: unit.repo.clone(),
        kind: unit.kind,
        number: n,
        item_title: unit.item.title.clone(),
        status: String::new(),
        title: String::new(),
        body: String::new(),
        agent: ctx.agent.kind().to_string(),
        donor: ctx.donor.clone(),
        label: unit.manifest.label(unit.kind).unwrap_or_default(),
        branch,
        base: Some(unit.default_branch.clone()),
        draft: true,
        changes: Vec::new(),
        claim_comment,
        claim_expires: claimed.map(|(_, expires)| expires),
        result_ref: None,
        verified: false,
        duration_s: run.duration.as_secs(),
        log,
    };
    let verdict = evaluate(ctx, unit, &ws, &run, prepared, &mut entry);

    // The run spent subscription whatever came of it, so it always counts.
    let label = match &verdict {
        Ok(Ok(())) => match mode {
            Mode::DryRun => "dry-run",
            Mode::Queue => "queued",
            Mode::Auto => "auto",
        },
        Ok(Err(_)) => "abandoned",
        Err(_) => "error",
    };
    Ledger::new(ctx.home).append(&LedgerEntry {
        ts: now,
        repo: unit.repo.clone(),
        kind: unit.kind,
        number: n,
        agent: ctx.agent.kind().to_string(),
        outcome: label.to_string(),
        duration_s: run.duration.as_secs(),
        cost_usd: run.cost_usd,
    })?;

    if let Err(reason) = verdict? {
        if let Some(c) = claim_comment {
            let _ = outbox::release(ctx.forge, &unit.repo, c, unit.kind, &ctx.donor, ctx.agent.kind());
        }
        return Ok(Outcome::Abandoned(reason));
    }

    Outbox::new(ctx.home).save(&entry)?;
    Ok(match mode {
        Mode::DryRun => Outcome::DryRun(entry),
        Mode::Queue => Outcome::Queued(entry, None),
        Mode::Auto => {
            (ctx.progress)("posting the result");
            match outbox::submit(&mut entry, ctx.forge, ctx.home) {
                Ok(()) => Outcome::Submitted(entry),
                // Keep the work: the donor can retry with `clank outbox submit`.
                Err(e) => Outcome::Queued(entry, Some(format!("{e:#}"))),
            }
        }
    })
}

/// Work one unit under `mode`. In dry-run mode nothing is posted, not even a claim.
pub fn run_unit(ctx: &Ctx, unit: &Unit, mode: Mode) -> Result<Outcome> {
    let claimed = if mode == Mode::DryRun {
        None
    } else {
        match claim(ctx, unit, Utc::now())? {
            Some(c) => Some(c),
            None => return Ok(Outcome::LostClaim),
        }
    };
    let note = InFlight {
        repo: unit.repo.clone(),
        kind: unit.kind,
        number: unit.item.number,
        claim_comment: claimed.map(|(id, _)| id),
        agent: ctx.agent.kind().to_string(),
        slot: ctx.agent.name().to_string(),
        started: Utc::now(),
    };
    let note_path = inflight_path(ctx.home, ctx.agent.name());
    std::fs::create_dir_all(inflight_dir(ctx.home))?;
    std::fs::write(&note_path, serde_json::to_string(&note)?)?;

    let result = attempt(ctx, unit, mode, claimed);
    if result.is_err()
        && let Some((c, _)) = claimed
    {
        let _ = outbox::release(ctx.forge, &unit.repo, c, unit.kind, &ctx.donor, ctx.agent.kind());
    }
    let _ = std::fs::remove_file(note_path);
    result
}
