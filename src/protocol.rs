//! Coordination without a server: claims and results are GitHub comments
//! that begin with a machine-readable marker.
//!
//! ```text
//! <!-- clank:claim v=1 kind=fix donor=alice agent=claude expires=2026-12-06T12:00:00Z -->
//! <!-- clank:done v=1 kind=fix donor=alice agent=claude outcome=pr ref=42 -->
//! ```
//!
//! A marker only counts when it opens the comment and its `donor` matches the
//! comment's author, so nobody can claim or finish work in someone else's name.
//! A future coordinator replaces this module's role without changing manifests.

use std::collections::HashMap;

use chrono::{DateTime, SecondsFormat, Utc};

use crate::types::WorkKind;

pub const VERSION: &str = "1";

#[derive(Debug, Clone, PartialEq)]
pub struct Comment {
    pub id: u64,
    pub author: String,
    pub body: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// A pull request was opened; `reference` is its number.
    Pr,
    /// A triage report was posted in this comment.
    Report,
    /// A review was posted in this comment.
    Review,
    /// The attempt ended without a result.
    Abandoned,
}

impl Outcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Outcome::Pr => "pr",
            Outcome::Report => "report",
            Outcome::Review => "review",
            Outcome::Abandoned => "abandoned",
        }
    }
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "pr" => Outcome::Pr,
            "report" => Outcome::Report,
            "review" => Outcome::Review,
            "abandoned" => Outcome::Abandoned,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Marker {
    Claim { kind: WorkKind, donor: String, agent: String, expires: DateTime<Utc> },
    Done { kind: WorkKind, donor: String, agent: String, outcome: Outcome, reference: Option<u64> },
}

impl Marker {
    pub fn kind(&self) -> WorkKind {
        match self {
            Marker::Claim { kind, .. } | Marker::Done { kind, .. } => *kind,
        }
    }
    pub fn donor(&self) -> &str {
        match self {
            Marker::Claim { donor, .. } | Marker::Done { donor, .. } => donor,
        }
    }

    pub fn render(&self) -> String {
        match self {
            Marker::Claim { kind, donor, agent, expires } => format!(
                "<!-- clank:claim v={VERSION} kind={kind} donor={donor} agent={agent} expires={} -->",
                expires.to_rfc3339_opts(SecondsFormat::Secs, true)
            ),
            Marker::Done { kind, donor, agent, outcome, reference } => {
                let r = reference.map(|n| format!(" ref={n}")).unwrap_or_default();
                format!(
                    "<!-- clank:done v={VERSION} kind={kind} donor={donor} agent={agent} outcome={}{r} -->",
                    outcome.as_str()
                )
            }
        }
    }

    /// Parse the marker that opens a comment body, if there is one.
    pub fn parse(body: &str) -> Option<Marker> {
        let rest = body.trim_start().strip_prefix("<!--")?;
        let inner = rest.split_once("-->")?.0;
        let mut tokens = inner.split_whitespace();
        let tag = tokens.next()?;
        let fields: HashMap<&str, &str> = tokens.filter_map(|t| t.split_once('=')).collect();
        if fields.get("v").copied() != Some(VERSION) {
            return None;
        }
        let kind: WorkKind = fields.get("kind")?.parse().ok()?;
        let donor = fields.get("donor")?.to_string();
        let agent = fields.get("agent")?.to_string();
        match tag {
            "clank:claim" => {
                let expires = DateTime::parse_from_rfc3339(fields.get("expires")?).ok()?.with_timezone(&Utc);
                Some(Marker::Claim { kind, donor, agent, expires })
            }
            "clank:done" => Some(Marker::Done {
                kind,
                donor,
                agent,
                outcome: Outcome::parse(fields.get("outcome")?)?,
                reference: fields.get("ref").and_then(|r| r.parse().ok()),
            }),
            _ => None,
        }
    }
}

/// The marker on a comment, if it is one its author was entitled to write.
pub fn marker_of(c: &Comment) -> Option<Marker> {
    Marker::parse(&c.body).filter(|m| m.donor().eq_ignore_ascii_case(&c.author))
}

#[derive(Debug, Clone, PartialEq)]
pub enum Availability {
    Free,
    Claimed {
        by: String,
        until: DateTime<Utc>,
    },
    /// A result already exists for this kind of work.
    Done,
    /// Too many attempts were abandoned; leave it for a human.
    Exhausted,
}

