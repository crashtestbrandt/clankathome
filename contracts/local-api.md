# Local API

The interface between the `clank` daemon and its clients on the same machine: the web interface and, later, the command line. Version 1.

The daemon owns all state and makes every GitHub call. Clients read and request; they hold nothing.

## Transport

- HTTP/1.1 on the loopback interface only: `http://127.0.0.1:<port>/v1`.
- The port is chosen by the operating system at start unless `--port` is given.
- JSON request and response bodies, UTF-8. Timestamps are RFC 3339 in UTC. Durations are whole seconds.

## Discovery

While it runs, the daemon keeps a file at `$CLANK_HOME/daemon.json`, readable only by its owner:

```json
{ "port": 51234, "token": "…", "pid": 4242, "version": "0.1.0", "started": "2026-12-05T18:00:00Z" }
```

A client reads this file to find the daemon. The file is removed on a clean exit. A client that cannot connect to the port treats the daemon as not running.

## Security

Every request is checked, in this order:

1. **Host.** The `Host` header must be `127.0.0.1:<port>` or `localhost:<port>`. Anything else is `403`. This defeats DNS rebinding from a web page.
2. **Token.** `Authorization: Bearer <token>` must match the token in `daemon.json`. Missing or wrong is `401`.

The daemon sends no CORS headers, so browsers cannot call it cross-origin. The web interface calls it from its server, never from the page.

## Errors

```json
{ "error": { "code": "not_found", "message": "no outbox entry matches `abc`" } }
```

| Status | `code` | When |
| --- | --- | --- |
| 400 | `bad_request` | Malformed JSON or parameters |
| 401 | `unauthorized` | Missing or wrong token |
| 403 | `forbidden_host` | Unexpected `Host` header |
| 404 | `not_found` | No such route or entry |
| 409 | `conflict` | The action cannot be taken in the current state; `message` says why |
| 422 | `invalid` | A config change failed validation; `message` says which field |
| 500 | `internal` | Anything else |

## Resources

### `GET /v1/status`

Everything a dashboard needs in one call. It never contacts GitHub or the agent; usage figures are those the daemon last read.

```json
{
  "version": "0.1.0",
  "donor": "ada",
  "agent": "claude",
  "agents": [
    {
      "name": "claude", "kind": "claude", "model": "opus",
      "headroom": { "state": "giving", "reason": "…", "as_of": "…", "windows": [] },
      "gate": { "ok": true, "reason": "…", "as_of": "…" },
      "unit": { "agent": "claude", "repo": "owner/name", "kind": "fix", "number": 7, "title": "…", "phase": "…", "started": "…" },
      "next_check_at": null
    }
  ],
  "mode": "queue",
  "paused": null,
  "windows": { "open": true, "spec": ["22:00-07:00"] },
  "budget": { "day": { "used": 1, "max": 3 }, "week": { "used": 4, "max": 12 } },
  "headroom": {
    "state": "giving",
    "reason": "seven_day: 31% used, 69% elapsed",
    "as_of": "2026-12-05T18:20:00Z",
    "windows": [
      { "name": "seven_day", "utilization": 0.31, "elapsed": 0.69, "resets_at": "2026-12-07T23:00:00Z" },
      { "name": "five_hour", "utilization": 0.12, "elapsed": null, "resets_at": "2026-12-05T21:30:00Z" }
    ]
  },
  "gate": { "ok": true, "reason": "1/3 units today, 4/12 this week", "as_of": "2026-12-05T18:20:00Z" },
  "unit": {
    "repo": "owner/name", "kind": "fix", "number": 7, "title": "greet prints Helo",
    "phase": "claude is working on it", "started": "2026-12-05T18:21:00Z"
  },
  "outbox": { "pending": 2, "soonest_claim_expiry": "2026-12-06T09:00:00Z" },
  "totals": { "units": 12, "projects": 3, "posted": 7, "agent_seconds": 5400 },
  "next_check_at": "2026-12-05T18:41:00Z"
}
```

