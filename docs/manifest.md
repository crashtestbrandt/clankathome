# The project manifest

A manifest is how a project opts in to donated work and says what it wants. It is a TOML file on the default branch, at `.github/clank.toml` or `clank.toml` (checked in that order).

```sh
clank manifest init > .github/clank.toml   # a commented starter
clank manifest check                       # validate the one in this directory
clank manifest check owner/name            # validate one on GitHub
clank manifest try owner/name              # run setup and checks the way a donor's machine will
```

Clients read the manifest from the default branch before every unit of work, so an edit takes effect on the next unit and deleting the file opts the project out.

## Parsing is strict

A client must skip a project whose manifest it cannot fully understand: unknown keys, an unsupported `schema`, or an invalid value all mean no work is done. This is deliberate. A client that ignored a key it did not recognize might be ignoring a limit the maintainers set. The cost is that a typo disables donated work until it is fixed, which `clank manifest check` catches.

## Example

```toml
schema = 1

[project]
summary = "A fast TOML parser"
contact = "@maintainer"

[policy]
max_open_prs = 3
claim_ttl_hours = 24
max_attempts = 2
agents = []

[agent]
instructions = """
Keep changes minimal. Match the existing code style.
"""
setup = ["cargo fetch --locked"]
check = ["cargo test", "cargo clippy -- -D warnings"]
network = ["crates.io", "static.crates.io", "index.crates.io"]

[paths]
deny = ["Cargo.lock", "vendor/**"]

[work.fix]
label = "clank:fix"
max_diff_lines = 500
draft = true

[work.triage]
label = "clank:triage"

[work.review]
label = "clank:review"
```

## Reference

### Top level

| Key | Required | Meaning |
| --- | --- | --- |
| `schema` | yes | Format version. This document describes `1`. |

### `[project]`

Shown to donors. Both keys are optional.

| Key | Meaning |
| --- | --- |
| `summary` | One line about the project. |
| `contact` | Who to ask about donated work here. |

### `[policy]`

Limits that apply across all donors.

| Key | Default | Meaning |
| --- | --- | --- |
| `max_open_prs` | `3` | Open donated pull requests allowed at once. Counted by head branches starting with `clank/`. At the cap, no fix work is offered. |
| `claim_ttl_hours` | `24` | How long one donor's claim holds an item. From 1 to 168. In `queue` mode the donor must post within this time, so do not set it very short. |
| `max_attempts` | `2` | Abandoned attempts allowed per item and kind of work before donors leave it for a human. |
| `agents` | `[]` | Agent kinds accepted, such as `["claude"]`. Empty accepts any. |

### `[agent]`

What the agent is told and what it must do. All keys are optional.

| Key | Stage | Meaning |
| --- | --- | --- |
| `instructions` | | Guidance passed to the agent with every unit. Up to 8000 characters. If your project has a convention for pull request titles, state it here: the agent then proposes a title that follows it. Otherwise titles read `Fix #7: <issue title>`. |
| `setup` | pre-work | Commands that download and install what the build needs, run in order in a fresh checkout. This is the only step with a network. If one fails, the attempt is abandoned before the agent starts. |
| `check` | post-work | Commands that must pass. For a fix, the agent must report each one as passing or no pull request is opened. For a review, the outcomes are listed with the findings. |
| `network` | | Hosts `setup` downloads from, such as `crates.io`. HTTPS only. A donor only grants those on their own allowlist, which by default is the common package registries. |

All of these are single-line shell commands, and they only ever run inside a sandbox on the donor's machine.

### How setup and checks run

1. **Fetch.** The donor's client runs `setup` itself, with no agent present. The sandbox can write to the checkout and to a dependency cache kept for your project, and can reach the granted `network` hosts and nothing else.
2. **Work.** The agent runs with no network at all, against what `setup` fetched. The cache is read-only to it.
3. **Rebuild.** For a fix, the client deletes everything git does not track (build output, installed dependencies), runs `setup` again with no network, then runs every `check`. No pull request is opened unless they pass.

What that asks of your manifest:

- **Everything downloaded is downloaded in `setup`.** A check that fetches on first use (`cargo test` with nothing fetched, `npm test` with no `node_modules`) fails. Fetch explicitly: `cargo fetch --locked`, `npm ci`, `mix deps.get`.
- **`setup` works a second time with no network.** After a fetch, the common tools install from their cache. Clank points them at it (`CARGO_HOME`, `npm_config_cache`, `HEX_HOME`, `PIP_CACHE_DIR`, `GOMODCACHE`, `NUGET_PACKAGES`) and sets their offline switches.
- **List every host.** A git dependency needs `github.com`, which is not on a donor's default allowlist, so fewer donors can work on a project that needs it.
- **Tests that connect to a local server** work on Linux donors. On macOS they need the donor to set `sandbox.loopback`, which is off by default. Under Claude Code on macOS the same setting also governs listening on a port, which Mix does to take its build lock, so Elixir projects need it there.

`clank manifest try owner/name` runs steps 1 and 3 on your own machine and reports each command, including any host that was refused. Add `--manifest path/to/clank.toml` to try a manifest before committing it. It runs no agent and posts nothing.

Where a donor's machine has no sandbox the client can use (Windows, or Linux without bubblewrap), the agent runs `setup` inside its own sandbox with the granted hosts reachable, nothing is rebuilt, and the pull request says the check outcomes are the agent's own report.

### `[paths]`

| Key | Default | Meaning |
| --- | --- | --- |
| `deny` | `[]` | Globs that a donated fix may not touch. `*` crosses directory separators; `**` is accepted too. |

These are denied whatever the manifest says: `.github/workflows/**`, `.github/actions/**`, `.github/clank.toml` and `clank.toml`. A fix that touches a denied path is abandoned, not trimmed.

### `[work.*]`

Including a table turns that kind of work on. An empty table uses the defaults. Leave a table out to turn the kind off.

| Table | Key | Default | Meaning |
| --- | --- | --- | --- |
| `[work.fix]` | `label` | `clank:fix` | Issues with this label are offered for fixing. Assigned issues are skipped. |
| | `max_diff_lines` | `500` | Largest change accepted, as added plus deleted lines. |
| | `draft` | `true` | Open pull requests as drafts. |
| `[work.triage]` | `label` | `clank:triage` | Issues with this label are offered for reproduction. |
| `[work.review]` | `label` | `clank:review` | Pull requests with this label are offered for review. |

Donors cannot add labels to your repository, so the label is yours to apply and remove. Removing it withdraws the item: work already done but not yet posted is discarded.

## What a fix must satisfy

Before a pull request is proposed, the client checks the change itself, from git, not from the agent's description:

- at least one file changed
- no denied path touched
- no binary file, symlink or submodule added
- no more than `max_diff_lines` changed
- every `check` command reported as passing by the agent
- every `check` command passing again when the client rebuilds the change from clean, where it can

Failing any of these abandons the attempt and releases the claim.

## Being found

A manifest is enough for donors who name your repository. To be found by others:

- **Registries.** Ask to be added to a curated list. See [protocol.md](protocol.md#registries).
- **Discovery.** Add the GitHub topic `clankathome` to your repository. Donors who enable discovery scan for it. Because nobody vetted a discovered project, their clients hold its results for review before posting.
