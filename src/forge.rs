//! Everything clank does on GitHub goes through `Forge`.
//!
//! The real implementation shells out to the donor's `gh` CLI, so clank never
//! stores a token of its own, and the agent never sees one at all.

use std::io::Write;
use std::process::{Command, Stdio};

use anyhow::{Context, Result, anyhow, bail};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};

use crate::protocol::Comment;
use crate::types::RepoId;

#[derive(Debug, Clone)]
pub struct RepoInfo {
    pub default_branch: String,
    pub archived: bool,
    pub private: bool,
}

/// An issue or pull request.
#[derive(Debug, Clone)]
pub struct Item {
    pub number: u64,
    pub title: String,
    pub body: String,
    pub author: String,
    pub is_pr: bool,
    pub open: bool,
    pub locked: bool,
    pub assignees: usize,
    pub labels: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct OpenPr {
    pub number: u64,
    pub head_ref: String,
    pub author: String,
}

#[derive(Debug, Clone)]
pub struct PrDetail {
    pub base_ref: String,
    pub head_sha: String,
}

#[derive(Debug, Clone)]
pub struct NewPr {
    pub title: String,
    pub body: String,
    /// `owner:branch` in the donor's fork.
    pub head: String,
    pub base: String,
    pub draft: bool,
}

pub trait Forge {
    /// The donor's login.
    fn viewer(&self) -> Result<String>;
    fn repo(&self, repo: &RepoId) -> Result<RepoInfo>;
    /// A file from the default branch, or None if it does not exist.
    fn file(&self, repo: &RepoId, path: &str) -> Result<Option<String>>;
    /// Open issues and pull requests carrying `label`, oldest first.
    fn labeled(&self, repo: &RepoId, label: &str) -> Result<Vec<Item>>;
    fn item(&self, repo: &RepoId, number: u64) -> Result<Item>;
    fn comments(&self, repo: &RepoId, number: u64) -> Result<Vec<Comment>>;
    fn post_comment(&self, repo: &RepoId, number: u64, body: &str) -> Result<u64>;
    fn edit_comment(&self, repo: &RepoId, id: u64, body: &str) -> Result<()>;
    fn delete_comment(&self, repo: &RepoId, id: u64) -> Result<()>;
    fn open_prs(&self, repo: &RepoId) -> Result<Vec<OpenPr>>;
    fn pr_detail(&self, repo: &RepoId, number: u64) -> Result<PrDetail>;
    /// The donor's fork of `repo`, created if needed.
    fn ensure_fork(&self, repo: &RepoId) -> Result<RepoId>;
    fn create_pr(&self, repo: &RepoId, pr: &NewPr) -> Result<u64>;
    /// Where to clone from and push to.
    fn git_url(&self, repo: &RepoId) -> String;
    /// Whether pushes need the donor's GitHub credentials.
    fn push_needs_auth(&self) -> bool {
        true
    }
    /// Public, unarchived repositories carrying a GitHub topic, most recently
    /// active first.
    fn search_topic(&self, topic: &str, min_stars: u32, limit: u32) -> Result<Vec<RepoId>>;
    /// A link to a pull request, if there is one.
    fn pull_url(&self, repo: &RepoId, number: u64) -> Option<String> {
        self.web_url(repo, number).map(|u| u.replace("/issues/", "/pull/"))
    }
    /// A link a person can open for an issue or pull request, if there is one.
    fn web_url(&self, repo: &RepoId, number: u64) -> Option<String> {
        Some(format!("https://github.com/{repo}/issues/{number}"))
    }
}

/// GitHub through the `gh` CLI.
pub struct Gh;

struct GhOutput {
    ok: bool,
    stdout: String,
    stderr: String,
}

fn gh(args: &[&str], input: Option<&Value>) -> Result<GhOutput> {
    let mut cmd = Command::new("gh");
    cmd.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
    cmd.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() });
    let mut child = cmd.spawn().context("could not run `gh` (is the GitHub CLI installed?)")?;
    if let Some(v) = input {
        child.stdin.take().expect("piped stdin").write_all(v.to_string().as_bytes())?;
    }
    let out = child.wait_with_output()?;
    Ok(GhOutput {
        ok: out.status.success(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    })
}

