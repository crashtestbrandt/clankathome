//! Deciding whether now is a good time to donate: time windows, unit caps,
//! and how much of the subscription is really left over.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Datelike, Duration, Local, Timelike, Utc};
use serde::{Deserialize, Serialize};

use crate::config::{BudgetCfg, HeadroomCfg};
use crate::types::{RepoId, Verdict, WorkKind};

/// A recurring local-time window, e.g. `mon-fri 22:00-07:00`.
#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    days: [bool; 7],
    start: u32,
    end: u32,
}

const DAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

fn day_index(s: &str) -> Result<usize> {
    DAYS.iter().position(|d| *d == s).with_context(|| format!("unknown day `{s}`"))
}

fn minutes(s: &str) -> Result<u32> {
    let (h, m) = s.split_once(':').with_context(|| format!("bad time `{s}`, expected HH:MM"))?;
    let (h, m): (u32, u32) = (h.parse()?, m.parse()?);
    if h > 24 || m > 59 || (h == 24 && m != 0) {
        bail!("bad time `{s}`");
    }
    Ok(h * 60 + m)
}

impl Window {
    pub fn parse(spec: &str) -> Result<Window> {
        let lower = spec.trim().to_ascii_lowercase();
        let parts: Vec<&str> = lower.split_whitespace().collect();
        let (days_spec, time_spec) = match parts.as_slice() {
            [t] => (None, *t),
            [d, t] => (Some(*d), *t),
            _ => bail!("bad window `{spec}`: expected `[days] HH:MM-HH:MM`"),
        };
        let mut days = [days_spec.is_none(); 7];
        if let Some(ds) = days_spec {
            for item in ds.split(',') {
                match item.split_once('-') {
                    Some((a, b)) => {
                        let (a, b) = (day_index(a)?, day_index(b)?);
                        let mut i = a;
                        loop {
                            days[i] = true;
                            if i == b {
                                break;
                            }
                            i = (i + 1) % 7;
                        }
                    }
                    None => days[day_index(item)?] = true,
                }
            }
        }
        let (s, e) = time_spec.split_once('-').with_context(|| format!("bad window `{spec}`"))?;
        Ok(Window { days, start: minutes(s).context(spec.to_string())?, end: minutes(e).context(spec.to_string())? })
    }

    /// `weekday` counts from Monday = 0. A window whose end is not after its
    /// start runs past midnight and belongs to the day it starts on.
    pub fn contains(&self, weekday: usize, minute: u32) -> bool {
        if self.start < self.end {
            self.days[weekday] && minute >= self.start && minute < self.end
        } else {
            (self.days[weekday] && minute >= self.start) || (self.days[(weekday + 6) % 7] && minute < self.end)
        }
    }
}

pub fn in_windows(windows: &[Window], now: DateTime<Local>) -> bool {
    let wd = now.weekday().num_days_from_monday() as usize;
    let min = now.hour() * 60 + now.minute();
    windows.is_empty() || windows.iter().any(|w| w.contains(wd, min))
}

/// Donating can be paused, indefinitely or until a moment, by a file in the
/// home directory. A file is used so that a running daemon notices.
pub fn pause(home: &Path, until: Option<DateTime<Utc>>) -> Result<()> {
    std::fs::create_dir_all(home)?;
    let text = until.map(|t| t.to_rfc3339()).unwrap_or_else(|| "indefinitely".to_string());
    std::fs::write(home.join("paused"), text)?;
    Ok(())
}

pub fn resume(home: &Path) -> Result<bool> {
    match std::fs::remove_file(home.join("paused")) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// `None`: not paused. `Some(None)`: paused until resumed. `Some(Some(t))`:
/// paused until `t`. A pause whose time has passed clears itself.
pub fn paused(home: &Path, now: DateTime<Utc>) -> Option<Option<DateTime<Utc>>> {
    let text = std::fs::read_to_string(home.join("paused")).ok()?;
    match DateTime::parse_from_rfc3339(text.trim()) {
        Ok(t) if t.with_timezone(&Utc) <= now => {
            let _ = std::fs::remove_file(home.join("paused"));
            None
        }
        Ok(t) => Some(Some(t.with_timezone(&Utc))),
        Err(_) => Some(None),
    }
}

/// Parse `90m`, `2h` or `3d`.
pub fn parse_span(s: &str) -> Result<Duration> {
    let s = s.trim();
    let (digits, unit) = s.split_at(s.len().saturating_sub(1));
    let n: i64 =
        digits.parse().ok().filter(|n| *n > 0).with_context(|| format!("bad duration `{s}`: try 90m, 2h or 3d"))?;
    Ok(match unit {
        "m" => Duration::minutes(n),
        "h" => Duration::hours(n),
        "d" => Duration::days(n),
        _ => bail!("bad duration `{s}`: try 90m, 2h or 3d"),
    })
}

/// One agent run, successful or not. Every run spends subscription, so every
/// run counts against the budget.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LedgerEntry {
    pub ts: DateTime<Utc>,
    pub repo: RepoId,
    pub kind: WorkKind,
    pub number: u64,
    pub agent: String,
    pub outcome: String,
    pub duration_s: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
}