| Field | Notes |
| --- | --- |
| `agents` | One element per configured agent, in name order. Each agent is a subscription with usage of its own, runs its own loop, and works at most one unit at a time. `headroom`, `gate`, `unit` and `next_check_at` have the same shapes as the top-level fields |
| `agent`, `headroom`, `gate`, `unit` | The single-agent view, kept for clients written before `agents`: the first agent's kind and usage, a passing gate if any agent has one, and the first unit in progress. A client that knows `agents` should use it |
| `units` | Every unit in progress, one per working agent |
| `mode` | `dry-run`, `queue` or `auto` |
| `paused` | `null`, or `{ "until": <timestamp or null> }`; a null `until` means until resumed |
| `headroom.state` | `giving`, `holding`, `unknown` (usage could not be read) or `off` (not checked) |
| `headroom.windows[].elapsed` | Fraction of the window gone; `null` for windows shorter than a day |
| `gate` | The daemon's last decision on whether to start a unit; `null` before its first check |
| `unit` | The unit in progress, or `null` |
| `next_check_at` | When an idle agent will next look for work; `null` while every agent is working |

### `GET /v1/ledger?limit=<n>`

The most recent agent runs, newest first. `limit` defaults to 50, at most 500.

```json
[ { "ts": "…", "repo": "owner/name", "kind": "fix", "number": 7, "agent": "claude", "outcome": "queued", "duration_s": 133 } ]
```

`outcome` is one of `dry-run`, `queued`, `auto`, `abandoned`, `error`.

### `GET /v1/outbox?state=<pending|all>`

Finished work, oldest first. `state` defaults to `pending`, which includes dry-run entries. Each element is an entry without its `body`.

### `GET /v1/outbox/{id}`

One entry in full. `id` may be any unambiguous part of an entry id.

```json
{
  "id": "greeter-fix-7-l2dw",
  "created": "…",
  "state": "pending",
  "repo": "owner/name",
  "kind": "fix",
  "number": 7,
  "item_title": "greet prints Helo",
  "status": "fixed",
  "title": "Fix #7: greet prints Helo",
  "body": "Fixes #7.\n\n…",
  "agent": "claude",
  "donor": "ada",
  "label": "clank:fix",
  "branch": "clank/fix-7-20261205-182100",
  "base": "main",
  "draft": true,
  "changes": ["greet.sh +1 -1"],
  "claim_expires": "…",
  "result_ref": null,
  "verified": true,
  "duration_s": 133,
  "patch": "diff --git a/greet.sh b/greet.sh\n…",
  "url": null
}
```

| Field | Notes |
| --- | --- |
| `state` | `dry-run`, `pending`, `submitted` or `discarded` |
| `body` | Exactly what will be posted, as Markdown. For fixes and reviews it ends with the list of check outcomes the agent reported; there is no separate field for them. Written by an agent from untrusted input: render it escaped |
| `verified` | Whether the daemon re-ran the project's checks itself and saw them pass |
| `patch` | The change as a unified diff, for fixes; otherwise `null` |
| `url` | Where the result was posted, once submitted |

### `POST /v1/outbox/{id}/submit`

Post a pending entry. Returns the updated entry. `409` if the entry is not pending or the work is no longer wanted (label removed, item closed, another donor delivered, project at its cap); the message is fit to show a person.

### `POST /v1/outbox/{id}/discard`

Drop a pending or dry-run entry and release its claim. Returns the updated entry. `409` if it was already submitted.

### `POST /v1/pause`

Body `{ "for": "2h" }` (also `90m`, `3d`) or `{}` to pause until resumed. Returns `{ "paused": { "until": … } }`, the same shape as in the status. A unit in progress finishes.

### `POST /v1/resume`

Returns `{ "paused": null }`.

### `POST /v1/wake`

Ask the daemon to look for work now instead of waiting out its poll interval. Returns `202`. The gate still applies.

### `GET /v1/config`

The settings a schedule editor shows.

