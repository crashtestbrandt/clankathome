//! `clank daemon`: the donation loop plus the local API that the web
//! interface drives. The contract is `contracts/local-api.md`.
//!
//! One thread runs the loop and is the only place units are worked. A thread
//! per request serves the API. They share a little in-memory state (what is
//! happening right now) and an event bus; everything durable is on disk and is
//! read fresh for each request.

use std::collections::{BTreeMap, VecDeque};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{Value, json};
use tiny_http::{Header, Method, Request, Response, Server};

use clankathome::agent;
use clankathome::budget::{self, Headroom, Ledger, in_windows, paused, units_since};
use clankathome::config::{Config, Mode};
use clankathome::forge::{Forge, Gh};
use clankathome::git::Workspace;
use clankathome::outbox::{self, Entry, Outbox, State};
use clankathome::registry;
use clankathome::runner::{self, Ctx, Outcome};
use clankathome::types::{RepoId, Verdict, WorkKind};
use clankathome::work::{self, Filter};

fn stamp(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn mode_word(mode: Mode) -> &'static str {
    match mode {
        Mode::DryRun => "dry-run",
        Mode::Queue => "queue",
        Mode::Auto => "auto",
    }
}

// ------------------------------------------------------------------ events

type Event = (u64, String, String);

#[derive(Default)]
struct BusInner {
    next_id: u64,
    recent: VecDeque<Event>,
    subscribers: Vec<mpsc::Sender<Event>>,
}

/// Fan-out of what the daemon is doing, with a short memory so a client that
/// reconnects can catch up.
#[derive(Default)]
pub struct Bus(Mutex<BusInner>);

const REPLAY: usize = 50;

impl Bus {
    pub fn publish(&self, name: &str, mut data: Value) {
        data["ts"] = json!(stamp(Utc::now()));
        let mut inner = self.0.lock().unwrap();
        inner.next_id += 1;
        let event = (inner.next_id, name.to_string(), data.to_string());
        inner.subscribers.retain(|s| s.send(event.clone()).is_ok());
        inner.recent.push_back(event);
        if inner.recent.len() > REPLAY {
            inner.recent.pop_front();
        }
    }

    /// Events after `last_seen` that are still remembered, and a receiver for
    /// everything from now on. Taken together under one lock so none is missed.
    fn subscribe(&self, last_seen: u64) -> (Vec<Event>, mpsc::Receiver<Event>) {
        let mut inner = self.0.lock().unwrap();
        let (tx, rx) = mpsc::channel();
        inner.subscribers.push(tx);
        (inner.recent.iter().filter(|e| e.0 > last_seen).cloned().collect(), rx)
    }
}

// ------------------------------------------------------------------- state

/// What one agent's loop knows right now, for `GET /v1/status`.
#[derive(Default, Clone)]
struct Live {
    gate: Option<Value>,
    headroom: Option<Value>,
    /// When `headroom` was last read from the agent.
    headroom_read: Option<DateTime<Utc>>,
    unit: Option<Value>,
    next_check_at: Option<DateTime<Utc>>,
}

pub struct Shared {
    home: PathBuf,
    port: u16,
    token: String,
    donor: String,
    dry_run: bool,
    bus: Bus,
    /// Each agent's state, by its name in the config.
    live: Mutex<BTreeMap<String, Live>>,
    /// Held while an agent decides what to work on, so two agents never
    /// pick the same project or count the same room under a cap.
    dispatch: Mutex<()>,
    /// The project each working agent has taken.
    busy: Mutex<BTreeMap<String, RepoId>>,
    /// Counts requests to stop waiting and look for work.
    wake: (Mutex<u64>, Condvar),
}

impl Shared {
    fn config(&self) -> Result<Config> {
        Config::load(&self.home.join("config.toml"))
    }

    fn wake(&self) {
        *self.wake.0.lock().unwrap() += 1;
        self.wake.1.notify_all();
    }

    /// Sleep until `timeout` passes or something calls `wake`. Every waiting
    /// agent wakes, not only the first.
    fn wait(&self, timeout: Duration) {
        let guard = self.wake.0.lock().unwrap();
        let seen = *guard;
        let _ = self.wake.1.wait_timeout_while(guard, timeout, |count| *count == seen).unwrap();
    }

    /// Change one agent's live state.
    fn live(&self, agent: &str, change: impl FnOnce(&mut Live)) {
        change(self.live.lock().unwrap().entry(agent.to_string()).or_default());
    }
}

fn headroom_json(h: &Headroom, verdict: &Verdict, now: DateTime<Utc>) -> Value {
    let windows: Vec<Value> = h
        .windows
        .iter()
        .map(|w| {
            let left = (w.resets_at - now).num_seconds() as f64;
            let total = w.length.num_seconds().max(1) as f64;
            let reset = left <= 0.0;
            let long = w.length >= chrono::Duration::hours(24);
            json!({
                "name": w.name,
                "utilization": if reset { 0.0 } else { w.utilization },
                "elapsed": (long && !reset).then(|| (1.0 - left / total).clamp(0.0, 1.0)),
                "resets_at": stamp(w.resets_at),
            })
        })
        .collect();
    json!({
        "state": if verdict.ok { "giving" } else { "holding" },
        "reason": verdict.reason,
        "as_of": stamp(now),
        "windows": windows,
    })
}

