# clank@home

**Donate the AI subscription headroom you weren't going to use to open source projects that asked for it.**

Most weeks, part of a Claude or Codex subscription resets unspent. Meanwhile maintainers have issues nobody has time to reproduce, pull requests waiting on a first review, and small bugs with obvious fixes. `clank` is a client, in the spirit of [Folding@Home](https://foldingathome.org), that notices when you have usage to spare and spends it on that work.

<p align="center">
  <img src="docs/demo/overview.svg" alt="Running clank with no arguments shows its wordmark and commands grouped by what you are doing" width="49%">
  <img src="docs/ui/dashboard.png" alt="The dashboard with two agents: claude working on a fix while codex is idle, today's and this week's budget, usage bars with a pace mark for each subscription, totals given so far, and recent runs" width="49%">
</p>

You drive it from the [**command line**](#from-the-command-line) (`clank run`) or from a local [**web interface**](#from-the-web-interface) (`clank up`).

Two rules shape everything else:

1. **Your subscription never leaves your machine.** Clank does not pool, proxy or share credentials. It runs the agent CLI you already have installed and logged in (`claude` or `codex`), locally, in that CLI's sandbox.
2. **Projects opt in.** Work only goes to repositories whose maintainers committed a manifest saying what they want and how much of it. No manifest, no donated work. Deleting the manifest opts out immediately.

> **Status: v0.2, early.** The pipeline is tested end to end against a local stand-in project, and has posted its first real results to this repository. It has not yet worked on a project owned by someone else. See [what is and isn't verified](#what-is-and-isnt-verified).

## Contents

- [See it first](#see-it-first)
- [For donors](#for-donors)
  - [Set up](#set-up)
  - [Choose what you donate from](#choose-what-you-donate-from)
  - [Choose who you donate to](#choose-who-you-donate-to)
  - [What "leftover" means](#what-leftover-means)
  - [From the command line](#from-the-command-line): `clank run`, the outbox, pausing, tab completion
  - [From the web interface](#from-the-web-interface): `clank up`, the dashboard, review, schedule
- [For maintainers](#for-maintainers)
- [Safety](#safety)
- [What is and isn't verified](#what-is-and-isnt-verified)
- [More](#more)
- [License](#license)

## See it first

Download the archive for your machine from the [releases page](https://github.com/crashtestbrandt/clankathome/releases) (Apple Silicon, Linux x86-64 or Windows x86-64), unpack it, and run:

```sh
./clank demo
```

The archive holds `clank` and, in a `hub` folder beside it, the web interface with its own runtime. Nothing else needs installing to try it. Keep the two together: `clank up` looks for `hub` next to the executable, so link `clank` into your `PATH` instead of moving it alone.

- **macOS:** the download is not signed by Apple. If macOS refuses to open it, clear the quarantine mark on the unpacked folder: `xattr -dr com.apple.quarantine clank-*`.
- **Linux:** needs glibc 2.35 or newer, which means Ubuntu 22.04, Debian 12, or later.
- **Windows:** there is no sandbox clank can use, so fixes are not rebuilt and checked there.

Or build from source, which needs Rust (and Elixir, if you want the web interface):

```sh
git clone https://github.com/crashtestbrandt/clankathome && cd clankathome
cargo install --path .
clank demo
```

<p align="center">
  <img src="docs/demo/demo.svg" alt="clank demo: three units of simulated work are found, claimed, worked, checked and posted" width="760">
</p>

`clank demo` builds a tiny project on your disk, plays GitHub in memory, and pushes three units of work through the real pipeline. Nothing leaves your machine. Add `--agent claude` or `--agent codex` to watch your own agent do the work in its sandbox; that spends a little of your subscription.

## For donors

There are two ways to run clank:

| | Start it with | Good for |
| --- | --- | --- |
| **[Command line](#from-the-command-line)** | `clank run` | One unit at a time, scripts, servers, reading the outbox in a terminal |
| **[Web interface](#from-the-web-interface)** | `clank up` | Leaving it running, watching live, reading a diff beside what will be posted, editing the schedule |

Both work from the same config, outbox and ledger in `~/.clankathome`, so work started in one can be reviewed in the other. Run one loop at a time: `clank run` or `clank up`, not both.

### Set up

You need `git`, the [GitHub CLI](https://cli.github.com) signed in (`gh auth login`), and `claude` or `codex` signed in to your subscription.

<p align="center">
  <img src="docs/demo/setup.svg" alt="clank init writes a config; clank doctor checks git, GitHub, the agent, subscription usage and projects" width="760">
</p>

`clank init` writes `~/.clankathome/config.toml`. `clank doctor` checks every dependency and shows whether you have usage to spare right now.

### Choose what you donate from

`clank init` sets up the agent it finds. Each table under `[agents]` is one subscription, and you can list more than one:

```toml
[agents.claude]

[agents.codex]
```

Each has its own usage, checked separately, so one with nothing to spare waits while another works. Under `clank up` or `clank daemon`, a unit per agent can be in progress at once; `clank run` gives them turns. Unless you name a `model`, clank asks each agent for the tier below its most capable. Details, including two accounts of one kind, are in [how it works](docs/how-it-works.md#more-than-one-subscription).

### Choose who you donate to

```toml
[projects]
repos = ["owner/name"]              # projects you pick; tried first
registries = ["github:owner/repo"]  # curated lists; tried next
tags = ["rust"]                     # only registry projects with one of these tags

[discover]
enabled = true                      # also find projects nobody listed
topics = ["clankathome"]            # public repos carrying this GitHub topic
min_stars = 10
```

There are three ways to find projects, in decreasing order of trust:

| Source | What it is | Who vouched for it |
| --- | --- | --- |
| `projects.repos` | Projects you name | You |
| `projects.registries` | A curated `registry.toml`, local or in a GitHub repo | Whoever maintains the list |
| `discover.topics` | Any public repo with the topic (default `clankathome`) | Nobody |

Every project still needs a valid manifest, whichever way it was found. Discovery is off by default. When it is on, discovered projects are tried last, and their results are held for your review even in `auto` mode unless you give that project a mode by name. `clank projects` shows what each project has on offer.

You can treat one project differently from the rest:

```toml
[project."owner/name"]
kinds = ["triage"]          # only reproduce bugs for this one
mode = "auto"               # trust it enough to post unattended
max_units_per_week = 2
```

### What "leftover" means

Clank will not start a unit unless all of these hold:

- You are inside your configured time windows (`budget.windows`, e.g. `"22:00-07:00"`).
- You are under your unit caps (`max_units_per_day`, `max_units_per_week`).
- Your subscription has usage to spare, read from the agent CLI itself.

The last test is about pace. If a week is 60% over and you have used 20% of the weekly allowance, you are well behind the pace that would use it all, so the gap is leftover. If you have used 55%, you are on track to need it, and clank keeps its hands off. The `reserve` setting (default 15%) is how far under pace you must be. Short windows, like Claude's five-hour one, only need to be under `max_short_window`, so donating never locks you out when you sit down to work. Clank never donates while your account is drawing paid overage.

<p align="center">
  <img src="docs/demo/status.svg" alt="clank status shows mode, budget, usage bars with a pace marker, the outbox and recent units" width="760">
</p>

In the bars, the vertical mark is the pace line: how much of the window has gone by. Usage to its left is usage you were not going to spend.

### From the command line

Everything clank does can be driven from the terminal. The [web interface](#from-the-web-interface) is optional.

#### Donate

```sh
clank run --once     # one unit, then exit
clank run            # keep going until stopped; sleeps when there is nothing to give
```

A new config starts in `dry-run`. Move up when you trust what you see:

| `mode` | Claims work publicly | Posts results |
| --- | --- | --- |
| `dry-run` (default) | No | Never. Results land in the outbox to read. |
| `queue` | Yes | When you run `clank outbox submit <id>` |
| `auto` | Yes | Immediately, unattended |

#### Read before it posts

Everything an agent wrote goes through the outbox. In `queue` mode, nothing is posted until you say so.

<p align="center">
  <img src="docs/demo/outbox.svg" alt="clank outbox lists pending work; clank outbox show prints the exact pull request text and diff" width="760">
</p>

`clank outbox show` prints exactly what would be posted, the diff for fixes, and where the agent's full transcript is. `submit` posts it; `discard` drops it and releases the claim so someone else can take the work.

#### Step away

<p align="center">
  <img src="docs/demo/pause.svg" alt="clank pause 2h stops new work for two hours; clank resume starts it again" width="760">
</p>

`clank pause` stops new work from starting, including in an already-running `clank run`. If a run is killed mid-unit (laptop lid, power, Ctrl-C), the next start notices, releases the claim it was holding, and says so. `clank clean` frees disk space without touching pending work.

#### Tab completion

```sh
clank completions            # prints the one line to add to your shell's startup file
```

Completion covers commands and flags, and also your data: `clank outbox show <tab>` offers your pending entries with a description of each, and `clank run --repo <tab>` offers your projects. Bash, zsh, fish, elvish and PowerShell are supported.

### From the web interface

```sh
clank up
```

One command starts the daemon, starts the web interface, and opens it in your browser, already signed in. Ctrl-C stops both, and so does `clank down` from any terminal. On a first run with no config, it writes one for you (in `dry-run`).

The interface is for the jobs a terminal does badly.

**Watch.** The dashboard, pictured in [the introduction](#clankhome), shows what each agent is working on and its phase as it changes, what the last decision to start or hold was and why, your budget, and each subscription's usage against the pace line. Here one agent is working while the other holds back, because its subscription is over pace.

**Review before it posts.** Each outbox entry shows the exact text that will be posted beside the diff, whether clank rebuilt the fix and re-ran its checks, and when the claim lapses. Submit asks once more before anything reaches GitHub.

<p align="center">
  <img src="docs/ui/outbox.png" alt="An outbox entry: a pending draft fix marked checks re-run, with Submit and Discard, the pull request text on the left and the one-line patch on the right" width="860">
</p>

**Schedule.** Change the mode, the unit caps, the time windows and the headroom rule. Saving edits your `config.toml` in place, comments included, and applies from the daemon's next check.

<p align="center">
  <img src="docs/ui/schedule.png" alt="The schedule page: dry run, queue or auto; units per day and week; time windows; reserve and short-window ceiling; and the settings that are edited in the config file" width="860">
</p>

A fourth page lists your projects and what each offers right now. The screenshots show the interface's built-in example data (`CLANK_HUB_FAKE=1`, or `team` for two agents).

The interface holds no state and no credentials: it is a client of the daemon, which makes every GitHub call. Both listen on the loopback interface only, behind a per-run token.

From a download, the interface is already built and needs nothing installed. Built from source, `clank up` runs it from this repository's `hub/` directory, which needs Elixir. Either way, `clank daemon` runs the same loop and API with no interface.

## For maintainers

<p align="center">
  <img src="docs/demo/manifest.svg" alt="clank manifest init writes a starter manifest; clank manifest check validates it and summarizes what it offers" width="760">
</p>

1. Commit a manifest as `.github/clank.toml` (or `clank.toml`) on your default branch. [`examples/clank.toml`](examples/clank.toml) is the commented starter that `clank manifest init` prints.
2. Create the labels it names, and apply one to an issue or pull request to offer it.
3. Optionally add the GitHub topic `clankathome` to your repository so donors who have not listed you can find you, and open a pull request against a registry.

| Label (default) | Put it on | You get |
| --- | --- | --- |
| `clank:fix` | An issue | A draft pull request from the donor's fork |
| `clank:triage` | A bug report | A comment: reproduced or not, exact steps, a minimal reproduction |
| `clank:review` | A pull request | A comment with findings, by file and line |

You stay in control:

- **Volume.** `max_open_prs` caps open donated pull requests across all donors. One donor works an item at a time, and an item is left alone after `max_attempts`.
- **Scope.** `paths.deny` lists what donated changes may not touch. CI workflows and the manifest itself are always off limits. `max_diff_lines` bounds the size of a fix.
- **Quality bar.** `agent.setup` fetches your dependencies, and every command in `agent.check` must pass, both for the agent and again when the donor's client rebuilds the fix from clean, or no pull request is opened. `agent.instructions` reaches the agent with every unit.
- **Disclosure.** Every pull request and comment says an AI agent wrote it, which one, and whose donated usage paid for it. Agent-written text cannot @-mention anyone.
- **Exit.** Remove a label and pending work for that item is not posted. Delete the manifest and everything stops.

Find out whether a donor's machine can build your project before one tries:

```sh
clank manifest try owner/name                          # the manifest on your default branch
clank manifest try owner/name --manifest clank.toml    # one you have not committed yet
```

It clones the project, runs `setup` with only the hosts you listed reachable, then builds from clean and runs every check with no network, and reports each command and any host that was refused. No agent runs and nothing is posted.

The full format is in [docs/manifest.md](docs/manifest.md).

## Safety

Running an agent on other people's repositories, fed text written by strangers, is the dangerous part of this idea. The design assumes the issue text is hostile.

- **The agent holds no credentials.** Clank does every GitHub read and write itself, through your `gh` login. The agent's environment is scrubbed of tokens and API keys, and it cannot reach GitHub.
- **The agent is sandboxed.** With Claude Code, shell commands can write only inside the checkout and a temporary directory, cannot read `~/.ssh`, `~/.aws`, `~/.config/gh` and similar, and have no network. Codex runs in its `workspace-write` sandbox, also with the network off.
- **Dependencies are fetched without the agent.** Before the agent starts, clank runs the project's setup in its own sandbox, where the only way out is a proxy that passes HTTPS to the package registries the project asked for and you allow.
- **Your own agent setup stays out of it.** Claude Code runs in safe mode with no MCP servers, so no hooks, skills, plugins or `CLAUDE.md` are loaded, yours or the repository's. Codex skips your config file and exec rules.
- **Clank does not run code from the checkout.** The real git directory lives outside the tree the agent can write to, and hooks are disabled, so a planted git hook or config never executes.
- **Output is checked, not trusted.** The change is read from git, not from the agent's description: protected paths, binary files, symlinks and oversized diffs all cause the attempt to be abandoned. For a fix, clank deletes everything git does not track, rebuilds in its own sandbox with the network off, runs the project's checks, and proposes nothing unless they pass.

What is not yet covered is listed in [docs/how-it-works.md](docs/how-it-works.md#known-gaps).

**Check your provider's terms.** Clank automates the CLI you are licensed to use, on your machine, for contributions made under your own GitHub account. Whether unattended use like this fits your subscription's terms is for you to confirm with your provider; this project makes no claim about it.

## What is and isn't verified

| | |
| --- | --- |
| Manifest, registry, config and protocol parsing; budget, windows and pace rules | Unit tested |
| The full unit lifecycle (claim, checkout, work, checks, outbox, push, pull request, comments, recovery) | End-to-end tested with real git against an in-memory GitHub |
| Claude Code and Codex adapters, sandboxing, usage readout | Run for real on macOS (Claude Code 2.1, Codex CLI 0.173) against the local demo project |
| Reading from GitHub (repository lookup, manifests, topic search) | Run against live public repositories |
| Writing to GitHub (claims, pushes, pull requests, comments) | Run live against this repository: a triage report on [#3](https://github.com/crashtestbrandt/clankathome/issues/3) and a fix as [#5](https://github.com/crashtestbrandt/clankathome/pull/5) |
| Fetching dependencies through the allowlist, then building from clean with no network | Run on macOS against four real projects (Cargo and Mix); the sandbox and proxy are tested on Linux in CI |
| Forking another owner's project, and review work | **Not yet run against live GitHub** (both need a second account) |
| Linux | The test suite with the sandbox required, a real `cargo fetch` through the proxy with an offline build, and `clank demo`, on x86-64 in CI and on arm64 in a container. **No unit with a real agent yet** |
| The download: `clank` with the web interface beside it | Built for all three platforms in CI, where the packaged interface is started and must accept its token. `clank up` run from the Apple Silicon archive with no Elixir installed. The Linux archive started on Ubuntu 22.04 and 24.04 and minimal Debian 12 |
| Windows | Built and linted in CI, and the packaged interface starts there. **`clank up` and a unit of work have not been run** |

## More

- [docs/how-it-works.md](docs/how-it-works.md): the lifecycle of a unit, where everything lives on disk, and the safety model
- [docs/manifest.md](docs/manifest.md): the project manifest format
- [docs/protocol.md](docs/protocol.md): claims, results, registries and discovery
- [ROADMAP.md](ROADMAP.md): what comes next, including the coordinator

## License

**MIT OR Apache-2.0**, at your option. See [LICENSE](LICENSE).

Contributions are dual-licensed the same way. Inbound equals outbound; no CLA.

The animations in this README are recordings of the real binary, regenerated with `python3 scripts/record-demos.py`.
