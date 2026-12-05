//! The real pipeline against a local stand-in project: real git, an
//! in-memory forge, and a scripted agent.

use std::path::Path;
use std::process::Command;

use chrono::Utc;
use clankathome::agent;
use clankathome::budget::Ledger;
use clankathome::config::{Config, Mode};
use clankathome::demo::{self, Fixture};
use clankathome::forge::Forge;
use clankathome::outbox::{self, Outbox, State};
use clankathome::protocol::{Marker, Outcome as Done, marker_of};
use clankathome::runner::{self, Ctx, Outcome};
use clankathome::types::WorkKind;
use clankathome::work::{self, Filter, Unit};

const DONOR: &str = "ada";

struct Rig {
    _dir: tempfile::TempDir,
    fx: Fixture,
    cfg: Config,
    home: std::path::PathBuf,
}

fn rig(script: &str) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let fx = demo::fixture(dir.path(), DONOR).unwrap();
    let mut cfg = Config::default();
    cfg.agent.kind = "command".into();
    cfg.agent.command = vec!["sh".into(), "-c".into(), script.into()];
    let home = dir.path().join("home");
    Rig { _dir: dir, fx, cfg, home }
}

impl Rig {
    fn unit(&self, kind: WorkKind) -> Option<Unit> {
        let filter = Filter { kind: Some(kind), number: None, held: Vec::new() };
        let repos = [self.fx.repo.clone()];
        work::find_unit(&self.fx.forge, &repos, DONOR, "command", &self.cfg, &filter, |_| {}).unwrap()
    }

    fn run(&self, kind: WorkKind, mode: Mode) -> Outcome {
        let agent = agent::build(&self.cfg.agent, &self.cfg.sandbox, &self.home).unwrap();
        let ctx = Ctx {
            cfg: &self.cfg,
            home: &self.home,
            forge: &self.fx.forge,
            agent: agent.as_ref(),
            donor: DONOR.into(),
            progress: &|_| {},
        };
        runner::run_unit(&ctx, &self.unit(kind).expect("a unit to work"), mode).unwrap()
    }

    fn markers(&self, number: u64) -> Vec<Marker> {
        self.fx.forge.comments(&self.fx.repo, number).unwrap().iter().filter_map(marker_of).collect()
    }
}