// -------------------------------------------------------------------- loop

fn log(line: &str) {
    println!("{} {line}", chrono::Local::now().format("%H:%M:%S"));
}

/// One pass of one agent's loop. Returns how long to wait before the next.
fn cycle(shared: &Shared, name: &str) -> Result<Duration> {
    let cfg = shared.config()?;
    let nap = Duration::from_secs(cfg.budget.poll_minutes.max(1) * 60);
    let idle = |reason: String| {
        let next = Utc::now() + chrono::Duration::from_std(nap).unwrap_or_default();
        shared.live(name, |l| l.next_check_at = Some(next));
        shared.bus.publish("idle", json!({ "agent": name, "reason": reason, "next_check_at": stamp(next) }));
        log(&format!("{name}: idle: {reason}"));
    };
    // The team is fixed when the daemon starts. An agent taken out of the
    // config since then stops working at its next check.
    let Some((_, agent_cfg)) = cfg.team().into_iter().find(|(n, _)| n == name) else {
        idle("no longer in the config; restart the daemon to change agents".into());
        return Ok(nap);
    };
    let agent = agent::build_named(name, &agent_cfg, &cfg.sandbox, &shared.home)?;
    let forge = Gh;
    let progress_unit: Mutex<Option<Value>> = Mutex::new(None);
    let progress = |phase: &str| {
        let Some(mut unit) = progress_unit.lock().unwrap().clone() else { return };
        unit["phase"] = json!(phase);
        shared.live(name, |l| l.unit = Some(unit.clone()));
        shared.bus.publish(
            "unit.phase",
            json!({
                "agent": name, "repo": unit["repo"], "kind": unit["kind"], "number": unit["number"], "phase": phase,
            }),
        );
    };
    let ctx = Ctx {
        cfg: &cfg,
        home: &shared.home,
        forge: &forge,
        agent: agent.as_ref(),
        donor: shared.donor.clone(),
        progress: &progress,
    };

    // Deciding what to work on happens one agent at a time.
    let deciding = shared.dispatch.lock().unwrap();
    let now = Utc::now();
    let in_flight = shared.busy.lock().unwrap().len();
    let limits = runner::shared_gate(&cfg, &shared.home, in_flight, now)?;
    let (verdict, headroom) = if limits.ok {
        runner::usage_gate(&cfg, agent.as_ref(), &limits, now)
    } else {
        // Nothing will start, but the dashboard still shows usage. Reading it
        // can cost a tiny request, so while held this is done at most hourly.
        let last = shared.live.lock().unwrap().get(name).and_then(|l| l.headroom_read);
        let stale = last.is_none_or(|t| now - t > chrono::Duration::minutes(60));
        let read = if cfg.headroom.enabled && stale { agent.headroom().ok().flatten() } else { None };
        (limits, read)
    };
    shared.live(name, |l| {
        l.gate = Some(json!({ "ok": verdict.ok, "reason": verdict.reason, "as_of": stamp(now) }));
        if let Some(h) = &headroom {
            let v = budget::check_headroom(h, &cfg.headroom, now);
            l.headroom = Some(headroom_json(h, &v, now));
            l.headroom_read = Some(now);
        }
    });
    shared.bus.publish("gate", json!({ "agent": name, "ok": verdict.ok, "reason": verdict.reason }));
    if !verdict.ok {
        idle(verdict.reason);
        return Ok(nap);
    }

    let ledger = Ledger::new(&shared.home).entries()?;
    let pool = registry::resolve(&cfg, &forge, &ledger);
    for w in &pool.warnings {
        shared.bus.publish("notice", json!({ "level": "warning", "message": w }));
    }
    let taken: Vec<RepoId> = shared.busy.lock().unwrap().values().cloned().collect();
    let repos: Vec<RepoId> = runner::open_projects(&cfg, &shared.home, name, &ledger, pool.repos.clone(), Utc::now())
        .into_iter()
        .filter(|repo| !taken.contains(repo))
        .collect();
    let filter = Filter { held: Outbox::new(&shared.home).held(), ..Filter::default() };
    let unit = work::find_unit(&forge, &repos, &ctx.donor, agent.kind(), &cfg, &filter, |_| {})?;
    let Some(unit) = unit else {
        idle(format!("no work available across {} project(s)", repos.len()));
        return Ok(nap);
    };
    shared.busy.lock().unwrap().insert(name.to_string(), unit.repo.clone());
    drop(deciding);

    let discovered = pool.discovered.contains(&unit.repo);
    let mode = if shared.dry_run { Mode::DryRun } else { cfg.mode_for(&unit.repo, discovered) };
    let (repo, kind, number) = (unit.repo.to_string(), unit.kind.as_str(), unit.item.number);
    let snapshot = json!({
        "agent": name, "repo": repo, "kind": kind, "number": number, "title": unit.item.title,
        "phase": "getting started", "started": stamp(Utc::now()),
    });
    *progress_unit.lock().unwrap() = Some(snapshot.clone());
    shared.live(name, |l| {
        l.unit = Some(snapshot);
        l.next_check_at = None;
    });
    shared.bus.publish(
        "unit.started",
        json!({
            "agent": name, "repo": repo, "kind": kind, "number": number, "title": unit.item.title,
            "mode": mode_word(mode),
        }),
    );
    log(&format!("{name}: working {repo}#{number} ({kind}), mode {}", mode_word(mode)));

    let result = runner::run_unit(&ctx, &unit, mode);
    shared.busy.lock().unwrap().remove(name);
    shared.live(name, |l| l.unit = None);
    let (outcome, entry, reason): (&str, Option<&Entry>, Option<String>) = match &result {
        Ok(Outcome::DryRun(e)) => ("dry-run", Some(e), None),
        Ok(Outcome::Queued(e, note)) => ("queued", Some(e), note.clone()),
        Ok(Outcome::Submitted(e)) => ("submitted", Some(e), None),
        Ok(Outcome::Abandoned(why)) => ("abandoned", None, Some(why.clone())),
        Ok(Outcome::LostClaim) => ("lost-claim", None, None),
        Err(e) => ("error", None, Some(format!("{e:#}"))),
    };
    shared.bus.publish(
        "unit.finished",
        json!({
            "agent": name, "repo": repo, "kind": kind, "number": number, "outcome": outcome,
            "entry_id": entry.map(|e| e.id.clone()), "reason": reason,
        }),
    );
    if let Some(e) = entry {
        shared.bus.publish("outbox.changed", json!({ "id": e.id, "state": e.state.as_str() }));
    }
    log(&format!(
        "{name}: finished {repo}#{number}: {outcome}{}",
        reason.map(|r| format!(" ({r})")).unwrap_or_default()
    ));
    // After a unit, look again soon.
    Ok(Duration::from_secs(30))
}