```json
{
  "path": "/Users/ada/.clankathome/config.toml",
  "mode": "queue",
  "agent": { "name": "claude", "kind": "claude", "model": "opus", "timeout_minutes": 30 },
  "agents": [ { "name": "claude", "kind": "claude", "model": "opus", "timeout_minutes": 30 } ],
  "budget": { "max_units_per_day": 3, "max_units_per_week": 12, "windows": ["22:00-07:00"], "poll_minutes": 20 },
  "headroom": { "enabled": true, "require": false, "reserve": 0.15, "max_short_window": 0.5 },
  "work": { "kinds": ["fix", "triage", "review"] },
  "projects": { "repos": ["owner/name"], "registries": [], "tags": [] },
  "discover": { "enabled": false, "topics": ["clankathome"], "min_stars": 10 },
  "project": { "owner/name": { "kinds": ["triage"], "mode": "auto", "max_units_per_week": 2 } }
}
```

### `PATCH /v1/config`

Change settings. Only these fields may be sent; all are optional:

```json
{
  "mode": "queue",
  "budget": { "max_units_per_day": 3, "max_units_per_week": 12, "windows": ["22:00-07:00"] },
  "headroom": { "reserve": 0.15, "max_short_window": 0.5 },
  "work": { "kinds": ["fix", "triage"] }
}
```

`agents` lists every configured agent and `agent` is the first of them. `model` is the model clank will ask for, after defaults, or `null` when the choice is left to the agent's CLI. Agents cannot be changed through this API, and the daemon reads the list when it starts: adding or removing one needs a restart.

The daemon validates the result as a whole and writes it to `config.toml`, keeping the file's comments and layout. Returns the new `GET /v1/config` body, or `422` with nothing written. The change applies from the daemon's next check.

### `GET /v1/projects`

The donor's projects and the work each offers right now. This calls GitHub and can take several seconds.

```json
[
  {
    "repo": "owner/name",
    "discovered": false,
    "skipped": null,
    "summary": "A tiny greeter",
    "kinds": ["fix", "triage"],
    "items": [
      { "number": 7, "kind": "fix", "title": "greet prints Helo", "available": true, "reason": null }
    ]
  }
]
```

`skipped` is `null` or the reason the project gets no work (no manifest, archived, and so on).

### `GET /v1/events`

A `text/event-stream` of what the daemon is doing. The connection stays open. Each event has an `id` (increasing), an `event` name and a JSON `data` line. A comment line (`: keepalive`) is sent every 15 seconds.

On connect, the daemon replays up to the last 50 events, so a client that reconnects sees recent history. `Last-Event-ID` is honoured: only later events are replayed.

Event ids start again from 1 when the daemon restarts. A client must forget its last id when the `pid` or `started` in `daemon.json` changes.

| `event` | `data` | When |
| --- | --- | --- |
| `gate` | `{ "ok", "reason" }` | The daemon decided whether to start a unit |
| `unit.started` | `{ "repo", "kind", "number", "title", "mode" }` | Work began on an item |
| `unit.phase` | `{ "repo", "kind", "number", "phase" }` | The unit moved to a new phase |
| `unit.finished` | `{ "repo", "kind", "number", "outcome", "entry_id", "reason" }` | `outcome` is `dry-run`, `queued`, `submitted`, `abandoned`, `lost-claim` or `error` |
| `outbox.changed` | `{ "id", "state" }` | An entry was created, submitted or discarded |
| `config.changed` | `{}` | Settings were changed through this API |
| `paused` | `{ "until" }` | |
| `resumed` | `{}` | |
| `idle` | `{ "reason", "next_check_at" }` | Nothing to do; the daemon is waiting |
| `notice` | `{ "level", "message" }` | Something a person should see; `level` is `info` or `warning` |

Every `data` object also carries `ts`. The `gate`, `idle` and `unit.*` events carry `agent`, the name of the agent they are about.

## Compatibility

Within version 1, fields and event types may be added. Clients must ignore what they do not recognise. Removing or changing the meaning of anything here requires `/v2`.
