use std::fmt;
use std::str::FromStr;

use anyhow::{Error, Result, bail};
use serde::{Deserialize, Serialize};

/// A GitHub repository, `owner/name`.
///
/// Repo ids arrive from registries and config files, so the parts are
/// restricted to characters that are safe in paths, URLs and argv.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct RepoId {
    pub owner: String,
    pub name: String,
}

fn valid_part(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && s != "."
        && s != ".."
        && !s.starts_with('-')
        && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

impl RepoId {
    /// Filesystem-safe form, used for workspace and outbox names.
    pub fn slug(&self) -> String {
        format!("{}__{}", self.owner, self.name)
    }
}

impl FromStr for RepoId {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self> {
        match s.split_once('/') {
            Some((owner, name)) if valid_part(owner) && valid_part(name) => {
                Ok(RepoId { owner: owner.to_string(), name: name.to_string() })
            }
            _ => bail!("invalid repository `{s}`: expected `owner/name`"),
        }
    }
}

impl TryFrom<String> for RepoId {
    type Error = Error;
    fn try_from(s: String) -> Result<Self> {
        s.parse()
    }
}

impl From<RepoId> for String {
    fn from(r: RepoId) -> String {
        r.to_string()
    }
}

impl fmt::Display for RepoId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.owner, self.name)
    }
}

/// The kinds of work a project can request and a donor can offer.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum WorkKind {
    /// Fix a labeled issue and open a draft pull request.
    Fix,
    /// Reproduce a labeled bug report and post the findings.
    Triage,
    /// Review a labeled pull request and post the findings.
    Review,
}

impl WorkKind {
    pub const ALL: [WorkKind; 3] = [WorkKind::Fix, WorkKind::Triage, WorkKind::Review];

    pub fn as_str(self) -> &'static str {
        match self {
            WorkKind::Fix => "fix",
            WorkKind::Triage => "triage",
            WorkKind::Review => "review",
        }
    }
}

impl FromStr for WorkKind {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self> {
        match s {
            "fix" => Ok(WorkKind::Fix),
            "triage" => Ok(WorkKind::Triage),
            "review" => Ok(WorkKind::Review),
            _ => bail!("unknown work kind `{s}`"),
        }
    }
}

impl fmt::Display for WorkKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A yes/no decision with the reason a person would want to read.
#[derive(Debug, Clone)]
pub struct Verdict {
    pub ok: bool,
    pub reason: String,
}

impl Verdict {
    pub fn yes(reason: impl Into<String>) -> Self {
        Verdict { ok: true, reason: reason.into() }
    }
    pub fn no(reason: impl Into<String>) -> Self {
        Verdict { ok: false, reason: reason.into() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repo_id_rejects_unsafe_input() {
        assert!("rust-lang/cargo".parse::<RepoId>().is_ok());
        for bad in ["", "a", "a/b/c", "../x", "a/..", "-a/b", "a/b c", "a/b;rm"] {
            assert!(bad.parse::<RepoId>().is_err(), "{bad}");
        }
    }
}