/// One agent's loop. Each agent has its own, so each subscription is used
/// as its own usage allows, and a unit per agent can be in progress at once.
fn run_loop(shared: Arc<Shared>, name: String) {
    loop {
        let wait = match cycle(&shared, &name) {
            Ok(wait) => wait,
            Err(e) => {
                let message = format!("{name}: {e:#}");
                log(&format!("error: {message}"));
                shared.busy.lock().unwrap().remove(&name);
                shared.live(&name, |l| l.unit = None);
                shared.bus.publish("notice", json!({ "level": "warning", "message": message }));
                Duration::from_secs(120)
            }
        };
        let next = Utc::now() + chrono::Duration::from_std(wait).unwrap_or_default();
        shared.live(&name, |l| l.next_check_at = Some(next));
        shared.wait(wait);
    }
}

// --------------------------------------------------------------------- api

struct ApiError {
    status: u16,
    code: &'static str,
    message: String,
}

impl ApiError {
    fn new(status: u16, code: &'static str, message: impl Into<String>) -> Self {
        ApiError { status, code, message: message.into() }
    }
    fn not_found(message: impl Into<String>) -> Self {
        Self::new(404, "not_found", message)
    }
    fn conflict(e: anyhow::Error) -> Self {
        Self::new(409, "conflict", format!("{e:#}"))
    }
    fn internal(e: anyhow::Error) -> Self {
        Self::new(500, "internal", format!("{e:#}"))
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        Self::internal(e)
    }
}

type ApiResult = std::result::Result<(u16, Value), ApiError>;

fn header<'a>(req: &'a Request, name: &'static str) -> Option<&'a str> {
    req.headers().iter().find(|h| h.field.equiv(name)).map(|h| h.value.as_str())
}

/// The checks every request must pass, in the order the contract gives.
fn authorize(req: &Request, shared: &Shared) -> std::result::Result<(), ApiError> {
    let host = header(req, "Host").unwrap_or_default();
    if host != format!("127.0.0.1:{}", shared.port) && host != format!("localhost:{}", shared.port) {
        return Err(ApiError::new(403, "forbidden_host", "unexpected Host header"));
    }
    let given = header(req, "Authorization").and_then(|v| v.strip_prefix("Bearer ")).unwrap_or_default();
    // Compare without stopping at the first difference.
    let same = given.len() == shared.token.len()
        && given.bytes().zip(shared.token.bytes()).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0;
    if !same {
        return Err(ApiError::new(401, "unauthorized", "missing or wrong token"));
    }
    Ok(())
}