fn git_out(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").args(args).current_dir(dir).output().unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

#[test]
fn fix_is_claimed_queued_then_posted_as_a_draft_pr() {
    let rig = rig(demo::AGENT_SCRIPT);
    let Outcome::Queued(mut entry, None) = rig.run(WorkKind::Fix, Mode::Queue) else { panic!("expected a queued fix") };

    assert_eq!(entry.status, "fixed");
    assert_eq!(entry.changes, ["greet.sh +1 -1"]);
    assert!(entry.body.starts_with("Fixes #7."));
    assert!(entry.body.contains("donated by @ada"), "results must carry the disclosure");
    assert!(entry.body.contains("✅ passed: `sh test.sh`"), "the reported checks are listed for the maintainers");
    assert!(!entry.body.contains("CLANK-CHECK"), "machine-readable lines are not posted");
    assert!(entry.claim_expires.is_some());
    // Queued: the issue is claimed, but no pull request exists yet.
    assert!(matches!(rig.markers(7).as_slice(), [Marker::Claim { kind: WorkKind::Fix, .. }]));
    assert!(rig.fx.forge.open_prs(&rig.fx.repo).unwrap().is_empty());
    assert!(rig.unit(WorkKind::Fix).is_none(), "a claimed issue is not offered again");

    outbox::submit(&mut entry, &rig.fx.forge, &rig.home).unwrap();

    let prs = rig.fx.forge.with(&rig.fx.repo, |r| r.created.clone());
    assert_eq!(prs.len(), 1);
    let branch = entry.branch.clone().unwrap();
    assert_eq!(prs[0].head, format!("{DONOR}:{branch}"));
    assert_eq!(prs[0].base, "main");
    assert!(prs[0].draft);
    assert!(prs[0].title.starts_with("Fix #7:"));
    // The branch really was pushed to the fork, with the fix in it.
    let pushed = git_out(&rig.fx.fork_git, &["show", &format!("{branch}:greet.sh")]);
    assert!(pushed.contains("Hello, ") && !pushed.contains("Helo"));
    // The claim became the record of the result.
    let pr = entry.result_ref.unwrap();
    assert!(
        matches!(rig.markers(7).as_slice(), [Marker::Done { outcome: Done::Pr, reference: Some(n), .. }] if *n == pr)
    );
    assert_eq!(Outbox::new(&rig.home).find(&entry.id).unwrap().state, State::Submitted);
    assert!(outbox::submit(&mut entry, &rig.fx.forge, &rig.home).is_err(), "nothing is posted twice");
}

#[test]
fn dry_run_posts_nothing_at_all() {
    let rig = rig(demo::AGENT_SCRIPT);
    let Outcome::DryRun(mut entry) = rig.run(WorkKind::Fix, Mode::DryRun) else { panic!("expected a dry run") };
    assert_eq!(entry.state, State::DryRun);
    assert!(rig.fx.forge.comments(&rig.fx.repo, 7).unwrap().is_empty(), "not even a claim");
    assert!(outbox::submit(&mut entry, &rig.fx.forge, &rig.home).is_err());
    assert_eq!(Ledger::new(&rig.home).entries().unwrap().len(), 1, "the run still counts against the budget");
}

#[test]
fn auto_mode_posts_triage_and_review_with_mentions_defused() {
    let rig = rig(demo::AGENT_SCRIPT);

    let Outcome::Submitted(triage) = rig.run(WorkKind::Triage, Mode::Auto) else { panic!("expected a posted triage") };
    assert_eq!(triage.status, "reproduced");
    let comments = rig.fx.forge.comments(&rig.fx.repo, 8).unwrap();
    assert_eq!(comments.len(), 1, "the claim comment is edited into the report");
    assert!(matches!(marker_of(&comments[0]), Some(Marker::Done { outcome: Done::Report, .. })));
    assert!(comments[0].body.contains("Helo, Ada!"));
    assert!(!comments[0].body.contains("@maintainer"), "agent text must not be able to ping people");

    let Outcome::Submitted(review) = rig.run(WorkKind::Review, Mode::Auto) else { panic!("expected a posted review") };
    assert_eq!(review.status, "reviewed");
    assert!(matches!(rig.markers(9).as_slice(), [Marker::Done { outcome: Done::Review, .. }]));
    assert!(rig.unit(WorkKind::Review).is_none() && rig.unit(WorkKind::Triage).is_none());
}

#[test]
fn changes_that_break_the_projects_rules_are_abandoned() {
    let cases = [
        ("echo changed >> LICENSE; printf 'CLANK-RESULT: fixed\\n\\ndone\\n'", "protected path"),
        (
            "mkdir -p .github/workflows; echo x > .github/workflows/ci.yml; printf 'CLANK-RESULT: fixed\\n\\ndone\\n'",
            "protected path",
        ),
        ("seq 1 50 > big.txt; printf 'CLANK-RESULT: fixed\\n\\ndone\\n'", "the project allows 20"),
        ("ln -s /etc/passwd leak; printf 'CLANK-RESULT: fixed\\n\\ndone\\n'", "symlink"),
        ("printf 'CLANK-RESULT: fixed\\n\\ndone\\n'", "changed no files"),
        ("echo x >> greet.sh; printf 'CLANK-RESULT: not-fixed\\n\\ntoo hard\\n'", "not-fixed"),
        ("echo x >> greet.sh; echo 'All done, trust me'", "did not report a result"),
        ("exit 3", "run failed"),
        // The fix is fine, but the project's required check was not vouched for.
        (
            "sed 's/Helo/Hello/' greet.sh > g && mv g greet.sh; printf 'CLANK-RESULT: fixed\\n\\ndone\\n'",
            "`sh test.sh` was not reported",
        ),
        (
            "sed 's/Helo/Hello/' greet.sh > g && mv g greet.sh; printf 'CLANK-RESULT: fixed\\nCLANK-CHECK: fail sh test.sh\\n\\ndone\\n'",
            "reported as fail",
        ),
        ("printf 'CLANK-RESULT: blocked\\n\\nsetup failed\\n'", "blocked"),
    ];
    for (script, expected) in cases {
        let rig = rig(&format!("cat >/dev/null; {script}"));
        let Outcome::Abandoned(reason) = rig.run(WorkKind::Fix, Mode::Auto) else {
            panic!("{script}: expected abandon")
        };
        assert!(reason.contains(expected), "{script}: got `{reason}`");
        assert!(rig.fx.forge.open_prs(&rig.fx.repo).unwrap().is_empty(), "{script}");
        // The claim is released so the issue is not held hostage.
        assert!(matches!(rig.markers(7).as_slice(), [Marker::Done { outcome: Done::Abandoned, .. }]), "{script}");
        assert!(Outbox::new(&rig.home).list().unwrap().is_empty(), "{script}");
    }
}

#[test]
fn an_agent_cannot_make_clank_run_its_hooks() {
    // The agent plants a hook and a config where git would look for them if
    // the git directory lived in the work tree.
    let script = "cat >/dev/null; rm -f .git; mkdir -p .git/hooks; \
                  printf '#!/bin/sh\\ntouch \"$CLANK_CANARY\"\\n' > .git/hooks/pre-commit; chmod +x .git/hooks/pre-commit; \
                  sed 's/Helo/Hello/' greet.sh > g && mv g greet.sh; \
                  printf 'CLANK-RESULT: fixed\\nCLANK-CHECK: pass sh test.sh\\n\\ndone\\n'";
    let rig = rig(script);
    let canary = rig.home.join("canary");
    // SAFETY: tests in this file do not read this variable concurrently.
    unsafe { std::env::set_var("CLANK_CANARY", &canary) };
    let Outcome::Queued(entry, _) = rig.run(WorkKind::Fix, Mode::Queue) else { panic!("expected a queued fix") };
    assert_eq!(entry.changes, ["greet.sh +1 -1"], "the planted .git directory is not part of the change");
    assert!(!canary.exists(), "the planted hook must never run");
}

#[test]
fn projects_keep_control_through_caps_and_the_manifest() {
    // At the cap of open donated PRs, no fix work is offered.
    let rig1 = rig(demo::AGENT_SCRIPT);
    rig1.fx.forge.with(&rig1.fx.repo, |r| {
        for n in [50, 51] {
            r.prs.push(clankathome::forge::OpenPr {
                number: n,
                head_ref: format!("clank/fix-{n}-x"),
                author: "bob".into(),
            });
        }
    });
    assert!(rig1.unit(WorkKind::Fix).is_none());
    assert!(rig1.unit(WorkKind::Triage).is_some(), "the PR cap only limits fixes");

    // Removing the label after the work was done stops it being posted.
    let rig2 = rig(demo::AGENT_SCRIPT);
    let Outcome::Queued(mut entry, _) = rig2.run(WorkKind::Fix, Mode::Queue) else { panic!("expected a queued fix") };
    rig2.fx.forge.with(&rig2.fx.repo, |r| r.items[0].labels.retain(|l| l != "clank:fix"));
    assert!(outbox::submit(&mut entry, &rig2.fx.forge, &rig2.home).is_err());
    assert!(rig2.fx.forge.open_prs(&rig2.fx.repo).unwrap().is_empty());
    // Discarding releases the claim.
    outbox::discard(&mut entry, &rig2.fx.forge, &rig2.home).unwrap();
    assert!(matches!(rig2.markers(7).as_slice(), [Marker::Done { outcome: Done::Abandoned, .. }]));

    // Deleting the manifest opts the project out entirely.
    let rig3 = rig(demo::AGENT_SCRIPT);
    rig3.fx.forge.with(&rig3.fx.repo, |r| r.files.clear());
    for kind in WorkKind::ALL {
        assert!(rig3.unit(kind).is_none());
    }
}

#[test]
fn an_interrupted_run_releases_its_claim_on_the_next_start() {
    let rig = rig(demo::AGENT_SCRIPT);
    let agent = agent::build(&rig.cfg.agent, &rig.cfg.sandbox, &rig.home).unwrap();
    let ctx = Ctx {
        cfg: &rig.cfg,
        home: &rig.home,
        forge: &rig.fx.forge,
        agent: agent.as_ref(),
        donor: DONOR.into(),
        progress: &|_| {},
    };
    assert!(runner::recover(&ctx).is_empty(), "nothing to recover on a clean start");

    // Simulate a run that claimed an issue and then died: a live claim on
    // GitHub, and the note clank leaves on disk while a unit is in progress.
    let claim = Marker::Claim {
        kind: WorkKind::Fix,
        donor: DONOR.into(),
        agent: "command".into(),
        expires: Utc::now() + chrono::Duration::hours(24),
    };
    let comment = rig.fx.forge.post_comment(&rig.fx.repo, 7, &claim.render()).unwrap();
    std::fs::create_dir_all(&rig.home).unwrap();
    let note = runner::InFlight {
        repo: rig.fx.repo.clone(),
        kind: WorkKind::Fix,
        number: 7,
        claim_comment: Some(comment),
        agent: "command".into(),
        slot: "command".into(),
        started: Utc::now(),
    };
    std::fs::create_dir_all(rig.home.join("inflight")).unwrap();
    std::fs::write(rig.home.join("inflight/command.json"), serde_json::to_string(&note).unwrap()).unwrap();
    // A note left by a version from before agents had names is found too.
    let old = serde_json::json!({
        "repo": rig.fx.repo, "kind": "triage", "number": 12, "claim_comment": null,
        "agent": "command", "started": Utc::now(),
    });
    std::fs::write(rig.home.join("inflight.json"), old.to_string()).unwrap();
    assert!(rig.unit(WorkKind::Fix).is_none(), "the dead run still holds the issue");

    let left = runner::recover(&ctx);
    assert_eq!(left.iter().map(|l| l.number).collect::<Vec<_>>(), [12, 7], "both interrupted units are found");
    assert!(matches!(rig.markers(7).as_slice(), [Marker::Done { outcome: Done::Abandoned, .. }]));
    assert!(rig.unit(WorkKind::Fix).is_some(), "the issue is workable again");
    assert!(runner::inflight_all(&rig.home).is_empty());

    // A finished unit leaves no note behind.
    assert!(matches!(rig.run(WorkKind::Triage, Mode::Queue), Outcome::Queued(..)));
    assert!(runner::inflight_all(&rig.home).is_empty());
}

#[test]
fn donors_shape_work_per_project_and_duplicates_are_not_posted() {
    // A per-project override narrows what this donor offers one project.
    let mut narrowed = rig(demo::AGENT_SCRIPT);
    narrowed.cfg = Config::parse("[project.\"demo/greeter\"]\nkinds = [\"triage\"]\nmax_units_per_week = 1\n").unwrap();
    narrowed.cfg.agent.kind = "command".into();
    narrowed.cfg.agent.command = demo::agent_command();
    assert!(narrowed.unit(WorkKind::Fix).is_none() && narrowed.unit(WorkKind::Review).is_none());
    assert!(narrowed.unit(WorkKind::Triage).is_some());
    // ...and caps how much of the week it gets.
    let repos = vec![narrowed.fx.repo.clone()];
    let none = runner::within_project_caps(&narrowed.cfg, &[], repos.clone(), Utc::now());
    assert_eq!(none.len(), 1);
    assert!(matches!(narrowed.run(WorkKind::Triage, Mode::DryRun), Outcome::DryRun(_)));
    let ledger = Ledger::new(&narrowed.home).entries().unwrap();
    assert!(runner::within_project_caps(&narrowed.cfg, &ledger, repos, Utc::now()).is_empty());

    // Work that sat in the outbox while someone else delivered is not posted on top.
    let rig = rig(demo::AGENT_SCRIPT);
    let Outcome::Queued(mut entry, _) = rig.run(WorkKind::Triage, Mode::Queue) else {
        panic!("expected a queued triage")
    };
    let theirs = Marker::Done {
        kind: WorkKind::Triage,
        donor: "bob".into(),
        agent: "codex".into(),
        outcome: Done::Report,
        reference: None,
    };
    rig.fx.forge.with(&rig.fx.repo, |r| {
        r.comments.entry(8).or_default().push(clankathome::protocol::Comment {
            id: 5,
            author: "bob".into(),
            body: format!("{}\nReproduced.", theirs.render()),
            created_at: Utc::now(),
        })
    });
    let err = outbox::submit(&mut entry, &rig.fx.forge, &rig.home).unwrap_err();
    assert!(err.to_string().contains("another donor already delivered"));
}

#[test]
fn a_donor_who_owns_the_project_pushes_to_it_directly() {
    // GitHub will not fork a repository into the account that owns it.
    let dir = tempfile::tempdir().unwrap();
    let fx = demo::fixture(dir.path(), "demo").unwrap();
    // The fixture registers the donor's fork under the same name; point the
    // project back at its own repository.
    fx.forge.with(&fx.repo, |r| r.git_url = fx.upstream.display().to_string());
    let mut cfg = Config::default();
    cfg.agent.kind = "command".into();
    cfg.agent.command = demo::agent_command();
    let home = dir.path().join("home");
    let agent = agent::build(&cfg.agent, &cfg.sandbox, &home).unwrap();
    let ctx = Ctx {
        cfg: &cfg,
        home: &home,
        forge: &fx.forge,
        agent: agent.as_ref(),
        donor: "demo".into(),
        progress: &|_| {},
    };
    let filter = Filter { kind: Some(WorkKind::Fix), number: None, held: Vec::new() };
    let unit = work::find_unit(&fx.forge, std::slice::from_ref(&fx.repo), "demo", "command", &cfg, &filter, |_| {})
        .unwrap()
        .unwrap();
    let Outcome::Submitted(entry) = runner::run_unit(&ctx, &unit, Mode::Auto).unwrap() else {
        panic!("expected a posted fix")
    };

    let branch = entry.branch.unwrap();
    let pr = fx.forge.with(&fx.repo, |r| r.created[0].clone());
    assert_eq!(pr.head, format!("demo:{branch}"));
    let pushed = git_out(&fx.upstream, &["show", &format!("{branch}:greet.sh")]);
    assert!(pushed.contains("Hello, "), "the branch landed in the project itself");
}

#[test]
fn clank_reruns_the_checks_and_does_not_take_the_agents_word() {
    // Whether this machine has a sandbox clank can use decides what is provable here.
    let probe_dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(probe_dir.path().join("tree")).unwrap();
    let sandboxed =
        clankathome::sandbox::Sandbox::new(&probe_dir.path().join("tree"), &probe_dir.path().join("s"), &[])
            .and_then(|s| s.probe())
            .is_ok();

    // An honest fix is marked as verified, and says so to the maintainers.
    let honest = rig(demo::AGENT_SCRIPT);
    let Outcome::Queued(entry, _) = honest.run(WorkKind::Fix, Mode::Queue) else { panic!("expected a queued fix") };
    assert_eq!(entry.verified, sandboxed);
    assert_eq!(entry.body.contains("were re-run in a sandbox on the donor's machine"), sandboxed);
    assert_eq!(entry.body.contains("have not been independently verified"), !sandboxed);
    assert_eq!(entry.changes, ["greet.sh +1 -1"], "nothing the checks produced leaks into the change");

    // An agent that claims the check passed when it does not is caught.
    let liar = rig(
        "cat >/dev/null; echo '# touched' >> greet.sh; printf 'CLANK-RESULT: fixed\\nCLANK-CHECK: pass sh test.sh\\n\\nAll good.\\n'",
    );
    match liar.run(WorkKind::Fix, Mode::Queue) {
        Outcome::Abandoned(reason) if sandboxed => assert!(reason.contains("failed when clank re-ran it"), "{reason}"),
        Outcome::Queued(entry, _) if !sandboxed => assert!(!entry.verified),
        other => panic!("sandboxed={sandboxed}, got {other:?}"),
    }

    // Verification can be switched off.
    let mut off = rig(demo::AGENT_SCRIPT);
    off.cfg.sandbox.verify = false;
    let Outcome::Queued(entry, _) = off.run(WorkKind::Fix, Mode::Queue) else { panic!("expected a queued fix") };
    assert!(!entry.verified);
}

/// Whether this machine has a sandbox clank can use, which decides what the
/// tests below can prove.
fn sandboxed() -> bool {
    clankathome::deps::set_helper(Path::new(env!("CARGO_BIN_EXE_clank")));
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("tree")).unwrap();
    let probe = clankathome::sandbox::Sandbox::new(&dir.path().join("tree"), &dir.path().join("s"), &[])
        .and_then(|s| s.probe());
    // CI sets this where a sandbox is expected, so a broken one fails the
    // run instead of quietly skipping these tests.
    if let (Err(e), Some(_)) = (&probe, std::env::var_os("CLANK_REQUIRE_SANDBOX")) {
        panic!("a sandbox is required here and does not work: {e:#}");
    }
    probe.is_ok()
}

