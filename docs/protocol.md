# Protocol

How donors' clients find projects and avoid stepping on each other, with no server in between. Everything here is version 1.

## Finding projects

A client builds its list of candidate projects from three sources and tries them in this order:

1. **Picks**: repositories the donor named.
2. **Registries**: curated lists.
3. **Discovery**: public repositories carrying a GitHub topic.

Within each group, the project the donor served longest ago comes first, so donations rotate. A repository that appears in more than one source counts as the most trusted one.

Whatever the source, a project receives work only if its default branch has a valid [manifest](manifest.md).

### Registries

A registry is a TOML file listing repositories. It can be a local file or live in a GitHub repository, referenced as `github:owner/repo` (reads `registry.toml`) or `github:owner/repo/path/to/file.toml`.

```toml
schema = 1
name = "Rust CLI tools that want help"

[[project]]
repo = "owner/name"
tags = ["rust", "cli"]
note = "Triage help is most useful"
```

| Key | Required | Meaning |
| --- | --- | --- |
| `schema` | yes | `1` |
| `name` | no | A name for the list. |
| `project.repo` | yes | `owner/name`. |
| `project.tags` | no | Donors can restrict a registry to projects with one of their chosen tags. |
| `project.note` | no | Free text for people reading the list. |

A registry only points. It cannot change what a project offers or grant anything the project's manifest does not. This repository's [`registry.toml`](../registry.toml) is the project's own curated list. No registry is configured by default; a donor adds the ones they trust to `projects.registries`.

### Discovery

The default topic is `clankathome`. A client with discovery enabled searches GitHub for public, unarchived, non-fork repositories carrying each configured topic, with at least `min_stars` stars, most recently updated first.

A donor can add narrower topics for a tailored pool, for example one a community agrees on for its own projects.

Discovered projects were vetted by nobody, so a client treats them more carefully: they are tried last, and their results are never posted unattended unless the donor has set a mode for that project by name.

## Work items

An item is an open issue or pull request carrying the label the manifest names for a kind of work. A client skips an item that is locked, of the wrong type (a pull request labeled for fixing, an issue labeled for review), already assigned (for fixes), or the donor's own pull request (for reviews).

## Markers

Claims and results are ordinary comments on the item that begin with an HTML comment, invisible when rendered:

```text
<!-- clank:claim v=1 kind=fix donor=alice agent=claude expires=2026-12-06T12:00:00Z -->
<!-- clank:done v=1 kind=fix donor=alice agent=claude outcome=pr ref=42 -->
```

| Field | Meaning |
| --- | --- |
| `v` | Protocol version, `1`. |
| `kind` | `fix`, `triage` or `review`. |
| `donor` | The GitHub login of the donor. |
| `agent` | The agent kind that did the work. |
| `expires` | Claims only. UTC, RFC 3339. |
| `outcome` | Results only: `pr`, `report`, `review` or `abandoned`. |
| `ref` | With `outcome=pr`, the pull request number. |

A marker counts only if it is the first thing in the comment and its `donor` is the comment's author. Quoting a marker does nothing, and nobody can claim or conclude work in another donor's name.

## Lifecycle of a claim

1. **Check.** Read the item's comments. The item is available for a kind of work if there is no live claim for that kind, no result for it other than `abandoned`, and fewer than `max_attempts` abandoned attempts. A claim past its `expires` counts as an abandoned attempt.
2. **Claim.** Post a claim comment with `expires` set to now plus the manifest's `claim_ttl_hours`.
3. **Confirm.** Read the comments again. Among live claims for that kind, the one with the lowest comment id wins. A client that lost deletes its comment and moves on.
4. **Conclude.** Edit the same comment into a result. For a fix, a one-line note with `outcome=pr` and the pull request number. For triage and review, the comment becomes the report itself. For a failed attempt, `outcome=abandoned`.

Each attempt therefore leaves exactly one comment, and its final state tells both people and clients what happened.

Claims for different kinds are independent: an issue can be claimed for triage while free for fixing.

In `dry-run` mode a client posts nothing, including claims.

## Pull requests

A fix is pushed to the donor's fork on a branch named `clank/fix-<issue>-<timestamp>` and proposed against the default branch. The `clank/` prefix is how open donated pull requests are counted against `max_open_prs`. The pull request body starts with `Fixes #<issue>.`, and ends with a list of check outcomes and a disclosure naming the agent and the donor.

## Before posting

Results can sit in a donor's outbox for hours. Immediately before posting, a client checks that the item is still open and still labeled, that the manifest still exists, that the project is under its pull request cap, and that no other donor has delivered a result of the same kind in the meantime. If any check fails, nothing is posted.

## Known weaknesses

- Anyone can post a claim and hold an item until it lapses. The claim names them, but nothing prevents it.
- The pull request cap is checked per client, so two donors working different issues at once can exceed it by one.
- Claims add a comment to the item, which some maintainers will find noisy.

A coordinator service removes all three. It replaces this document's claim lifecycle and leaves manifests, registries and work items as they are. See the [roadmap](../ROADMAP.md).