pub struct Ledger {
    path: PathBuf,
}

impl Ledger {
    pub fn new(home: &Path) -> Ledger {
        Ledger { path: home.join("ledger.jsonl") }
    }

    pub fn append(&self, entry: &LedgerEntry) -> Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut f = OpenOptions::new().create(true).append(true).open(&self.path)?;
        writeln!(f, "{}", serde_json::to_string(entry)?)?;
        Ok(())
    }

    pub fn entries(&self) -> Result<Vec<LedgerEntry>> {
        let text = match std::fs::read_to_string(&self.path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e.into()),
        };
        Ok(text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect())
    }
}

pub fn units_since(entries: &[LedgerEntry], since: DateTime<Utc>) -> u32 {
    entries.iter().filter(|e| e.ts > since).count() as u32
}

pub fn check_budget(cfg: &BudgetCfg, entries: &[LedgerEntry], now: DateTime<Utc>) -> Verdict {
    let day = units_since(entries, now - Duration::hours(24));
    let week = units_since(entries, now - Duration::days(7));
    if day >= cfg.max_units_per_day {
        return Verdict::no(format!("daily cap reached ({day}/{} units in the last 24h)", cfg.max_units_per_day));
    }
    if week >= cfg.max_units_per_week {
        return Verdict::no(format!("weekly cap reached ({week}/{} units in the last 7 days)", cfg.max_units_per_week));
    }
    Verdict::yes(format!("{day}/{} units today, {week}/{} this week", cfg.max_units_per_day, cfg.max_units_per_week))
}

/// One rate-limit window as reported by an agent CLI.
#[derive(Debug, Clone, PartialEq)]
pub struct LimitWindow {
    pub name: String,
    /// Fraction used, 0.0 to 1.0.
    pub utilization: f64,
    pub resets_at: DateTime<Utc>,
    pub length: Duration,
}

/// What the subscription says about its own usage.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Headroom {
    pub windows: Vec<LimitWindow>,
    /// The account is drawing on paid overage. Never donate from that.
    pub overage: bool,
    /// The provider is currently refusing or throttling requests.
    pub limited: bool,
}