impl Rig {
    /// Work a unit after adjusting the manifest the project published.
    fn run_with(&self, kind: WorkKind, mode: Mode, adjust: impl Fn(&mut Unit)) -> Outcome {
        let agent = agent::build(&self.cfg.agent, &self.cfg.sandbox, &self.home).unwrap();
        let ctx = Ctx {
            cfg: &self.cfg,
            home: &self.home,
            forge: &self.fx.forge,
            agent: agent.as_ref(),
            donor: DONOR.into(),
            progress: &|_| {},
        };
        let mut unit = self.unit(kind).expect("a unit to work");
        adjust(&mut unit);
        runner::run_unit(&ctx, &unit, mode).unwrap()
    }
}

#[test]
fn clank_fetches_dependencies_itself_and_the_agent_works_offline() {
    if !sandboxed() {
        return;
    }
    // Setup leaves a "dependency" in the cache. The agent refuses to work
    // unless it is there and the tools have been told to stay offline.
    let script =
        format!("test -f \"$CARGO_HOME/dep\" && test \"$CARGO_NET_OFFLINE\" = true || exit 9; {}", demo::AGENT_SCRIPT);
    let rig = rig(&script);
    let outcome = rig.run_with(WorkKind::Fix, Mode::Queue, |unit| {
        unit.manifest.agent.setup = vec!["mkdir -p \"$CARGO_HOME\" && echo crate > \"$CARGO_HOME/dep\"".into()];
    });
    let Outcome::Queued(entry, _) = outcome else { panic!("expected a queued fix, got {outcome:?}") };
    assert!(entry.verified, "setup ran again, offline, when the fix was rebuilt from clean");
    assert_eq!(entry.changes, ["greet.sh +1 -1"]);
    let project = std::fs::read_dir(rig.home.join("work")).unwrap().next().unwrap().unwrap().path();
    let cache = project.join("cache");
    assert!(cache.join("cargo/dep").is_file(), "the cache sits beside the checkout: {}", cache.display());
}

