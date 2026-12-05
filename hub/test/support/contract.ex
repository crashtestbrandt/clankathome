defmodule ClankHub.Contract do
  @moduledoc """
  The example payloads from `contracts/local-api.md`, copied verbatim as JSON
  text, so the client is tested against what the contract shows.
  """

  def status do
    ~S"""
    {
      "version": "0.1.0",
      "donor": "ada",
      "agent": "claude",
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
    """
  end

  def ledger do
    ~S"""
    [ { "ts": "…", "repo": "owner/name", "kind": "fix", "number": 7, "agent": "claude", "outcome": "queued", "duration_s": 133 } ]
    """
  end

  def entry do
    ~S"""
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
      "duration_s": 133,
      "patch": "diff --git a/greet.sh b/greet.sh\n…",
      "url": null
    }
    """
  end

  def config do
    ~S"""
    {
      "path": "/Users/ada/.clankathome/config.toml",
      "mode": "queue",
      "agent": { "kind": "claude", "model": null, "timeout_minutes": 30 },
      "budget": { "max_units_per_day": 3, "max_units_per_week": 12, "windows": ["22:00-07:00"], "poll_minutes": 20 },
      "headroom": { "enabled": true, "require": false, "reserve": 0.15, "max_short_window": 0.5 },
      "work": { "kinds": ["fix", "triage", "review"] },
      "projects": { "repos": ["owner/name"], "registries": [], "tags": [] },
      "discover": { "enabled": false, "topics": ["clankathome"], "min_stars": 10 },
      "project": { "owner/name": { "kinds": ["triage"], "mode": "auto", "max_units_per_week": 2 } }
    }
    """
  end

  def projects do
    ~S"""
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
    """
  end

  def error do
    ~S"""
    { "error": { "code": "not_found", "message": "no outbox entry matches `abc`" } }
    """
  end
end