/// Call the REST API. `Ok(None)` means 404.
fn api(method: &str, path: &str, fields: &[(&str, &str)], input: Option<&Value>) -> Result<Option<Value>> {
    let mut args = vec!["api", "-X", method, path];
    let rendered: Vec<String> = fields.iter().map(|(k, v)| format!("{k}={v}")).collect();
    for f in &rendered {
        args.push("-f");
        args.push(f);
    }
    if input.is_some() {
        args.extend(["--input", "-"]);
    }
    let out = gh(&args, input)?;
    if !out.ok {
        if out.stderr.contains("HTTP 404") {
            return Ok(None);
        }
        bail!("GitHub {method} {path} failed: {}", out.stderr.trim());
    }
    if out.stdout.trim().is_empty() {
        return Ok(Some(Value::Null));
    }
    Ok(Some(serde_json::from_str(&out.stdout).with_context(|| format!("unexpected response from {path}"))?))
}

fn must(v: Option<Value>, what: &str) -> Result<Value> {
    v.ok_or_else(|| anyhow!("{what} was not found on GitHub"))
}

fn s(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or_default().to_string()
}

fn parse_item(v: &Value) -> Result<Item> {
    Ok(Item {
        number: v["number"].as_u64().context("item without a number")?,
        title: s(v, "title"),
        body: s(v, "body"),
        author: s(&v["user"], "login"),
        is_pr: v.get("pull_request").is_some_and(|p| !p.is_null()),
        open: v["state"].as_str() == Some("open"),
        locked: v["locked"].as_bool().unwrap_or(false),
        assignees: v["assignees"].as_array().map_or(0, Vec::len),
        labels: v["labels"].as_array().map(|ls| ls.iter().map(|l| s(l, "name")).collect()).unwrap_or_default(),
    })
}

fn parse_comment(v: &Value) -> Result<Comment> {
    Ok(Comment {
        id: v["id"].as_u64().context("comment without an id")?,
        author: s(&v["user"], "login"),
        body: s(v, "body"),
        created_at: v["created_at"]
            .as_str()
            .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
            .map(|t| t.with_timezone(&Utc))
            .unwrap_or_else(Utc::now),
    })
}

impl Forge for Gh {
    fn viewer(&self) -> Result<String> {
        let v = must(api("GET", "user", &[], None)?, "the signed-in user")?;
        Ok(s(&v, "login"))
    }

    fn repo(&self, repo: &RepoId) -> Result<RepoInfo> {
        let v = must(api("GET", &format!("repos/{repo}"), &[], None)?, &repo.to_string())?;
        Ok(RepoInfo {
            default_branch: s(&v, "default_branch"),
            archived: v["archived"].as_bool().unwrap_or(false),
            private: v["private"].as_bool().unwrap_or(false),
        })
    }

    fn file(&self, repo: &RepoId, path: &str) -> Result<Option<String>> {
        if path.split('/').any(|p| p.is_empty() || p == "..") {
            bail!("refusing to fetch suspicious path `{path}`");
        }
        let endpoint = format!("repos/{repo}/contents/{path}");
        let out = gh(&["api", "-H", "Accept: application/vnd.github.raw+json", &endpoint], None)?;
        if out.ok {
            Ok(Some(out.stdout))
        } else if out.stderr.contains("HTTP 404") {
            Ok(None)
        } else {
            bail!("fetching {path} from {repo} failed: {}", out.stderr.trim())
        }
    }

    fn labeled(&self, repo: &RepoId, label: &str) -> Result<Vec<Item>> {
        let fields =
            [("state", "open"), ("labels", label), ("sort", "created"), ("direction", "asc"), ("per_page", "50")];
        let v = must(api("GET", &format!("repos/{repo}/issues"), &fields, None)?, &repo.to_string())?;
        v.as_array().context("expected a list of issues")?.iter().map(parse_item).collect()
    }

    fn item(&self, repo: &RepoId, number: u64) -> Result<Item> {
        let v = must(api("GET", &format!("repos/{repo}/issues/{number}"), &[], None)?, &format!("{repo}#{number}"))?;
        parse_item(&v)
    }

    fn comments(&self, repo: &RepoId, number: u64) -> Result<Vec<Comment>> {
        let path = format!("repos/{repo}/issues/{number}/comments?per_page=100");
        let out = gh(&["api", "--paginate", "--slurp", &path], None)?;
        if !out.ok {
            bail!("listing comments on {repo}#{number} failed: {}", out.stderr.trim());
        }
        let pages: Value = serde_json::from_str(&out.stdout)?;
        let mut comments = Vec::new();
        for page in pages.as_array().into_iter().flatten() {
            for c in page.as_array().into_iter().flatten() {
                comments.push(parse_comment(c)?);
            }
        }
        Ok(comments)
    }