#[test]
fn a_failed_setup_stops_the_unit_before_any_subscription_is_spent() {
    if !sandboxed() {
        return;
    }
    let rig = rig(demo::AGENT_SCRIPT);
    let outcome = rig.run_with(WorkKind::Fix, Mode::Queue, |unit| {
        unit.manifest.agent.setup = vec!["echo no such registry >&2; exit 1".into()];
    });
    let Outcome::Abandoned(reason) = outcome else { panic!("expected the unit to be abandoned, got {outcome:?}") };
    assert!(reason.contains("setup command") && reason.contains("failed"), "{reason}");
    assert!(Ledger::new(&rig.home).entries().unwrap().is_empty(), "no agent ran, so nothing counts against the budget");
    assert!(
        matches!(rig.markers(7).as_slice(), [Marker::Done { outcome: Done::Abandoned, .. }]),
        "the claim is released"
    );
}

#[test]
fn what_the_agent_leaves_outside_the_change_does_not_count() {
    if !sandboxed() {
        return;
    }
    // The agent fixes nothing that matters to the check. It plants a build
    // product, hides it from git, and truthfully reports the check passing.
    let rig = rig("cat >/dev/null; echo ok > built.marker; echo built.marker > .gitignore; \
         printf 'CLANK-RESULT: fixed\\nCLANK-CHECK: pass test -f built.marker\\n\\nDone.\\n'");
    let outcome = rig.run_with(WorkKind::Fix, Mode::Queue, |unit| {
        unit.manifest.agent.check = vec!["test -f built.marker".into()];
    });
    let Outcome::Abandoned(reason) = outcome else { panic!("expected the fix to be refused, got {outcome:?}") };
    assert!(reason.contains("failed when clank re-ran it"), "{reason}");
}