fn read_json(req: &mut Request) -> std::result::Result<Value, ApiError> {
    let mut body = String::new();
    req.as_reader()
        .take(64 * 1024)
        .read_to_string(&mut body)
        .map_err(|e| ApiError::new(400, "bad_request", e.to_string()))?;
    if body.trim().is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_str(&body).map_err(|e| ApiError::new(400, "bad_request", format!("body is not JSON: {e}")))
}

fn paused_json(home: &Path) -> Value {
    match paused(home, Utc::now()) {
        None => Value::Null,
        Some(until) => json!({ "until": until.map(stamp) }),
    }
}

fn status(shared: &Shared) -> ApiResult {
    let cfg = shared.config()?;
    let now = Utc::now();
    let ledger = Ledger::new(&shared.home).entries()?;
    let entries = Outbox::new(&shared.home).list()?;
    let pending: Vec<&Entry> = entries.iter().filter(|e| e.state == State::Pending).collect();
    let projects: std::collections::HashSet<_> = ledger.iter().map(|e| &e.repo).collect();
    let live = shared.live.lock().unwrap();
    let headroom_of = |l: Option<&Live>| match (l.and_then(|l| l.headroom.clone()), cfg.headroom.enabled) {
        (_, false) => json!({ "state": "off", "reason": "not checked", "as_of": null, "windows": [] }),
        (Some(h), true) => h,
        (None, true) => json!({ "state": "unknown", "reason": "not read yet", "as_of": null, "windows": [] }),
    };
    let team = cfg.team();
    let agents: Vec<Value> = team
        .iter()
        .map(|(name, agent)| {
            let l = live.get(name);
            let unit = l.and_then(|l| l.unit.clone());
            json!({
                "name": name,
                "kind": agent.kind,
                "model": agent.resolved_model(),
                "headroom": headroom_of(l),
                "gate": l.and_then(|l| l.gate.clone()),
                "next_check_at": if unit.is_some() { None } else { l.and_then(|l| l.next_check_at).map(stamp) },
                "unit": unit,
            })
        })
        .collect();
    // The single-agent fields describe the first agent with something to
    // show, so a client written for one agent still reads sensibly.
    let units: Vec<Value> = agents.iter().map(|a| a["unit"].clone()).filter(|u| !u.is_null()).collect();
    let first = team.first().and_then(|(name, _)| live.get(name));
    let gate = agents
        .iter()
        .map(|a| a["gate"].clone())
        .find(|g| g["ok"] == json!(true))
        .or_else(|| first.and_then(|l| l.gate.clone()));
    let next_check = live.values().filter(|l| l.unit.is_none()).filter_map(|l| l.next_check_at).min();
    let headroom = headroom_of(first);
    Ok((
        200,
        json!({
            "version": env!("CARGO_PKG_VERSION"),
            "donor": shared.donor,
            "agent": team.first().map(|(_, a)| a.kind.clone()),
            "agents": agents,
            "mode": if shared.dry_run { "dry-run" } else { mode_word(cfg.mode) },
            "paused": paused_json(&shared.home),
            "windows": {
                "open": in_windows(&cfg.windows()?, now.with_timezone(&chrono::Local)),
                "spec": cfg.budget.windows,
            },
            "budget": {
                "day": { "used": units_since(&ledger, now - chrono::Duration::hours(24)), "max": cfg.budget.max_units_per_day },
                "week": { "used": units_since(&ledger, now - chrono::Duration::days(7)), "max": cfg.budget.max_units_per_week },
            },
            "headroom": headroom,
            "gate": gate,
            "unit": units.first(),
            "units": units,
            "outbox": {
                "pending": pending.len(),
                "soonest_claim_expiry": pending.iter().filter_map(|e| e.claim_expires).min().map(stamp),
            },
            "totals": {
                "units": ledger.len(),
                "projects": projects.len(),
                "posted": entries.iter().filter(|e| e.state == State::Submitted).count(),
                "agent_seconds": ledger.iter().map(|e| e.duration_s).sum::<u64>(),
            },
            "next_check_at": if units.len() == team.len() { None } else { next_check.map(stamp) },
        }),
    ))
}

fn entry_json(entry: &Entry, shared: &Shared, full: bool) -> Value {
    let forge = Gh;
    let mut v = serde_json::to_value(entry).unwrap_or_default();
    if let Some(map) = v.as_object_mut() {
        // Local paths and comment ids are the daemon's business.
        map.remove("log");
        map.remove("claim_comment");
        if !full {
            map.remove("body");
            return v;
        }
        let patch = entry.branch.as_ref().and_then(|branch| {
            Workspace::prepare(&shared.home.join("work"), &entry.repo, &forge.git_url(&entry.repo))
                .and_then(|ws| ws.patch(branch))
                .ok()
        });
        let url = match (entry.state, entry.kind, entry.result_ref) {
            (State::Submitted, WorkKind::Fix, Some(pr)) => forge.pull_url(&entry.repo, pr),
            (State::Submitted, _, _) => forge.web_url(&entry.repo, entry.number),
            _ => None,
        };
        map.insert("patch".into(), json!(patch));
        map.insert("url".into(), json!(url));
    }
    v
}

