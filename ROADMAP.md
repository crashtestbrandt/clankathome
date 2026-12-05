# Roadmap

Where clank@home is, and where it is going. Items are ordered by what unblocks the most, not by date.

## Now: v0.1

A working donor client, in Rust, that coordinates through GitHub itself.

- Three kinds of work: fix a labeled issue, reproduce a labeled bug report, review a labeled pull request
- Project manifests (`clank.toml`), curated registries, and discovery by GitHub topic
- Claude Code and Codex adapters, plus any custom command
- Headroom detection from the agent CLI's own usage figures, with unit caps and time windows
- Claims and results as marked GitHub comments, so no server is needed
- An outbox with three levels of supervision: `dry-run`, `queue`, `auto`
- Per-project overrides, pause and resume, recovery from interrupted runs, cleanup
- Shell completion, including outbox entries and projects

## Next: make it trustworthy on real projects

**Prove the GitHub write path.** Run the client against a real opted-in repository, starting with this one, and fix what breaks. Until this is done, v0.1 is a prototype.

**Verify checks independently.** Today a project's `setup` and `check` commands run inside the agent's sandbox, and clank believes the agent's line-by-line report of them. Clank needs a sandbox of its own (Seatbelt on macOS, bubblewrap on Linux) so it can re-run the checks itself after the agent finishes and before anything is posted. That same sandbox would give the Codex adapter a per-domain network allowlist, which it lacks.

**Follow work after it is posted.** A donated pull request is the start of a conversation. Clank should notice review comments and failing CI on pull requests it opened and offer a follow-up unit; record whether each result was merged, closed or ignored; and delete merged branches from the donor's fork.

**Run in the background properly.** `clank service install` for launchd and systemd, a desktop notification when work is waiting for review or a claim is about to lapse, and immediate claim release on Ctrl-C instead of at the next start.

**Reviews as reviews.** Post review findings as a pull request review with comments anchored to lines, not one long comment.

**More control per project.** A different model or agent per project or per kind of work (a small model for triage, a large one for fixes), and per-kind `setup` and `check` in the manifest.

**Reuse between units.** Keep dependency and build caches per project, inside the sandbox's reach, so every unit does not start by downloading the world.

**Run elsewhere.** Linux first, then Windows. More agents (Gemini CLI and others). More forges (GitLab, Forgejo).

## Later: the coordinator

Comment-based claims are simple and need no infrastructure, but they are noisy, they cannot stop two donors racing on different issues past a project's cap, and they give nobody credit. A coordinator service, planned in Elixir, takes over those jobs. The manifest format and the client's unit lifecycle do not change; the client gains a second implementation of "find and claim work."

- **Assignment.** Hand out units, so there are no claim comments and no races
- **Credit.** Per-donor and per-team statistics, in the Folding@Home tradition: units run, results merged, hours donated
- **Reputation.** Track how often a donor's or an agent's results are merged, and let projects require a track record before accepting unattended work
- **A view for maintainers.** What is in flight on their project, what was donated, and a throttle
- **Abuse handling.** A way to stop sending work to, or accepting work from, bad actors
- **Signed registries** so a curated list cannot be altered in transit

## Later: more kinds of work

Each needs its own answer to "how does clank check the result without trusting the agent?"

- Writing tests for named paths
- Documentation fixes
- Dependency updates with changelog review
- Bisecting a regression to the commit that introduced it
- Long-running jobs split across donors, such as fuzzing or benchmark sweeps

## Open questions

- **Provider terms.** Whether unattended, donated use fits each subscription's terms is unsettled, and it is the question this project depends on most. If a provider offered an explicit way to donate usage, clank should use that instead.
- **Is the work good enough?** The measure that matters is the share of donated results maintainers merge or act on. Nothing measures it yet.
- **Trust in discovered projects.** A topic and a manifest are easy to fake. Stars are a weak filter. What should a project have to show before strangers' agents work on it?
- **Claim spam.** Anyone can post a claim comment and hold an item until it lapses. The marker names its author, but nothing stops it short of the coordinator.
- **Licensing.** The project has no license yet.

## Not planned

- Pooling, proxying or reselling subscription access. Credentials stay on the donor's machine.
- Working on projects that have not opted in.
- Posting anything without disclosing that an AI agent wrote it.