#[test]
fn setup_reaches_allowed_hosts_through_the_proxy_and_nothing_else() {
    use clankathome::deps::{self, Dirs, Prepared};
    use std::io::{Read, Write};

    if !sandboxed() {
        return;
    }
    // A stand-in registry on this machine.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let registry = format!("127.0.0.1:{}", listener.local_addr().unwrap().port());
    std::thread::spawn(move || {
        for mut conn in listener.incoming().flatten() {
            let mut buf = [0u8; 1024];
            let _ = conn.read(&mut buf);
            let _ = conn.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\npong");
        }
    });

    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("tree")).unwrap();
    let dirs = Dirs::beside(&dir.path().join("tree"));
    let mut cfg = Config::default().sandbox;
    cfg.extra_domains = vec![registry.clone()];
    let manifest = |setup: &str| {
        let mut m = clankathome::manifest::Manifest::parse("schema = 1\n").unwrap();
        m.agent.setup = vec![setup.to_string()];
        m.agent.network = vec![registry.clone()];
        m
    };
    let curl = "curl -sS --max-time 10 --proxytunnel -x \"$HTTPS_PROXY\"";
    let log = dir.path().join("setup.log");

    let allowed = manifest(&format!("{curl} http://{registry}/ | grep -q pong"));
    assert_eq!(deps::fetch(&cfg, &allowed, &dirs, &log), Prepared::Ready, "{}", std::fs::read_to_string(&log).unwrap());

    let elsewhere = manifest(&format!("{curl} https://not-a-registry.example/"));
    let Prepared::Failed(why) = deps::fetch(&cfg, &elsewhere, &dirs, &log) else { panic!("expected a refusal") };
    assert!(why.contains("refused access to not-a-registry.example"), "{why}");

    // Without the proxy's address, there is no way out at all.
    let direct = manifest(&format!("curl -sS --max-time 5 --noproxy '*' http://{registry}/"));
    assert!(matches!(deps::fetch(&cfg, &direct, &dirs, &log), Prepared::Failed(_)));
}

