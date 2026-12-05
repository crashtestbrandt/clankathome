//! Curated lists of opted-in projects.
//!
//! A registry only points at repositories. The manifest in each repository
//! stays the authority: a listed project without a valid manifest gets nothing.

use std::collections::HashSet;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::budget::LedgerEntry;
use crate::config::Config;
use crate::forge::Forge;
use crate::types::RepoId;

pub const SCHEMA: u32 = 1;
pub const DEFAULT_PATH: &str = "registry.toml";

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Registry {
    pub schema: u32,
    pub name: Option<String>,
    #[serde(default, rename = "project")]
    pub projects: Vec<RegistryProject>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegistryProject {
    pub repo: RepoId,
    #[serde(default)]
    pub tags: Vec<String>,
    pub note: Option<String>,
}

impl Registry {
    pub fn parse(text: &str) -> Result<Registry> {
        let r: Registry = toml::from_str(text).context("registry is not valid")?;
        if r.schema != SCHEMA {
            bail!("registry schema {} is not supported (this client understands {SCHEMA})", r.schema);
        }
        Ok(r)
    }

    /// Load from a local file, or from `github:owner/repo[/path]`.
    pub fn load(source: &str, forge: &dyn Forge) -> Result<Registry> {
        let text = match source.strip_prefix("github:") {
            Some(spec) => {
                let mut parts = spec.splitn(3, '/');
                let (Some(owner), Some(name)) = (parts.next(), parts.next()) else {
                    bail!("bad registry `{source}`: expected github:owner/repo[/path]");
                };
                let repo: RepoId = format!("{owner}/{name}").parse()?;
                let path = parts.next().unwrap_or(DEFAULT_PATH);
                forge.file(&repo, path)?.with_context(|| format!("{repo} has no {path}"))?
            }
            None => std::fs::read_to_string(source).with_context(|| format!("reading registry {source}"))?,
        };
        Self::parse(&text).with_context(|| format!("in registry {source}"))
    }
}

/// The projects a donor might work, and how each was found.
#[derive(Debug, Default)]
pub struct Resolved {
    /// In the order to try them.
    pub repos: Vec<RepoId>,
    /// Those found only by topic search: nobody vetted them.
    pub discovered: HashSet<RepoId>,
    pub warnings: Vec<String>,
}

/// The projects to consider, in the order to try them: the donor's own picks,
/// then registry projects, then projects discovered by topic. Within each
/// group the one served longest ago comes first, so donations rotate instead
/// of piling onto one project.
pub fn resolve(config: &Config, forge: &dyn Forge, ledger: &[LedgerEntry]) -> Resolved {
    let cfg = &config.projects;
    let mut warnings = Vec::new();
    let mut seen = HashSet::new();
    let last_served = |r: &RepoId| ledger.iter().filter(|e| &e.repo == r).map(|e| e.ts).max();

    let mut picked: Vec<RepoId> = cfg.repos.iter().filter(|r| seen.insert((*r).clone())).cloned().collect();
    picked.sort_by_key(last_served);

    let mut listed = Vec::new();
    for source in &cfg.registries {
        match Registry::load(source, forge) {
            Ok(reg) => {
                for p in reg.projects {
                    let wanted = cfg.tags.is_empty() || p.tags.iter().any(|t| cfg.tags.contains(t));
                    if wanted && seen.insert(p.repo.clone()) {
                        listed.push(p.repo);
                    }
                }
            }
            Err(e) => warnings.push(format!("skipping registry {source}: {e:#}")),
        }
    }
    listed.sort_by_key(last_served);

    let mut found = Vec::new();
    if config.discover.enabled {
        for topic in &config.discover.topics {
            match forge.search_topic(topic, config.discover.min_stars, config.discover.limit) {
                Ok(repos) => found.extend(repos.into_iter().filter(|r| seen.insert(r.clone()))),
                Err(e) => warnings.push(format!("skipping topic {topic}: {e:#}")),
            }
        }
    }
    found.sort_by_key(last_served);

    let discovered = found.iter().cloned().collect();
    picked.extend(listed);
    picked.extend(found);
    Resolved { repos: picked, discovered, warnings }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::fake::FakeForge;

    #[test]
    fn parses_and_rejects() {
        let r = Registry::parse(
            "schema = 1\nname = \"t\"\n[[project]]\nrepo = \"a/b\"\ntags = [\"rust\"]\n[[project]]\nrepo = \"c/d\"\n",
        )
        .unwrap();
        assert_eq!(r.projects.len(), 2);
        assert!(Registry::parse("schema = 1\n[[project]]\nrepo = \"../etc\"\n").is_err());
        assert!(Registry::parse("schema = 9\n").is_err());
    }

    #[test]
    fn resolve_orders_picks_first_and_filters_tags() {
        let forge = FakeForge::new("donor");
        let reg: RepoId = "lists/curated".parse().unwrap();
        forge.with(&reg, |r| {
            r.files.insert(
                "registry.toml".into(),
                "schema = 1\n[[project]]\nrepo = \"x/rusty\"\ntags = [\"rust\"]\n[[project]]\nrepo = \"x/pythonic\"\ntags = [\"python\"]\n[[project]]\nrepo = \"me/mine\"\ntags = [\"rust\"]\n".into(),
            );
        });
        forge
            .state
            .lock()
            .unwrap()
            .topics
            .insert("clankathome".into(), vec!["wild/find".parse().unwrap(), "x/rusty".parse().unwrap()]);
        let mut cfg = Config::default();
        cfg.projects.repos = vec!["me/mine".parse().unwrap()];
        cfg.projects.registries = vec!["github:lists/curated".into(), "/nonexistent/registry.toml".into()];
        cfg.projects.tags = vec!["rust".into()];

        let r = resolve(&cfg, &forge, &[]);
        let names: Vec<String> = r.repos.iter().map(|r| r.to_string()).collect();
        assert_eq!(names, ["me/mine", "x/rusty"], "discovery is off unless asked for");
        assert_eq!(r.warnings.len(), 1);

        cfg.discover.enabled = true;
        let r = resolve(&cfg, &forge, &[]);
        let names: Vec<String> = r.repos.iter().map(|r| r.to_string()).collect();
        assert_eq!(names, ["me/mine", "x/rusty", "wild/find"], "discovered projects come last");
        let found: Vec<String> = r.discovered.iter().map(|r| r.to_string()).collect();
        assert_eq!(found, ["wild/find"], "a project also on a registry counts as listed");
    }
}