fn find_entry(shared: &Shared, id: &str) -> std::result::Result<Entry, ApiError> {
    Outbox::new(&shared.home).find(id).map_err(|e| ApiError::not_found(format!("{e:#}")))
}

fn config_json(shared: &Shared) -> ApiResult {
    let cfg = shared.config()?;
    let kinds = |ks: &[WorkKind]| ks.iter().map(|k| k.as_str()).collect::<Vec<_>>();
    let overrides: serde_json::Map<String, Value> = cfg
        .project
        .iter()
        .map(|(repo, o)| {
            let v = json!({
                "kinds": o.kinds.as_ref().map(|k| kinds(k)),
                "mode": o.mode.map(mode_word),
                "max_units_per_week": o.max_units_per_week,
            });
            (repo.clone(), v)
        })
        .collect();
    let agents: Vec<Value> = cfg
        .team()
        .iter()
        .map(|(name, a)| {
            json!({
                "name": name, "kind": a.kind, "model": a.resolved_model(), "timeout_minutes": a.timeout_minutes,
            })
        })
        .collect();
    Ok((
        200,
        json!({
            "path": shared.home.join("config.toml"),
            "mode": mode_word(cfg.mode),
            "agent": agents.first(),
            "agents": agents,
            "budget": {
                "max_units_per_day": cfg.budget.max_units_per_day,
                "max_units_per_week": cfg.budget.max_units_per_week,
                "windows": cfg.budget.windows,
                "poll_minutes": cfg.budget.poll_minutes,
            },
            "headroom": {
                "enabled": cfg.headroom.enabled,
                "require": cfg.headroom.require,
                "reserve": cfg.headroom.reserve,
                "max_short_window": cfg.headroom.max_short_window,
            },
            "work": { "kinds": kinds(&cfg.work.kinds) },
            "projects": {
                "repos": cfg.projects.repos.iter().map(|r| r.to_string()).collect::<Vec<_>>(),
                "registries": cfg.projects.registries,
                "tags": cfg.projects.tags,
            },
            "discover": {
                "enabled": cfg.discover.enabled,
                "topics": cfg.discover.topics,
                "min_stars": cfg.discover.min_stars,
            },
            "project": overrides,
        }),
    ))
}

/// Apply a `PATCH /v1/config` body to the config file's text, keeping its
/// comments and layout. Only the fields the contract names are accepted.
pub fn patch_config(text: &str, patch: &Value) -> Result<String> {
    use toml_edit::{Array, DocumentMut, Item, Table, value};
    let mut doc: DocumentMut = text.parse().context("config.toml is not valid TOML")?;
    let Some(patch) = patch.as_object() else { bail!("the body must be an object") };

    fn strings(v: &Value, what: &str) -> Result<Array> {
        let items = v.as_array().with_context(|| format!("{what} must be a list"))?;
        items.iter().map(|s| s.as_str().with_context(|| format!("{what} must be a list of strings"))).collect()
    }
    fn table<'a>(doc: &'a mut DocumentMut, name: &str) -> Result<&'a mut Table> {
        doc.entry(name)
            .or_insert(Item::Table(Table::new()))
            .as_table_mut()
            .with_context(|| format!("[{name}] is not a table"))
    }
    let whole = |v: &Value, what: &str| {
        v.as_i64().filter(|n| *n >= 0).with_context(|| format!("{what} must be a whole number"))
    };
    let fraction = |v: &Value, what: &str| v.as_f64().with_context(|| format!("{what} must be a number"));

    for (section, body) in patch {
        match (section.as_str(), body) {
            ("mode", Value::String(mode)) => {
                if !["dry-run", "queue", "auto"].contains(&mode.as_str()) {
                    bail!("mode must be dry-run, queue or auto");
                }
                doc["mode"] = value(mode.as_str())
            }
            ("budget", Value::Object(fields)) => {
                for (key, v) in fields {
                    let item = match key.as_str() {
                        "max_units_per_day" | "max_units_per_week" => value(whole(v, key)?),
                        "windows" => value(strings(v, "budget.windows")?),
                        other => bail!("budget.{other} cannot be changed here"),
                    };
                    table(&mut doc, "budget")?[key.as_str()] = item;
                }
            }
            ("headroom", Value::Object(fields)) => {
                for (key, v) in fields {
                    let item = match key.as_str() {
                        "reserve" | "max_short_window" => value(fraction(v, key)?),
                        other => bail!("headroom.{other} cannot be changed here"),
                    };
                    table(&mut doc, "headroom")?[key.as_str()] = item;
                }
            }
            ("work", Value::Object(fields)) => {
                for (key, v) in fields {
                    let item = match key.as_str() {
                        "kinds" => value(strings(v, "work.kinds")?),
                        other => bail!("work.{other} cannot be changed here"),
                    };
                    table(&mut doc, "work")?[key.as_str()] = item;
                }
            }
            (other, _) => bail!("`{other}` cannot be changed here, or has the wrong shape"),
        }
    }
    let text = doc.to_string();
    Config::parse(&text)?;
    Ok(text)
}