/// Whether an issue or PR is open for a new attempt of `kind`.
pub fn availability(comments: &[Comment], kind: WorkKind, now: DateTime<Utc>, max_attempts: u32) -> Availability {
    let mut abandoned = 0;
    let mut live: Option<(String, DateTime<Utc>)> = None;
    for c in comments {
        match marker_of(c) {
            Some(Marker::Done { kind: k, outcome, .. }) if k == kind => {
                if outcome == Outcome::Abandoned {
                    abandoned += 1;
                } else {
                    return Availability::Done;
                }
            }
            Some(Marker::Claim { kind: k, donor, expires, .. }) if k == kind && expires > now => {
                live.get_or_insert((donor, expires));
            }
            // An expired claim is an attempt that never reported back.
            Some(Marker::Claim { kind: k, .. }) if k == kind => abandoned += 1,
            _ => {}
        }
    }
    if let Some((by, until)) = live {
        return Availability::Claimed { by, until };
    }
    if abandoned >= max_attempts {
        return Availability::Exhausted;
    }
    Availability::Free
}

/// When several donors claim at once, the earliest live claim wins.
pub fn claim_winner(comments: &[Comment], kind: WorkKind, now: DateTime<Utc>) -> Option<&Comment> {
    comments
        .iter()
        .filter(|c| matches!(marker_of(c), Some(Marker::Claim { kind: k, expires, .. }) if k == kind && expires > now))
        .min_by_key(|c| c.id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    fn comment(id: u64, author: &str, body: String) -> Comment {
        Comment { id, author: author.into(), body, created_at: Utc::now() }
    }

    fn claim(donor: &str, expires: DateTime<Utc>) -> String {
        Marker::Claim { kind: WorkKind::Fix, donor: donor.into(), agent: "claude".into(), expires }.render()
            + "\nworking on it"
    }

    #[test]
    fn markers_round_trip() {
        let now = DateTime::parse_from_rfc3339("2026-12-06T12:00:00Z").unwrap().with_timezone(&Utc);
        let c = Marker::Claim { kind: WorkKind::Triage, donor: "alice".into(), agent: "codex".into(), expires: now };
        assert_eq!(Marker::parse(&c.render()), Some(c));
        let d = Marker::Done {
            kind: WorkKind::Fix,
            donor: "bob".into(),
            agent: "claude".into(),
            outcome: Outcome::Pr,
            reference: Some(42),
        };
        assert_eq!(Marker::parse(&format!("{}\n\nbody", d.render())), Some(d));
    }

    #[test]
    fn markers_must_open_the_comment_and_match_the_author() {
        let later = Utc::now() + Duration::hours(1);
        let quoted = format!("look at this:\n{}", claim("alice", later));
        assert_eq!(Marker::parse(&quoted), None);
        let forged = comment(1, "mallory", claim("alice", later));
        assert_eq!(marker_of(&forged), None);
    }

    #[test]
    fn availability_follows_claims_and_results() {
        let now = Utc::now();
        let live = comment(1, "alice", claim("alice", now + Duration::hours(1)));
        let stale = comment(2, "bob", claim("bob", now - Duration::hours(1)));
        assert_eq!(availability(&[], WorkKind::Fix, now, 2), Availability::Free);
        assert!(matches!(
            availability(std::slice::from_ref(&live), WorkKind::Fix, now, 2),
            Availability::Claimed { .. }
        ));
        // A claim for one kind does not block another kind.
        assert_eq!(availability(std::slice::from_ref(&live), WorkKind::Triage, now, 2), Availability::Free);
        assert_eq!(availability(std::slice::from_ref(&stale), WorkKind::Fix, now, 2), Availability::Free);
        assert_eq!(availability(&[stale.clone(), stale.clone()], WorkKind::Fix, now, 2), Availability::Exhausted);
        let done = Marker::Done {
            kind: WorkKind::Fix,
            donor: "alice".into(),
            agent: "claude".into(),
            outcome: Outcome::Pr,
            reference: Some(7),
        };
        assert_eq!(availability(&[comment(3, "alice", done.render())], WorkKind::Fix, now, 2), Availability::Done);
    }

    #[test]
    fn earliest_live_claim_wins() {
        let now = Utc::now();
        let a = comment(10, "alice", claim("alice", now + Duration::hours(1)));
        let b = comment(11, "bob", claim("bob", now + Duration::hours(1)));
        assert_eq!(claim_winner(&[b, a], WorkKind::Fix, now).unwrap().id, 10);
    }
}