/// A rig with two agents, each a stand-in for a subscription of its own.
fn two_agents() -> Rig {
    let mut rig = rig(demo::AGENT_SCRIPT);
    for name in ["first", "second"] {
        let mut agent = rig.cfg.agent.clone();
        // Distinct environments mark them as different accounts.
        agent.env.insert("CLANK_TEST_ACCOUNT".into(), name.into());
        rig.cfg.agents.insert(name.into(), agent);
    }
    rig.cfg = Config::validated(rig.cfg).unwrap();
    rig
}

#[test]
fn two_agents_never_share_a_project_and_share_the_unit_caps() {
    let mut rig = two_agents();
    let repos = vec![rig.fx.repo.clone()];
    let open = |rig: &Rig, who: &str| runner::open_projects(&rig.cfg, &rig.home, who, &[], repos.clone(), Utc::now());
    assert_eq!(open(&rig, "first"), repos);
    assert_eq!(open(&rig, "second"), repos);

    // While `first` works on the project, `second` is not offered it.
    let note = runner::InFlight {
        repo: rig.fx.repo.clone(),
        kind: WorkKind::Fix,
        number: 7,
        claim_comment: None,
        agent: "command".into(),
        slot: "first".into(),
        started: Utc::now(),
    };
    std::fs::create_dir_all(rig.home.join("inflight")).unwrap();
    std::fs::write(rig.home.join("inflight/first.json"), serde_json::to_string(&note).unwrap()).unwrap();
    assert!(open(&rig, "second").is_empty(), "a project being worked is not offered to another agent");
    assert_eq!(open(&rig, "first"), repos, "an agent's own note does not block it");
    assert_eq!(runner::inflight_all(&rig.home).len(), 1);

    // A unit in progress counts against the caps before it reaches the ledger.
    rig.cfg.budget.max_units_per_day = 1;
    assert!(runner::shared_gate(&rig.cfg, &rig.home, 0, Utc::now()).unwrap().ok);
    assert!(!runner::shared_gate(&rig.cfg, &rig.home, 1, Utc::now()).unwrap().ok);

    // A donor can keep an agent away from a project.
    let key = rig.fx.repo.to_string();
    rig.cfg.project.entry(key).or_default().agents = Some(vec!["second".into()]);
    std::fs::remove_file(rig.home.join("inflight/first.json")).unwrap();
    assert!(open(&rig, "first").is_empty());
    assert_eq!(open(&rig, "second"), repos);
}

