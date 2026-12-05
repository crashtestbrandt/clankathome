//! Finished work waiting to be posted, and the posting itself.
//!
//! Everything public that carries an agent's words goes out through `submit`,
//! whether a person approved it (`queue` mode) or the donor opted out of
//! looking (`auto` mode).

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::forge::{Forge, NewPr};
use crate::git::Workspace;
use crate::protocol::{Marker, Outcome, marker_of};
use crate::types::{RepoId, WorkKind};
use crate::work::BRANCH_PREFIX;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum State {
    /// Produced in dry-run mode. Can be read, never posted.
    DryRun,
    Pending,
    Submitted,
    Discarded,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::DryRun => "dry-run",
            State::Pending => "pending",
            State::Submitted => "submitted",
            State::Discarded => "discarded",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub created: DateTime<Utc>,
    pub state: State,
    pub repo: RepoId,
    pub kind: WorkKind,
    pub number: u64,
    pub item_title: String,
    /// What the agent reported: `fixed`, `reproduced`, `reviewed`, ...
    pub status: String,
    /// Pull request title (fix only).
    pub title: String,
    /// Exactly what will be posted, disclosure footer included.
    pub body: String,
    pub agent: String,
    pub donor: String,
    pub label: String,
    pub branch: Option<String>,
    pub base: Option<String>,
    pub draft: bool,
    /// One line per changed file (fix only).
    pub changes: Vec<String>,
    pub claim_comment: Option<u64>,
    /// When the claim lapses and other donors may take the work.
    #[serde(default)]
    pub claim_expires: Option<DateTime<Utc>>,
    /// The pull request number or comment id, once submitted.
    pub result_ref: Option<u64>,
    /// Whether clank re-ran the project's checks itself and saw them pass.
    #[serde(default)]
    pub verified: bool,
    /// How long the agent worked, in seconds.
    #[serde(default)]
    pub duration_s: u64,
    pub log: PathBuf,
}

pub struct Outbox {
    dir: PathBuf,
}

impl Outbox {
    pub fn new(home: &Path) -> Outbox {
        Outbox { dir: home.join("outbox") }
    }

    pub fn save(&self, entry: &Entry) -> Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let path = self.dir.join(format!("{}.json", entry.id));
        std::fs::write(path, serde_json::to_string_pretty(entry)?)?;
        Ok(())
    }

    /// All entries, oldest first.
    /// The items with a result that is still waiting: held for approval, or
    /// kept from a dry run.
    pub fn held(&self) -> Vec<(RepoId, WorkKind, u64)> {
        self.list()
            .unwrap_or_default()
            .into_iter()
            .filter(|e| matches!(e.state, State::Pending | State::DryRun))
            .map(|e| (e.repo, e.kind, e.number))
            .collect()
    }

    pub fn list(&self) -> Result<Vec<Entry>> {
        let mut entries = Vec::new();
        let Ok(dir) = std::fs::read_dir(&self.dir) else {
            return Ok(entries);
        };
        for f in dir.filter_map(|e| e.ok()) {
            if f.path().extension().is_some_and(|x| x == "json") {
                let text = std::fs::read_to_string(f.path())?;
                let entry = serde_json::from_str(&text).with_context(|| format!("reading {}", f.path().display()))?;
                entries.push(entry);
            }
        }
        entries.sort_by_key(|e: &Entry| e.created);
        Ok(entries)
    }

    /// Find one entry by id, or by any unambiguous part of it.
    pub fn find(&self, needle: &str) -> Result<Entry> {
        let mut matches: Vec<Entry> = self.list()?.into_iter().filter(|e| e.id.contains(needle)).collect();
        if let Some(i) = matches.iter().position(|e| e.id == needle) {
            return Ok(matches.swap_remove(i));
        }
        match matches.len() {
            0 => bail!("no outbox entry matches `{needle}`"),
            1 => Ok(matches.remove(0)),
            n => bail!("`{needle}` matches {n} outbox entries; be more specific"),
        }
    }
}

fn done_marker(entry: &Entry, outcome: Outcome, reference: Option<u64>) -> String {
    Marker::Done { kind: entry.kind, donor: entry.donor.clone(), agent: entry.agent.clone(), outcome, reference }
        .render()
}

/// Turn the claim comment into the final word on this attempt, or post one
/// if the claim is gone.
fn conclude(forge: &dyn Forge, entry: &Entry, body: &str) -> Result<u64> {
    if let Some(id) = entry.claim_comment
        && forge.edit_comment(&entry.repo, id, body).is_ok()
    {
        return Ok(id);
    }
    forge.post_comment(&entry.repo, entry.number, body)
}

