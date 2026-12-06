# How it works

What happens to a unit of work from start to finish, where everything lives, how work is shaped per project, and what the safety model does and does not cover.

## The life of a unit

A unit is one attempt at one item: fixing an issue, reproducing a bug report, or reviewing a pull request.

```text
 gate ──▶ find ──▶ claim ──▶ pre-work ──▶ work ──▶ post-work ──▶ outbox ──▶ submit ──▶ after
```

| Stage | Who does it | What happens |
| --- | --- | --- |
| **Gate** | clank | Is clank paused? Inside a time window? Under the unit caps? Does the subscription have usage to spare? Any "no" and nothing starts. |
| **Find** | clank | Gather projects (picks, registries, discovery), read each manifest, list labeled items, and take the first one that is free. |
| **Claim** | clank | Post a claim comment so other donors skip the item. Skipped in `dry-run`. |
| **Pre-work** | clank | A clean checkout: fetch, reset, remove every leftover file. For a review, the pull request's head. Then clank runs the project's `setup` commands in its own sandbox to fetch dependencies. A failure here ends the unit before any subscription is spent. |
| **Work** | the agent | The task itself, in the agent's sandbox, with no network and the issue text marked as untrusted. For a fix it runs the checks once first, to learn what already fails. |
| **Post-work** | the agent, then clank | The agent runs the project's `check` commands and reports each outcome on its own line. Clank then inspects the result itself: the status, the check lines, and the actual change as git sees it. For a fix, it rebuilds the change from clean in its own sandbox and runs the checks again. |
| **Outbox** | clank | A result that passes is written to the outbox with the exact text to be posted. One that fails is abandoned and its claim released. |
| **Submit** | you, or clank in `auto` | Re-check that the work is still wanted, then push and open the pull request, or post the comment. |
| **After** | clank | The claim comment becomes the record of the result. The run is added to the ledger, which is what the unit caps count. |

Every agent run counts against your budget, including abandoned ones, because it spent subscription either way.

### Who runs a project's commands

A project's `setup` and `check` commands are code from the internet, so they only ever run inside a sandbox.

Clank has a sandbox of its own for this (Seatbelt on macOS, bubblewrap on Linux): writes confined to the checkout, credentials unreadable, network off. A unit uses it three times.

| Step | Who | Network | Dependency cache |
| --- | --- | --- | --- |
| **Fetch**: the project's `setup` | clank, no agent present | The hosts the project asked for and you allow, through clank's proxy | Writable |
| **Work**: the task and the checks | the agent, in its own sandbox | None | Read-only |
| **Rebuild**: `setup` then `check`, from clean | clank | None | A throwaway copy |

- **The agent never has a network.** Nothing it reads can be sent anywhere except into its own answer, which you read before it is posted.
- **The proxy is the only way out during the fetch.** It tunnels HTTPS to the allowed hosts and refuses the rest. When a setup fails, the reason names the hosts that were refused.
- **The rebuild starts from what git tracks.** Clank deletes build output and installed dependencies first, so nothing the agent left outside the change can make a check pass. The output is kept beside the agent's transcript.
- **Some tools write to their cache even offline**, so the rebuild gets a copy. The copy shares storage with the original where the filesystem allows, and is discarded.

So an agent's claim that the checks pass is not taken on trust. Where clank has no working sandbox (Windows, or Linux without bubblewrap), it does not run project commands at all: the agent runs `setup` in its own sandbox with the allowed hosts reachable, and the pull request says the checks are the agent's own report. Set `sandbox.verify = false` to skip the rebuild everywhere.

`clank manifest try owner/name` runs the fetch and the rebuild for any project, with no agent, to show whether a donor's machine can build it.

## Where things live

Everything clank keeps is under one directory, `~/.clankathome` by default. Set `CLANK_HOME` or pass `--home` to move it.

```text
~/.clankathome/
├── config.toml          your settings
├── ledger.jsonl         one line per agent run; what the budget counts
├── outbox/
│   └── <id>.json        a finished result and the exact text to post
├── logs/
│   ├── <id>.jsonl       the agent's full transcript for a unit
│   ├── <id>.stderr
│   ├── <id>.setup.log   output of setup, and each host the proxy passed or refused
│   └── <id>.verify.log  output of the rebuild and the checks
├── work/
│   └── <owner>__<repo>/
│       ├── tree/        the checkout the agent works in
│       ├── git/         the real git directory, outside the agent's reach
│       ├── cache/       dependencies fetched by setup, kept between units
│       └── scratch/     temporary files for clank's own sandbox
├── inflight/
│   └── <agent>.json     present only while that agent is working a unit
├── paused               present only while paused
└── daemon.json          present only while `clank daemon` runs: its port and token
```