/// Is there usage to spare right now?
///
/// For long windows the test is pace: with `e` the fraction of the window
/// elapsed and `u` the fraction used, donating is fine while `u + reserve <= e`.
/// A donor who is on track to leave allowance unspent gives it away; one who is
/// on track to need all of it keeps it. Short windows just need room left.
pub fn check_headroom(h: &Headroom, cfg: &HeadroomCfg, now: DateTime<Utc>) -> Verdict {
    if h.overage {
        return Verdict::no("the account is using paid overage");
    }
    if h.limited {
        return Verdict::no("the provider is rate limiting this account");
    }
    let mut notes = Vec::new();
    for w in &h.windows {
        if w.resets_at <= now || w.length <= Duration::zero() {
            continue;
        }
        let remaining = (w.resets_at - now).num_seconds() as f64;
        let elapsed = (1.0 - remaining / w.length.num_seconds() as f64).clamp(0.0, 1.0);
        let pct = |f: f64| format!("{:.0}%", f * 100.0);
        if w.length >= Duration::hours(24) {
            if w.utilization + cfg.reserve > elapsed {
                return Verdict::no(format!(
                    "{}: {} used with {} of the window elapsed; donating once usage is {} under pace",
                    w.name,
                    pct(w.utilization),
                    pct(elapsed),
                    pct(cfg.reserve)
                ));
            }
            notes.push(format!("{}: {} used, {} elapsed", w.name, pct(w.utilization), pct(elapsed)));
        } else {
            if w.utilization > cfg.max_short_window {
                return Verdict::no(format!(
                    "{}: {} used, above the {} ceiling",
                    w.name,
                    pct(w.utilization),
                    pct(cfg.max_short_window)
                ));
            }
            notes.push(format!("{}: {} used", w.name, pct(w.utilization)));
        }
    }
    if notes.is_empty() { Verdict::yes("no active usage windows reported") } else { Verdict::yes(notes.join("; ")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_parse_and_wrap_midnight() {
        let w = Window::parse("mon-fri 22:00-07:00").unwrap();
        assert!(w.contains(0, 23 * 60)); // Monday 23:00
        assert!(w.contains(5, 6 * 60)); // Saturday 06:00, still Friday's window
        assert!(!w.contains(5, 23 * 60)); // Saturday 23:00
        assert!(!w.contains(0, 6 * 60)); // Monday 06:00 belongs to Sunday
        assert!(!w.contains(2, 12 * 60));

        let all = Window::parse("00:00-24:00").unwrap();
        assert!(all.contains(3, 0) && all.contains(3, 1439));

        let wrap_days = Window::parse("sat-mon 09:00-17:00").unwrap();
        assert!(wrap_days.contains(6, 600) && wrap_days.contains(0, 600) && !wrap_days.contains(1, 600));

        for bad in ["", "9-5", "fun 09:00-17:00", "09:00-25:00", "a b c"] {
            assert!(Window::parse(bad).is_err(), "{bad}");
        }
    }

    fn week(utilization: f64, elapsed: f64, now: DateTime<Utc>) -> Headroom {
        let length = Duration::days(7);
        let remaining = Duration::seconds(((1.0 - elapsed) * length.num_seconds() as f64) as i64);
        Headroom {
            windows: vec![LimitWindow { name: "seven_day".into(), utilization, resets_at: now + remaining, length }],
            ..Default::default()
        }
    }

    #[test]
    fn headroom_follows_the_pace_line() {
        let now = Utc::now();
        let cfg = HeadroomCfg::default(); // reserve 0.15
        assert!(!check_headroom(&week(0.0, 0.05, now), &cfg, now).ok, "too early in the week to know");
        assert!(check_headroom(&week(0.10, 0.50, now), &cfg, now).ok, "well under pace");
        assert!(!check_headroom(&week(0.40, 0.50, now), &cfg, now).ok, "inside the reserve");
        assert!(!check_headroom(&week(0.90, 0.95, now), &cfg, now).ok, "donor needs the rest");
        assert!(check_headroom(&week(0.80, 0.99, now), &cfg, now).ok, "use it or lose it");
    }

    #[test]
    fn overage_and_short_windows_block() {
        let now = Utc::now();
        let cfg = HeadroomCfg::default();
        let mut h = week(0.1, 0.9, now);
        h.overage = true;
        assert!(!check_headroom(&h, &cfg, now).ok);

        let short = Headroom {
            windows: vec![LimitWindow {
                name: "five_hour".into(),
                utilization: 0.7,
                resets_at: now + Duration::hours(2),
                length: Duration::hours(5),
            }],
            ..Default::default()
        };
        assert!(!check_headroom(&short, &cfg, now).ok);
        // A window that has already reset says nothing about current usage.
        let stale = Headroom {
            windows: vec![LimitWindow {
                name: "five_hour".into(),
                utilization: 0.99,
                resets_at: now - Duration::minutes(1),
                length: Duration::hours(5),
            }],
            ..Default::default()
        };
        assert!(check_headroom(&stale, &cfg, now).ok);
    }

    #[test]
    fn pauses_expire_on_their_own() {
        let dir = tempfile::tempdir().unwrap();
        let now = Utc::now();
        assert_eq!(paused(dir.path(), now), None);
        pause(dir.path(), None).unwrap();
        assert_eq!(paused(dir.path(), now), Some(None));
        pause(dir.path(), Some(now + Duration::hours(2))).unwrap();
        assert!(matches!(paused(dir.path(), now), Some(Some(_))));
        assert_eq!(paused(dir.path(), now + Duration::hours(3)), None, "an elapsed pause clears itself");
        assert!(!resume(dir.path()).unwrap());
        assert_eq!(parse_span("90m").unwrap(), Duration::minutes(90));
        assert!(parse_span("soon").is_err() && parse_span("0h").is_err());
    }

    #[test]
    fn budget_caps_count_recent_units() {
        let now = Utc::now();
        let entry = |hours_ago: i64| LedgerEntry {
            ts: now - Duration::hours(hours_ago),
            repo: "a/b".parse().unwrap(),
            kind: WorkKind::Fix,
            number: 1,
            agent: "claude".into(),
            outcome: "queued".into(),
            duration_s: 1,
            cost_usd: None,
        };
        let cfg = BudgetCfg { max_units_per_day: 2, max_units_per_week: 3, ..Default::default() };
        assert!(check_budget(&cfg, &[entry(1)], now).ok);
        assert!(!check_budget(&cfg, &[entry(1), entry(2)], now).ok);
        assert!(!check_budget(&cfg, &[entry(30), entry(50), entry(70)], now).ok);
        assert!(check_budget(&cfg, &[entry(30), entry(200), entry(300)], now).ok);
    }
}