    fn post_comment(&self, repo: &RepoId, number: u64, body: &str) -> Result<u64> {
        let path = format!("repos/{repo}/issues/{number}/comments");
        let v = must(api("POST", &path, &[], Some(&json!({ "body": body })))?, &format!("{repo}#{number}"))?;
        v["id"].as_u64().context("GitHub did not return a comment id")
    }

    fn edit_comment(&self, repo: &RepoId, id: u64, body: &str) -> Result<()> {
        let path = format!("repos/{repo}/issues/comments/{id}");
        must(api("PATCH", &path, &[], Some(&json!({ "body": body })))?, &format!("comment {id}"))?;
        Ok(())
    }

    fn delete_comment(&self, repo: &RepoId, id: u64) -> Result<()> {
        api("DELETE", &format!("repos/{repo}/issues/comments/{id}"), &[], None)?;
        Ok(())
    }

    fn open_prs(&self, repo: &RepoId) -> Result<Vec<OpenPr>> {
        let fields = [("state", "open"), ("per_page", "100")];
        let v = must(api("GET", &format!("repos/{repo}/pulls"), &fields, None)?, &repo.to_string())?;
        Ok(v.as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| {
                Some(OpenPr {
                    number: p["number"].as_u64()?,
                    head_ref: s(&p["head"], "ref"),
                    author: s(&p["user"], "login"),
                })
            })
            .collect())
    }

    fn pr_detail(&self, repo: &RepoId, number: u64) -> Result<PrDetail> {
        let v = must(api("GET", &format!("repos/{repo}/pulls/{number}"), &[], None)?, &format!("{repo}#{number}"))?;
        Ok(PrDetail { base_ref: s(&v["base"], "ref"), head_sha: s(&v["head"], "sha") })
    }

    fn ensure_fork(&self, repo: &RepoId) -> Result<RepoId> {
        // Forking is idempotent: GitHub returns the existing fork if there is one.
        let v = must(api("POST", &format!("repos/{repo}/forks"), &[], None)?, &repo.to_string())?;
        s(&v, "full_name").parse()
    }

    fn create_pr(&self, repo: &RepoId, pr: &NewPr) -> Result<u64> {
        let body = json!({
            "title": pr.title,
            "body": pr.body,
            "head": pr.head,
            "base": pr.base,
            "draft": pr.draft,
            "maintainer_can_modify": true,
        });
        let v = must(api("POST", &format!("repos/{repo}/pulls"), &[], Some(&body))?, &repo.to_string())?;
        v["number"].as_u64().context("GitHub did not return a pull request number")
    }

    fn git_url(&self, repo: &RepoId) -> String {
        format!("https://github.com/{repo}.git")
    }

    fn search_topic(&self, topic: &str, min_stars: u32, limit: u32) -> Result<Vec<RepoId>> {
        if topic.is_empty() || !topic.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            bail!("`{topic}` is not a GitHub topic name");
        }
        let query = format!("topic:{topic} is:public archived:false fork:false stars:>={min_stars}");
        let per_page = limit.clamp(1, 100).to_string();
        let fields = [("q", query.as_str()), ("sort", "updated"), ("order", "desc"), ("per_page", per_page.as_str())];
        let v = must(api("GET", "search/repositories", &fields, None)?, "repository search")?;
        Ok(v["items"].as_array().into_iter().flatten().filter_map(|r| r["full_name"].as_str()?.parse().ok()).collect())
    }
}

/// An in-memory forge backed by local git repositories, for tests.
#[doc(hidden)]
pub mod fake {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use super::*;

    #[derive(Default)]
    pub struct FakeRepo {
        pub files: HashMap<String, String>,
        pub items: Vec<Item>,
        pub comments: HashMap<u64, Vec<Comment>>,
        pub prs: Vec<OpenPr>,
        pub created: Vec<NewPr>,
        /// Local path used as the git remote.
        pub git_url: String,
        pub archived: bool,
    }

    #[derive(Default)]
    pub struct State {
        pub repos: HashMap<RepoId, FakeRepo>,
        /// Repositories returned for each topic search.
        pub topics: HashMap<String, Vec<RepoId>>,
        pub next_id: u64,
    }

    pub struct FakeForge {
        pub viewer: String,
        pub state: Mutex<State>,
    }

    impl FakeForge {
        pub fn new(viewer: &str) -> Self {
            FakeForge { viewer: viewer.into(), state: Mutex::new(State { next_id: 1000, ..Default::default() }) }
        }

