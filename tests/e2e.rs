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
        let filter = Filter { kind: Some(kind), number: None };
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
    assert!(runner::recover(&ctx).is_none(), "nothing to recover on a clean start");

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
        started: Utc::now(),
    };
    std::fs::write(rig.home.join("inflight.json"), serde_json::to_string(&note).unwrap()).unwrap();
    assert!(rig.unit(WorkKind::Fix).is_none(), "the dead run still holds the issue");

    let left = runner::recover(&ctx).expect("the interrupted unit is found");
    assert_eq!(left.number, 7);
    assert!(matches!(rig.markers(7).as_slice(), [Marker::Done { outcome: Done::Abandoned, .. }]));
    assert!(rig.unit(WorkKind::Fix).is_some(), "the issue is workable again");
    assert!(runner::inflight(&rig.home).is_none());

    // A finished unit leaves no note behind.
    assert!(matches!(rig.run(WorkKind::Triage, Mode::Queue), Outcome::Queued(..)));
    assert!(runner::inflight(&rig.home).is_none());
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
    let filter = Filter { kind: Some(WorkKind::Fix), number: None };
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