fn projects_json(shared: &Shared) -> ApiResult {
    let cfg = shared.config()?;
    let forge = Gh;
    let pool = registry::resolve(&cfg, &forge, &Ledger::new(&shared.home).entries()?);
    let mut out = Vec::new();
    for repo in &pool.repos {
        let discovered = pool.discovered.contains(repo);
        let survey = work::survey(&forge, repo, &shared.donor, &cfg.first_kind(), &cfg.kinds_for(repo), Utc::now());
        out.push(match survey {
            Err(e) => json!({
                "repo": repo.to_string(), "discovered": discovered, "skipped": format!("{e:#}"),
                "summary": null, "kinds": [], "items": [],
            }),
            Ok(s) => {
                let manifest = s.manifest.as_ref();
                let items: Vec<Value> = s
                    .kinds
                    .iter()
                    .flat_map(|(kind, _, candidates)| {
                        candidates.iter().map(move |c| {
                            json!({
                                "number": c.item.number, "kind": kind.as_str(), "title": c.item.title,
                                "available": c.verdict.is_ok(), "reason": c.verdict.as_ref().err(),
                            })
                        })
                    })
                    .collect();
                json!({
                    "repo": repo.to_string(),
                    "discovered": discovered,
                    "skipped": s.skipped,
                    "summary": manifest.and_then(|m| m.project.summary.clone()),
                    "kinds": manifest.map(|m| m.enabled_kinds().iter().map(|k| k.as_str()).collect::<Vec<_>>()).unwrap_or_default(),
                    "items": items,
                })
            }
        });
    }
    Ok((200, json!(out)))
}

fn route(req: &mut Request, shared: &Shared) -> ApiResult {
    let url = req.url().to_string();
    let (path, query) = url.split_once('?').unwrap_or((&url, ""));
    let param =
        |name: &str| query.split('&').filter_map(|p| p.split_once('=')).find(|(k, _)| *k == name).map(|(_, v)| v);
    let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
    let home = &shared.home;

    match (req.method(), parts.as_slice()) {
        (Method::Get, ["v1", "status"]) => status(shared),
        (Method::Get, ["v1", "ledger"]) => {
            let limit = param("limit").and_then(|l| l.parse::<usize>().ok()).unwrap_or(50).min(500);
            let rows: Vec<Value> = Ledger::new(home).entries()?.iter().rev().take(limit).map(|e| json!(e)).collect();
            Ok((200, json!(rows)))
        }
        (Method::Get, ["v1", "outbox"]) => {
            let all = param("state") == Some("all");
            let rows: Vec<Value> = Outbox::new(home)
                .list()?
                .iter()
                .filter(|e| all || matches!(e.state, State::Pending | State::DryRun))
                .map(|e| entry_json(e, shared, false))
                .collect();
            Ok((200, json!(rows)))
        }
        (Method::Get, ["v1", "outbox", id]) => Ok((200, entry_json(&find_entry(shared, id)?, shared, true))),
        (Method::Post, ["v1", "outbox", id, action @ ("submit" | "discard")]) => {
            let mut entry = find_entry(shared, id)?;
            let done = if *action == "submit" {
                outbox::submit(&mut entry, &Gh, home)
            } else {
                outbox::discard(&mut entry, &Gh, home)
            };
            done.map_err(ApiError::conflict)?;
            shared.bus.publish("outbox.changed", json!({ "id": entry.id, "state": entry.state.as_str() }));
            Ok((200, entry_json(&entry, shared, true)))
        }
        (Method::Post, ["v1", "pause"]) => {
            let body = read_json(req)?;
            let until = match body.get("for").and_then(Value::as_str) {
                Some(span) => Some(
                    Utc::now()
                        + budget::parse_span(span).map_err(|e| ApiError::new(400, "bad_request", format!("{e:#}")))?,
                ),
                None => None,
            };
            budget::pause(home, until)?;
            shared.bus.publish("paused", json!({ "until": until.map(stamp) }));
            Ok((200, json!({ "paused": paused_json(home) })))
        }
        (Method::Post, ["v1", "resume"]) => {
            budget::resume(home)?;
            shared.bus.publish("resumed", json!({}));
            shared.wake();
            Ok((200, json!({ "paused": null })))
        }
        (Method::Post, ["v1", "wake"]) => {
            shared.wake();
            Ok((202, json!({})))
        }
        (Method::Get, ["v1", "config"]) => config_json(shared),
        (Method::Patch, ["v1", "config"]) => {
            let patch = read_json(req)?;
            let path = home.join("config.toml");
            let text = std::fs::read_to_string(&path).map_err(|e| anyhow!("reading {}: {e}", path.display()))?;
            let updated = patch_config(&text, &patch).map_err(|e| ApiError::new(422, "invalid", format!("{e:#}")))?;
            std::fs::write(&path, updated).map_err(|e| anyhow!("writing {}: {e}", path.display()))?;
            shared.bus.publish("config.changed", json!({}));
            shared.wake();
            config_json(shared)
        }
        (Method::Get, ["v1", "projects"]) => projects_json(shared),
        _ => Err(ApiError::not_found(format!("no route for {} {path}", req.method()))),
    }
}