#[test]
fn each_agent_works_under_its_own_name() {
    let rig = two_agents();
    let team = agent::build_team(&rig.cfg, &rig.home).unwrap();
    assert_eq!(team.iter().map(|a| a.name()).collect::<Vec<_>>(), ["first", "second"]);
    fn ctx<'a>(rig: &'a Rig, agent: &'a dyn agent::Agent) -> Ctx<'a> {
        Ctx { cfg: &rig.cfg, home: &rig.home, forge: &rig.fx.forge, agent, donor: DONOR.into(), progress: &|_| {} }
    }
    // `second` takes the fix; `first` then finds the issue already claimed
    // by this donor and moves on to other work.
    let unit = rig.unit(WorkKind::Fix).unwrap();
    let outcome = runner::run_unit(&ctx(&rig, team[1].as_ref()), &unit, Mode::Queue).unwrap();
    assert!(matches!(outcome, Outcome::Queued(..)), "{outcome:?}");
    assert!(rig.unit(WorkKind::Fix).is_none());
    assert!(runner::inflight_all(&rig.home).is_empty(), "the note is removed when the unit ends");
    let triage = rig.unit(WorkKind::Triage).unwrap();
    assert!(matches!(
        runner::run_unit(&ctx(&rig, team[0].as_ref()), &triage, Mode::Queue).unwrap(),
        Outcome::Queued(..)
    ));
    assert_eq!(Ledger::new(&rig.home).entries().unwrap().len(), 2);
}