/// Post a pending entry. On success the entry is marked submitted and saved.
pub fn submit(entry: &mut Entry, forge: &dyn Forge, home: &Path) -> Result<()> {
    match entry.state {
        State::Pending => {}
        State::DryRun => bail!("{} was produced in dry-run mode and cannot be posted", entry.id),
        other => bail!("{} is already {}", entry.id, other.as_str()),
    }
    // Time has passed since the work was done. Make sure it is still wanted.
    let item = forge.item(&entry.repo, entry.number)?;
    if !item.open || !item.labels.contains(&entry.label) {
        bail!(
            "{}#{} is closed or no longer labeled `{}`; nothing was posted (use `clank outbox discard {}`)",
            entry.repo,
            entry.number,
            entry.label,
            entry.id
        );
    }

    // If the claim lapsed while this sat in the outbox, another donor may
    // have delivered already. Do not post a duplicate.
    let delivered = forge.comments(&entry.repo, entry.number)?.iter().any(|c| {
        matches!(marker_of(c), Some(Marker::Done { kind, outcome, .. })
            if kind == entry.kind && outcome != Outcome::Abandoned && !c.author.eq_ignore_ascii_case(&entry.donor))
    });
    if delivered {
        bail!(
            "another donor already delivered {} work on {}#{}; nothing was posted (use `clank outbox discard {}`)",
            entry.kind,
            entry.repo,
            entry.number,
            entry.id
        );
    }

    let reference = match entry.kind {
        WorkKind::Fix => {
            let branch = entry.branch.clone().context("fix entry without a branch")?;
            let base = entry.base.clone().context("fix entry without a base branch")?;
            let manifest = crate::work::fetch_manifest(forge, &entry.repo)?
                .context("the project has removed its manifest; nothing was posted")??;
            let open = forge.open_prs(&entry.repo)?.iter().filter(|p| p.head_ref.starts_with(BRANCH_PREFIX)).count();
            if open as u32 >= manifest.policy.max_open_prs {
                bail!(
                    "{} is at its cap of {} open donated PRs; try again later",
                    entry.repo,
                    manifest.policy.max_open_prs
                );
            }
            let ws = Workspace::prepare(&home.join("work"), &entry.repo, &forge.git_url(&entry.repo))?;
            if !ws.has_branch(&branch) {
                bail!("branch {branch} is missing from the local workspace");
            }
            // A donor who owns the project cannot fork it; the branch goes to
            // the project itself.
            let fork = if entry.repo.owner.eq_ignore_ascii_case(&entry.donor) {
                entry.repo.clone()
            } else {
                forge.ensure_fork(&entry.repo)?
            };
            // A brand-new fork can take a few seconds to accept pushes.
            let mut attempt = 0;
            loop {
                match ws.push(&forge.git_url(&fork), &branch, forge.push_needs_auth()) {
                    Ok(()) => break,
                    Err(e) if attempt >= 4 => return Err(e.context(format!("pushing to {fork}"))),
                    Err(_) => {
                        attempt += 1;
                        std::thread::sleep(Duration::from_secs(3));
                    }
                }
            }
            let pr = forge.create_pr(
                &entry.repo,
                &NewPr {
                    title: entry.title.clone(),
                    body: entry.body.clone(),
                    head: format!("{}:{branch}", fork.owner),
                    base,
                    draft: entry.draft,
                },
            )?;
            let note = format!(
                "{}\n🤖 **clank@home** · @{}'s `{}` agent opened #{pr} for this.",
                done_marker(entry, Outcome::Pr, Some(pr)),
                entry.donor,
                entry.agent
            );
            conclude(forge, entry, &note)?;
            pr
        }
        WorkKind::Triage | WorkKind::Review => {
            let outcome = if entry.kind == WorkKind::Triage { Outcome::Report } else { Outcome::Review };
            let body = format!("{}\n{}", done_marker(entry, outcome, None), entry.body);
            conclude(forge, entry, &body)?
        }
    };

    entry.state = State::Submitted;
    entry.result_ref = Some(reference);
    Outbox::new(home).save(entry)
}

/// Give up on an attempt publicly, so other donors may pick the work up.
pub fn release(forge: &dyn Forge, repo: &RepoId, comment: u64, kind: WorkKind, donor: &str, agent: &str) -> Result<()> {
    let marker =
        Marker::Done { kind, donor: donor.into(), agent: agent.into(), outcome: Outcome::Abandoned, reference: None };
    let body = format!(
        "{}\n🤖 **clank@home** · @{donor}'s `{agent}` agent attempted this ({kind}) and stopped without a result.",
        marker.render()
    );
    forge.edit_comment(repo, comment, &body)
}

/// Drop a pending entry and release its claim.
pub fn discard(entry: &mut Entry, forge: &dyn Forge, home: &Path) -> Result<()> {
    if entry.state == State::Submitted {
        bail!("{} was already submitted", entry.id);
    }
    if entry.state == State::Pending
        && let Some(id) = entry.claim_comment
    {
        release(forge, &entry.repo, id, entry.kind, &entry.donor, &entry.agent)?;
    }
    entry.state = State::Discarded;
    Outbox::new(home).save(entry)
}