        pub fn with<R>(&self, repo: &RepoId, f: impl FnOnce(&mut FakeRepo) -> R) -> R {
            let mut st = self.state.lock().unwrap();
            f(st.repos.entry(repo.clone()).or_default())
        }

        pub fn issue(number: u64, title: &str, body: &str, labels: &[&str], is_pr: bool) -> Item {
            Item {
                number,
                title: title.into(),
                body: body.into(),
                author: "reporter".into(),
                is_pr,
                open: true,
                locked: false,
                assignees: 0,
                labels: labels.iter().map(|l| l.to_string()).collect(),
            }
        }
    }

    impl Forge for FakeForge {
        fn viewer(&self) -> Result<String> {
            Ok(self.viewer.clone())
        }
        fn repo(&self, repo: &RepoId) -> Result<RepoInfo> {
            self.with(repo, |r| Ok(RepoInfo { default_branch: "main".into(), archived: r.archived, private: false }))
        }
        fn file(&self, repo: &RepoId, path: &str) -> Result<Option<String>> {
            self.with(repo, |r| Ok(r.files.get(path).cloned()))
        }
        fn labeled(&self, repo: &RepoId, label: &str) -> Result<Vec<Item>> {
            self.with(repo, |r| {
                Ok(r.items.iter().filter(|i| i.open && i.labels.iter().any(|l| l == label)).cloned().collect())
            })
        }
        fn item(&self, repo: &RepoId, number: u64) -> Result<Item> {
            self.with(repo, |r| r.items.iter().find(|i| i.number == number).cloned().context("no such item"))
        }
        fn comments(&self, repo: &RepoId, number: u64) -> Result<Vec<Comment>> {
            self.with(repo, |r| Ok(r.comments.get(&number).cloned().unwrap_or_default()))
        }
        fn post_comment(&self, repo: &RepoId, number: u64, body: &str) -> Result<u64> {
            let mut st = self.state.lock().unwrap();
            st.next_id += 1;
            let id = st.next_id;
            st.repos.entry(repo.clone()).or_default().comments.entry(number).or_default().push(Comment {
                id,
                author: self.viewer.clone(),
                body: body.into(),
                created_at: Utc::now(),
            });
            Ok(id)
        }
        fn edit_comment(&self, repo: &RepoId, id: u64, body: &str) -> Result<()> {
            self.with(repo, |r| {
                let c = r.comments.values_mut().flatten().find(|c| c.id == id).context("no such comment")?;
                c.body = body.into();
                Ok(())
            })
        }
        fn delete_comment(&self, repo: &RepoId, id: u64) -> Result<()> {
            self.with(repo, |r| {
                r.comments.values_mut().for_each(|cs| cs.retain(|c| c.id != id));
                Ok(())
            })
        }
        fn open_prs(&self, repo: &RepoId) -> Result<Vec<OpenPr>> {
            self.with(repo, |r| Ok(r.prs.clone()))
        }
        fn pr_detail(&self, _repo: &RepoId, _number: u64) -> Result<PrDetail> {
            Ok(PrDetail { base_ref: "main".into(), head_sha: String::new() })
        }
        fn ensure_fork(&self, repo: &RepoId) -> Result<RepoId> {
            let fork = RepoId { owner: self.viewer.clone(), name: repo.name.clone() };
            let st = self.state.lock().unwrap();
            if !st.repos.contains_key(&fork) {
                bail!("test must register the fork {fork} first");
            }
            Ok(fork)
        }
        fn create_pr(&self, repo: &RepoId, pr: &NewPr) -> Result<u64> {
            let mut st = self.state.lock().unwrap();
            st.next_id += 1;
            let number = st.next_id;
            let r = st.repos.entry(repo.clone()).or_default();
            r.created.push(pr.clone());
            r.prs.push(OpenPr {
                number,
                head_ref: pr.head.split_once(':').map_or(pr.head.as_str(), |(_, b)| b).to_string(),
                author: self.viewer.clone(),
            });
            Ok(number)
        }
        fn git_url(&self, repo: &RepoId) -> String {
            self.with(repo, |r| r.git_url.clone())
        }
        fn push_needs_auth(&self) -> bool {
            false
        }
        fn search_topic(&self, topic: &str, _min_stars: u32, limit: u32) -> Result<Vec<RepoId>> {
            let st = self.state.lock().unwrap();
            Ok(st.topics.get(topic).cloned().unwrap_or_default().into_iter().take(limit as usize).collect())
        }
        fn web_url(&self, _repo: &RepoId, _number: u64) -> Option<String> {
            None
        }
    }
}