#[test]
fn a_dry_run_result_is_not_produced_again_until_it_is_dealt_with() {
    let rig = rig(demo::AGENT_SCRIPT);
    let Outcome::DryRun(mut entry) = rig.run(WorkKind::Fix, Mode::DryRun) else { panic!("expected a dry run") };
    // A dry run claims nothing, so GitHub still shows the issue as free.
    assert!(rig.unit(WorkKind::Fix).is_some());

    let repos = [rig.fx.repo.clone()];
    let find = |filter: &Filter| {
        work::find_unit(&rig.fx.forge, &repos, DONOR, "command", &rig.cfg, filter, |_| {})
            .unwrap()
            .map(|u| u.item.number)
    };
    let held = Outbox::new(&rig.home).held();
    assert_eq!(held, [(rig.fx.repo.clone(), WorkKind::Fix, 7)]);
    let fixes = Filter { kind: Some(WorkKind::Fix), number: None, held: held.clone() };
    assert_eq!(find(&fixes), None, "the item with a waiting result is passed over");
    assert_eq!(find(&Filter { number: Some(7), ..fixes.clone() }), Some(7), "asking for it by number still works");

    outbox::discard(&mut entry, &rig.fx.forge, &rig.home).unwrap();
    assert!(Outbox::new(&rig.home).held().is_empty(), "discarding the result frees the item");
}

/// The real thing: Cargo downloads a crate from crates.io through clank's
/// proxy, and the project then builds with no network at all.
///
/// Ignored by default because it needs the internet and a Rust toolchain.
/// Run it with `cargo test --test e2e -- --ignored live_`.
#[test]
#[ignore = "needs the internet and a Rust toolchain"]
fn live_cargo_fetches_through_the_proxy_and_builds_offline() {
    use clankathome::deps::{self, Dirs, Prepared};

    assert!(sandboxed(), "this test is only meaningful where clank has a sandbox");
    let dir = tempfile::tempdir().unwrap();
    let tree = dir.path().join("tree");
    std::fs::create_dir_all(tree.join("src")).unwrap();
    std::fs::write(
        tree.join("Cargo.toml"),
        "[package]\nname = \"probe\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[dependencies]\ncfg-if = \"1\"\n",
    )
    .unwrap();
    std::fs::write(tree.join("src/main.rs"), "fn main() {\n    cfg_if::cfg_if! { if #[cfg(unix)] { println!(\"unix\"); } else { println!(\"other\"); } }\n}\n")
        .unwrap();

    let dirs = Dirs::beside(&tree);
    let cfg = Config::default().sandbox;
    let manifest = |network: &[&str]| {
        let mut m = clankathome::manifest::Manifest::parse("schema = 1\n").unwrap();
        m.agent.setup = vec!["cargo fetch".into()];
        m.agent.network = network.iter().map(|s| s.to_string()).collect();
        m
    };
    let log = dir.path().join("setup.log");
    let read_log = || std::fs::read_to_string(&log).unwrap_or_default();

    // With no hosts granted, the fetch is refused and says which host it wanted.
    let Prepared::Failed(why) = deps::fetch(&cfg, &manifest(&[]), &dirs, &log) else {
        panic!("a fetch with no hosts allowed should fail:\n{}", read_log())
    };
    assert!(why.contains("refused access to") && why.contains("crates.io"), "{why}");

    // With the registry granted, it goes through the proxy.
    let granted = manifest(&["crates.io", "static.crates.io", "index.crates.io"]);
    assert_eq!(deps::fetch(&cfg, &granted, &dirs, &log), Prepared::Ready, "{}", read_log());
    assert!(read_log().contains("[proxy] tunnel to index.crates.io"), "{}", read_log());
    assert!(dirs.cache.join("cargo/registry").is_dir(), "the crate landed in the project's cache");

    // And the build needs nothing more: no network, and a throwaway cache.
    let offline = dirs.rebuild(&cfg).expect("a sandbox for the rebuild");
    let build_log = dir.path().join("build.log");
    let ran =
        offline.run("cargo build --offline && ./target/debug/probe", std::time::Duration::from_secs(600), &build_log);
    assert!(ran.unwrap().ok, "{}", std::fs::read_to_string(&build_log).unwrap_or_default());
}