An outbox id looks like `greeter-fix-7-l2dw`: repository, kind, item number and a short tag. Any unambiguous part of it works on the command line, and tab completion offers them.

On the project side there is one file, the manifest, at `.github/clank.toml` or `clank.toml`. Nothing else is added to a repository. A fix lives on a `clank/…` branch in your fork.

`clank clean` removes transcripts and finished outbox entries older than 30 days, and checkouts of projects with nothing pending. It never touches pending work, the ledger or the config.

## Shaping work per project

Three layers decide what happens for a given repository. Each narrows the one before.

1. **The project's manifest** says what may be done at all: which kinds of work, under which labels, with what limits, setup and checks.
2. **Your defaults** say what you offer everyone: `work.kinds`, `mode`, the budget.
3. **Your per-project overrides** adjust that for one repository:

```toml
[project."owner/name"]
kinds = ["triage", "review"]   # never open pull requests here
mode = "auto"                  # post without waiting for me
max_units_per_week = 2         # at most this share of my week
```

The kinds worked for a project are those both sides allow. The mode is your override if there is one, otherwise your default, except that a project found only by topic discovery is held to `queue` at most. `--dry-run` on the command line overrides everything.

Your sandbox allowlist works the same way: a project asks for hosts in its manifest, and its setup can reach the ones that are also on your list. The list is the common package registries by default. Add to it with `sandbox.extra_domains`, or replace it with `sandbox.allowed_domains`.

## More than one subscription

Each table under `[agents]` in your config is one subscription to donate from:

```toml
[agents.claude]

[agents.codex]
model = "gpt-6.2-astra"        # unset: one tier below that agent's best

[agents.work-claude]           # a second account of the same kind
kind = "claude"
env = { CLAUDE_CONFIG_DIR = "/Users/ada/.claude-work" }
```

The name after the dot is yours; it is the agent's kind unless `kind` says otherwise. A config with a single `[agent]` table still works and means a team of one.

What is per agent and what is shared:

| | Per agent | Shared |
| --- | --- | --- |
| Subscription usage and the headroom rule | ✓ | |
| Model, timeout, environment | ✓ | |
| The unit in progress | ✓ | |
| Unit caps, time windows, pause | | ✓ |
| Projects, outbox, ledger | | ✓ |

- **The daemon runs a loop per agent**, so a unit per agent can be in progress at once. An agent whose subscription has nothing to spare waits while the others work.
- **`clank run` works one unit at a time** and gives the agents turns, starting after the one that last worked.
- **Two agents never work in one project at once.** They would share its checkout. The second takes another project or waits.
- **A unit in progress counts against the caps immediately**, so two agents starting together cannot exceed them.
- **Two agents of one kind must be different accounts.** Clank refuses a config where they would share a login, because it would count one allowance twice. `env` is how each is pointed at its own login directory.
- **A project can be limited to some agents**: `agents = ["codex"]` under `[project."owner/name"]`. A project's manifest can also refuse a kind of agent.
- **The team is read when the daemon starts.** Add or remove an agent, then restart it.

## Living with it

Clank is meant to run in the background of a machine you also use, so it expects to be interrupted.

- **It stops by itself.** Outside your windows, over your caps, or without usage to spare, `clank run` sleeps and checks again every `budget.poll_minutes`.
- **You can stop it.** `clank pause 2h` or `clank pause` takes effect in a running `clank run` at its next check. A unit already in progress finishes.
- **It survives being killed.** While a unit is in progress a note sits in `inflight/`, one per working agent. If the process dies, the next `clank run` finds the note, releases the claim, and tells you.
- **It tells you what is waiting.** `clank status` shows pending results and warns when a claim is within six hours of lapsing. A lapsed claim means another donor may take the item; if one delivers first, your copy is not posted.
- **Catching up is one command.** `clank outbox` lists what was produced while you were away.

## The daemon and the web interface

`clank daemon` is `clank run` with a local API attached. It runs the same loop and additionally serves, on the loopback interface only, what a dashboard needs: status, the outbox, the schedule, and a live stream of events. The interface is specified in [`contracts/local-api.md`](../contracts/local-api.md).

The web interface in `hub/` is a client of that API. It holds no state and no credentials: the daemon makes every GitHub call. It exists for three jobs that are awkward in a terminal: reading a diff beside the text that will be posted before approving it, watching a unit move through its phases, and editing the schedule.

```sh
clank up          # the daemon, the web interface, and a browser tab, in one command
clank daemon      # or the daemon alone
```

