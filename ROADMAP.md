# Roadmap

Where clank@home is, and where it is going. Three things stand between today's client and one that is useful at scale: **local orchestration**, **dependency management**, and **hosted coordination**. They are built in that order, because each rests on the one before.

## Today: v0.1

A donor client, in Rust, that coordinates through GitHub itself.

- Three kinds of work: fix a labeled issue, reproduce a labeled bug report, review a labeled pull request
- Project manifests (`clank.toml`), curated registries, and discovery by GitHub topic
- Claude Code and Codex adapters, plus any custom command
- Headroom detection from the agent CLI's own usage figures, with unit caps and time windows
- Claims and results as marked GitHub comments, so no server is needed
- An outbox with three levels of supervision: `dry-run`, `queue`, `auto`
- Per-project overrides, pause and resume, recovery from interrupted runs, cleanup

## First: prove it on a live project

Run the client against a real opted-in repository, starting with this one, and fix what breaks. Nothing below matters until a claim, a pull request and a comment have each been posted to GitHub for real.

## 1. Local orchestration

Today clank is mostly one serial loop around the agent. Orchestration makes clank the thing in charge of a unit's whole life on the donor's machine.

**A daemon with a local API.** One long-running `clank` process owns the schedule, the units and every GitHub write. It exposes a small API on the loopback interface, with an event stream. The command line and the web interface are both clients of it; neither holds state, and `config.toml` stays the source of truth.

**A web interface for scheduling and monitoring.** Optional, served locally, built in Phoenix LiveView. It is the same application as the hosted coordinator, running in a local mode, so the dashboards are written once. It does three jobs: review the outbox (diff, pull request text and check results side by side, then approve), watch a unit move through its phases, and edit windows, budgets and per-project settings. Because it can post under the donor's GitHub identity, it binds to loopback only, requires a session token, and rejects requests with a foreign `Host`.

**A sandbox clank owns.** *Started.* Clank now has its own sandbox (Seatbelt on macOS, bubblewrap on Linux) and uses it to re-run a project's checks after the agent finishes, refusing a fix that does not pass there. Still to do: run `setup` and a baseline in it before the agent starts, so every stage of a unit is a step clank runs itself; and rebuild from clean so a poisoned build cache cannot fake a pass.

**Units that survive.** A unit's state is persisted at each stage, so a laptop going to sleep resumes the work on waking. Today the claim is released and the work is lost.

**Cross-checking.** A second agent or model reviews a fix before it reaches the outbox. Different models make different mistakes, and a donor with two subscriptions can spend the cheaper one on this.

**Following work after it is posted.** Notice review comments and failing CI on pull requests clank opened and offer a follow-up unit; record whether each result was merged, closed or ignored; delete merged branches.

**One command, no toolchain.** `clank up` starts the daemon and the interface together, but runs the interface from source, which needs Elixir. Releases should carry the interface prebuilt for each platform, fetched and checksum-verified on first use.

**Running in the background.** `clank service install` for launchd and systemd, and a desktop notification when work is waiting or a claim is about to lapse.

Not planned here: running units in parallel. The subscription's rate limit is the bottleneck, not the machine.

## 2. Dependency management

Getting a stranger's project to build inside a sandbox is the practical limit on which projects clank can help. Today a project's setup must download its dependencies with the agent present and the network open to package registries, and under Codex it cannot download at all.

**Two phases.** Clank runs the project's fetch step in its own sandbox with the network on and no agent present. Then the agent works with the network off entirely, against the fetched dependencies. The agent never has a network, which closes the remaining exfiltration path, and Codex works like Claude. Install scripts still execute during the fetch, so that phase runs sandboxed with no secrets in reach.

**A cache per project.** Keyed by the lockfile's hash, mounted read-only for the agent, so each unit does not start by downloading the world.

**Toolchains.** A project declares the versions it needs (in the manifest, or by pointing at the version file it already has) and clank provides them, so a donor does not need the right Node or Rust installed by hand.

**Per-kind setup.** Separate `setup` and `check` for each kind of work: reproducing a bug rarely needs what a fix needs.

This depends on the sandbox from part 1.

## 3. Hosted coordination

Opt-in, for donors and for projects. Comment-based claims need no infrastructure, but they are noisy, they let two donors exceed a project's cap by racing on different issues, and they give nobody credit. A coordinator, in Elixir on OTP, takes over those jobs. The GitHub-native mode stays as a permanent fallback.

**What it owns.**

- **Assignment by lease.** Hand out units, expire them when a donor disappears, reassign. No claim comments and no races. Leases live in Postgres; processes only watch the clock.
- **Credit.** Per-donor and per-team statistics, in the Folding@Home tradition: units run, results merged, hours donated.
- **Reputation.** How often a donor's or an agent's results are merged, so a project can require a track record before accepting unattended work.
- **A view for maintainers.** What is in flight on their project, what was donated, and a throttle.
- **Abuse handling.** A way to stop sending work to, or accepting work from, bad actors.

**What it never holds.** Subscription credentials, or write access to anyone's GitHub. Donors keep posting under their own identity. Clients keep reading each manifest from the project's repository, so a compromised coordinator cannot point agents at arbitrary targets.

**How clients talk to it.** Plain HTTPS, with lease renewal as the heartbeat. Donor machines are intermittent by nature, so they do not hold a socket open. Live views are for browsers.

The manifest format and the client's unit lifecycle do not change. The client gains a second implementation of "find and claim work."

## Also

- **Reviews as reviews.** Findings posted as a pull request review with comments anchored to lines, not one long comment.
- **A model or agent per project or per kind of work.** A small model for triage, a large one for fixes.
- **Run elsewhere.** Linux, then Windows. More agents. More forges (GitLab, Forgejo).
- **More kinds of work**, each needing its own answer to "how does clank check the result without trusting the agent?": tests for named paths, documentation fixes, dependency updates, bisecting a regression, and long jobs split across donors such as fuzzing.

## How decisions are recorded

Architectural decisions get a short record in `docs/adr/`. Interfaces other programs depend on (the manifest, the claim protocol, the local API) are specified in `contracts/` before they are built.

## Open questions

- **Provider terms.** Whether unattended, donated use fits each subscription's terms is unsettled, and it is the question this project depends on most. A hosted coordinator raises the stakes. If a provider offered an explicit way to donate usage, clank should use that instead.
- **Is the work good enough?** The measure that matters is the share of donated results maintainers merge or act on. Nothing measures it yet.
- **Trust in discovered projects.** A topic and a manifest are easy to fake, and stars are a weak filter.
- **Claim spam.** Anyone can post a claim comment and hold an item until it lapses. Only the coordinator stops it.

## Not planned

- Pooling, proxying or reselling subscription access. Credentials stay on the donor's machine.
- Working on projects that have not opted in.
- Posting anything without disclosing that an AI agent wrote it.