fn json_response(status: u16, body: &Value) -> Response<std::io::Cursor<Vec<u8>>> {
    let header =
        Header::from_bytes(&b"Content-Type"[..], &b"application/json; charset=utf-8"[..]).expect("static header");
    Response::from_string(body.to_string()).with_status_code(status).with_header(header)
}

fn error_response(e: &ApiError) -> Response<std::io::Cursor<Vec<u8>>> {
    json_response(e.status, &json!({ "error": { "code": e.code, "message": e.message } }))
}

/// Hold the connection open and write events as they happen.
fn stream_events(req: Request, shared: &Shared) {
    let last_seen = header(&req, "Last-Event-ID").and_then(|v| v.trim().parse().ok()).unwrap_or(0);
    let (backlog, live) = shared.bus.subscribe(last_seen);
    let mut out = req.into_writer();
    let head =
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n";
    let mut send = |text: String| out.write_all(text.as_bytes()).and_then(|_| out.flush()).is_ok();
    let frame = |(id, name, data): &Event| format!("id: {id}\nevent: {name}\ndata: {data}\n\n");
    if !send(head.to_string()) || !backlog.iter().all(|e| send(frame(e))) {
        return;
    }
    loop {
        let alive = match live.recv_timeout(Duration::from_secs(15)) {
            Ok(event) => send(frame(&event)),
            Err(RecvTimeoutError::Timeout) => send(": keepalive\n\n".to_string()),
            Err(RecvTimeoutError::Disconnected) => false,
        };
        if !alive {
            return;
        }
    }
}

fn handle(mut req: Request, shared: &Shared) {
    if let Err(e) = authorize(&req, shared) {
        let _ = req.respond(error_response(&e));
        return;
    }
    if *req.method() == Method::Get && req.url().split('?').next() == Some("/v1/events") {
        return stream_events(req, shared);
    }
    let response = match route(&mut req, shared) {
        Ok((status, body)) => json_response(status, &body),
        Err(e) => error_response(&e),
    };
    let _ = req.respond(response);
}

// ------------------------------------------------------------------- start

pub fn random_token() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| anyhow!("no secure random source: {e}"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn write_private(path: &Path, text: &str) -> Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)?.write_all(text.as_bytes())?;
    Ok(())
}

/// What a running daemon left in `daemon.json`, if it still answers.
pub fn running(home: &Path) -> Option<Value> {
    let found: Value = serde_json::from_str(&std::fs::read_to_string(home.join("daemon.json")).ok()?).ok()?;
    let port = found["port"].as_u64()? as u16;
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(400)).ok().map(|_| found)
}

pub struct Options {
    pub port: u16,
    pub dry_run: bool,
    /// A process started alongside the daemon, to stop when the daemon stops.
    pub companion: Option<u32>,
}