`clank up` makes the interface's access token itself and opens the signed-in link, so there is nothing to copy. Stopping it stops both: Ctrl-C where it was started, or `clank down` from anywhere. A unit in progress when it stops is lost, and its claim is released the next time clank starts.

Both protect themselves the same way: loopback only, a token per run, and requests with an unexpected `Host` header are refused, so a web page you visit cannot reach them.

Running as a login service and notifying you on the desktop are on the [roadmap](../ROADMAP.md). For now, run the daemon in a terminal multiplexer or under your own service manager.

## Safety model

The threat is a hostile item: an issue or pull request written to make the agent do something other than the task. The agent reads it, so assume it can be talked into trying. The design limits what trying can achieve.

| If the agent is subverted and tries to… | What stops it |
| --- | --- |
| Use your GitHub access | It has none. Clank makes every GitHub call; the agent's environment has no tokens and its sandbox cannot reach GitHub. |
| Read your secrets | Under Claude Code, its shell cannot read `~/.ssh`, `~/.aws`, `~/.gnupg`, `~/.config/gh`, `~/.netrc`, `~/.docker`, `~/.kube`, `~/.npmrc`, cargo credentials or gcloud config, plus anything in `sandbox.deny_read`, and its file tools cannot read outside the checkout. Codex is weaker here; see the gaps below. |
| Send data out | It has no network. Dependencies are fetched before it starts, by clank, with no agent present. |
| Change files on your machine | Shell writes are confined to the checkout and a temporary directory. |
| Run code outside the sandbox later | Clank never executes anything from the checkout. The git directory is outside the tree the agent can write, clank names it explicitly on every git command, and hooks are disabled. |
| Use your MCP servers, hooks or plugins | Claude Code runs in safe mode with no MCP servers: nothing of yours and nothing the repository ships is loaded. Codex skips your config file and exec rules. |
| Slip something into the project | A fix that touches CI workflows, the manifest or a denied path, adds a binary, symlink or submodule, or exceeds the size limit is abandoned. Pull requests open as drafts. |
| Notify or harass people | `@name` mentions in agent-written text are broken before posting. Every result discloses that an agent wrote it. |
| Burn your subscription | Unit caps, a per-unit timeout, and the headroom rule bound what any run can spend. |

What remains is what the agent writes: the pull request or comment body. In `dry-run` and `queue` modes you read that before it is posted.

### Known gaps

- **A project's own commands are trusted more than its issues.** `setup` and `check` come from the manifest on the default branch, so a maintainer wrote them, but they are still code from the internet. They run sandboxed, with your credentials unreadable. During the fetch they can reach the allowed registries, and could encode into requests to one anything else your user can read.
- **On macOS, `sandbox.loopback = true` exposes local services.** It lets a project's commands, and the agent, connect to anything listening on your machine, not only the servers its own tests start. It is off by default, so test suites that need it fail there. With it off, Claude Code's sandbox also refuses to listen on a port, which Mix needs, so Elixir projects cannot be worked under Claude Code on macOS without it.
- **Without a sandbox clank can use, the agent fetches.** On Windows, or Linux without bubblewrap, the agent runs setup with the allowed hosts reachable, as before.
- **Triage and review results are not verified**; only fixes have checks to re-run.
- **Clank's own sandbox is tested on macOS and Linux, by the test suite.** On Linux that includes a real `cargo fetch` through the proxy and an offline build. A whole unit with a real agent has only been run on macOS.
- **Inside a Linux container the sandbox is weaker.** A private process list cannot be mounted there, so a project's commands can see the container's other processes that belong to the same user, including what `/proc` shows of them. Writes, credentials and the network are confined as usual. `clank doctor` says when this applies.
- **Claude's sandbox is tested on macOS only.** Linux uses a different mechanism and has not been exercised here.
- **The dependency pipeline is proven for Cargo and Mix.** The cache settings for npm, pip, Go, NuGet and Bundler are in place and untested.
- **Codex with fetched dependencies has not been run.** Its sandbox keeps the network off, which now suits it, but no unit has been worked that way yet.
- **Codex's sandbox does not restrict reads.** The deny-read list is applied only under Claude Code. Under Codex the agent can read what your user can; with the network off, the only place it can put what it reads is its own output.
- **A custom command agent is not sandboxed by clank.** With `agent.kind = "command"` containment is your responsibility.
- **Reads inside the sandbox are denied by list, not allowed by list.** A secret in a location clank does not know about is readable by the agent's shell, though with the network restricted it has nowhere to send it except its own output.
- **Forking and review work have not been exercised against live GitHub.** Claims, pushes, pull requests and comments have, on this repository, where the donor is also the owner.