/// Stop the daemon running in `home`, and the web interface with it.
/// Returns its process id, or `None` if none was running.
pub fn stop(home: &Path) -> Result<Option<u32>> {
    let note = home.join("daemon.json");
    let Some(found) = running(home) else {
        // Left behind by a daemon that was killed outright.
        let _ = std::fs::remove_file(&note);
        return Ok(None);
    };
    let pid = found["pid"].as_u64().context("daemon.json names no process")? as u32;
    let port = found["port"].as_u64().unwrap_or_default() as u16;
    stop_process(pid);
    // It removes its own note and stops the interface on the way out.
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    for _ in 0..60 {
        if std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_err() {
            let _ = std::fs::remove_file(&note);
            return Ok(Some(pid));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    bail!("process {pid} was asked to stop and is still running")
}

/// Ask another process to stop.
fn stop_process(pid: u32) {
    #[cfg(unix)]
    unsafe {
        libc::kill(pid as libc::pid_t, libc::SIGTERM);
    }
    #[cfg(not(unix))]
    {
        let _ = std::process::Command::new("taskkill").args(["/PID", &pid.to_string(), "/T", "/F"]).output();
    }
}

/// Run the daemon until it is killed.
pub fn serve(home: &Path, options: Options, announce: impl FnOnce(&Shared, &Config)) -> Result<()> {
    if let Some(other) = running(home) {
        bail!("clank is already running here, as process {} (`clank down` stops it)", other["pid"]);
    }
    let cfg = Config::load(&home.join("config.toml"))?;
    let donor = Gh.viewer().context("clank needs a signed-in `gh` to talk to GitHub")?;
    let server =
        Server::http(("127.0.0.1", options.port)).map_err(|e| anyhow!("could not open the local API port: {e}"))?;
    let port = server.server_addr().to_ip().context("the local API has no TCP address")?.port();
    let token = random_token()?;

    let shared = Arc::new(Shared {
        home: home.to_path_buf(),
        port,
        token: token.clone(),
        donor,
        dry_run: options.dry_run,
        bus: Bus::default(),
        live: Mutex::new(BTreeMap::new()),
        dispatch: Mutex::new(()),
        busy: Mutex::new(BTreeMap::new()),
        wake: (Mutex::new(0), Condvar::new()),
    });

    let discovery = home.join("daemon.json");
    let description = json!({
        "port": port, "token": token, "pid": std::process::id(),
        "version": env!("CARGO_PKG_VERSION"), "started": stamp(Utc::now()),
    });
    write_private(&discovery, &serde_json::to_string_pretty(&description)?)?;
    let cleanup = discovery.clone();
    // Runs on Ctrl-C and on a polite kill, so nothing is left behind.
    let companion = options.companion;
    ctrlc::set_handler(move || {
        let _ = std::fs::remove_file(&cleanup);
        if let Some(pid) = companion {
            stop_process(pid);
        }
        std::process::exit(130);
    })
    .context("could not install the interrupt handler")?;

    announce(&shared, &cfg);

    // A previous run may have died mid-unit. Let go of what it was holding.
    let team = agent::build_team(&cfg, home)?;
    {
        let ctx = Ctx {
            cfg: &cfg,
            home,
            forge: &Gh,
            agent: team[0].as_ref(),
            donor: shared.donor.clone(),
            progress: &|_| {},
        };
        for left in runner::recover(&ctx) {
            let message = format!(
                "the last run was interrupted on {}#{} ({}); its claim was released",
                left.repo, left.number, left.kind
            );
            log(&message);
            shared.bus.publish("notice", json!({ "level": "warning", "message": message }));
        }
    }

    // One loop per agent: each is a subscription with usage of its own.
    for agent in &team {
        let (looper, name) = (shared.clone(), agent.name().to_string());
        std::thread::spawn(move || run_loop(looper, name));
    }

    for request in server.incoming_requests() {
        let shared = shared.clone();
        std::thread::spawn(move || handle(request, &shared));
    }
    let _ = std::fs::remove_file(&discovery);
    Ok(())
}

impl Shared {
    pub fn port(&self) -> u16 {
        self.port
    }
    pub fn donor(&self) -> &str {
        &self.donor
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_patches_keep_comments_and_are_validated() {
        let before = clankathome::config::starter("claude");
        let patch = json!({
            "mode": "queue",
            "budget": { "max_units_per_day": 5, "windows": ["22:00-07:00", "sat,sun 00:00-24:00"] },
            "headroom": { "reserve": 0.25 },
            "work": { "kinds": ["triage"] },
        });
        let after = patch_config(&before, &patch).unwrap();
        let cfg = Config::parse(&after).unwrap();
        assert_eq!(cfg.mode, Mode::Queue);
        assert_eq!(cfg.budget.max_units_per_day, 5);
        assert_eq!(cfg.budget.max_units_per_week, 12, "untouched settings stay");
        assert_eq!(cfg.budget.windows.len(), 2);
        assert_eq!(cfg.headroom.reserve, 0.25);
        assert_eq!(cfg.work.kinds, vec![WorkKind::Triage]);
        assert!(after.contains("# How far clank may go without you looking"), "comments survive");

        for bad in [
            json!({ "mode": "yolo" }),
            json!({ "budget": { "windows": ["25:00-26:00"] } }),
            json!({ "budget": { "poll_minutes": 1 } }),
            json!({ "headroom": { "reserve": 4 } }),
            json!({ "agent": { "kind": "command" } }),
            json!({ "work": { "kinds": [] } }),
            json!([]),
        ] {
            assert!(patch_config(&before, &bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_bus_replays_only_what_a_client_missed() {
        let bus = Bus::default();
        for n in 0..60 {
            bus.publish("notice", json!({ "n": n }));
        }
        let (backlog, live) = bus.subscribe(0);
        assert_eq!(backlog.len(), REPLAY, "memory is bounded");
        assert_eq!(backlog.last().unwrap().0, 60);
        let (backlog, _) = bus.subscribe(58);
        assert_eq!(backlog.iter().map(|e| e.0).collect::<Vec<_>>(), [59, 60]);
        bus.publish("gate", json!({ "ok": true }));
        let (id, name, data) = live.recv().unwrap();
        assert_eq!((id, name.as_str()), (61, "gate"));
        assert!(data.contains("\"ts\""), "every event is timestamped");
    }
}
