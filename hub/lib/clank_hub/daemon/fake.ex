defmodule ClankHub.Daemon.Fake do
  @moduledoc """
  An in-memory `ClankHub.Daemon` holding the contract's example payloads. Used
  by the tests, and by `CLANK_HUB_FAKE=1` to look at the interface without a
  daemon.

  It behaves like the daemon where the interface depends on it: submitting
  and discarding change an entry's state, pausing changes `paused`, a config
  patch is merged, and each of those publishes the matching event.

  Tests steer it with `put/2`, `update/2`, `fail/2`, `set_running/1` and
  `reset/0`.
  """

  use Agent

  @behaviour ClankHub.Daemon

  alias ClankHub.Daemon.Error
  alias ClankHub.Events

  def start_link(opts \\ []) do
    Agent.start_link(fn -> initial(opts) end, name: __MODULE__)
  end

  # ── Test controls ────────────────────────────────────────────────────

  @doc "Back to the example data, running, with no forced failures."
  def reset, do: Agent.update(__MODULE__, fn state -> initial(delay: state.delay) end)

  @doc "Replaces one of `:status`, `:ledger`, `:entries`, `:config`, `:projects`."
  def put(key, value) when key in [:status, :ledger, :entries, :config, :projects],
    do: Agent.update(__MODULE__, &Map.put(&1, key, value))

  def update(key, fun) when key in [:status, :ledger, :entries, :config, :projects],
    do: Agent.update(__MODULE__, &Map.update!(&1, key, fun))

  @doc "Makes `op` (a callback name) answer with `error` until `reset/0`."
  def fail(op, %Error{} = error), do: Agent.update(__MODULE__, &put_in(&1.failures[op], error))

  @doc "When false, every call answers `{:error, :not_running}`."
  def set_running(running?) when is_boolean(running?),
    do: Agent.update(__MODULE__, &%{&1 | running: running?})

  # ── ClankHub.Daemon ──────────────────────────────────────────────────

  @impl true
  def status do
    read(:status, fn state ->
      pending = Enum.filter(state.entries, &(&1["state"] in ["pending", "dry-run"]))

      soonest =
        pending
        |> Enum.map(& &1["claim_expires"])
        |> Enum.reject(&is_nil/1)
        |> Enum.min(fn -> nil end)

      Map.put(state.status, "outbox", %{
        "pending" => length(pending),
        "soonest_claim_expiry" => soonest
      })
    end)
  end

  @impl true
  def ledger(limit), do: read(:ledger, &Enum.take(&1.ledger, limit))

  @impl true
  def outbox(filter) do
    read(:outbox, fn state ->
      state.entries
      |> Enum.filter(&(filter == "all" or &1["state"] in ["pending", "dry-run"]))
      |> Enum.map(&Map.delete(&1, "body"))
    end)
  end

  @impl true
  def outbox_entry(id) do
    with {:ok, state} <- guard(:outbox_entry), do: find(state, id)
  end

  @impl true
  def submit(id) do
    transition(:submit, id, fn
      %{"state" => "pending"} = entry ->
        {:ok,
         Map.merge(entry, %{
           "state" => "submitted",
           "url" => "https://github.com/#{entry["repo"]}/pull/#{entry["number"] + 1}"
         })}

      %{"state" => state} ->
        {:error, conflict("this entry is #{state}, not pending")}
    end)
  end

  @impl true
  def discard(id) do
    transition(:discard, id, fn
      %{"state" => state} = entry when state in ["pending", "dry-run"] ->
        {:ok, Map.put(entry, "state", "discarded")}

      %{"state" => state} ->
        {:error, conflict("this entry was already #{state}")}
    end)
  end

  @impl true
  def pause(duration) do
    with {:ok, _state} <- guard(:pause) do
      paused = %{"until" => duration && until(duration)}
      update(:status, &Map.put(&1, "paused", paused))
      Events.publish("paused", event(%{"until" => paused["until"]}))
      {:ok, paused}
    end
  end

  @impl true
  def resume do
    with {:ok, _state} <- guard(:resume) do
      update(:status, &Map.put(&1, "paused", nil))
      Events.publish("resumed", event(%{}))
      {:ok, %{"paused" => nil}}
    end
  end

  @impl true
  def wake do
    with {:ok, _state} <- guard(:wake) do
      Events.publish(
        "idle",
        event(%{"reason" => "nothing to do", "next_check_at" => from_now(1200)})
      )

      {:ok, %{}}
    end
  end

  @impl true
  def config, do: read(:config, & &1.config)

  @impl true
  def patch_config(changes) do
    with {:ok, state} <- guard(:patch_config) do
      config = deep_merge(state.config, stringify(changes))
      put(:config, config)

      update(:status, fn status ->
        status
        |> Map.put("mode", config["mode"])
        |> put_in(["windows", "spec"], config["budget"]["windows"])
        |> put_in(["budget", "day", "max"], config["budget"]["max_units_per_day"])
        |> put_in(["budget", "week", "max"], config["budget"]["max_units_per_week"])
      end)

      Events.publish("config.changed", event(%{}))
      {:ok, config}
    end
  end

  @impl true
  def projects do
    with {:ok, state} <- guard(:projects) do
      if state.delay > 0, do: Process.sleep(state.delay)
      {:ok, state.projects}
    end
  end

  # ── Internals ────────────────────────────────────────────────────────

  defp guard(op) do
    state = Agent.get(__MODULE__, & &1)

    cond do
      not state.running -> {:error, :not_running}
      error = state.failures[op] -> {:error, error}
      true -> {:ok, state}
    end
  end

  defp read(op, fun) do
    with {:ok, state} <- guard(op), do: {:ok, fun.(state)}
  end

  # Like the daemon, any unambiguous part of an id finds the entry.
  defp find(state, id) do
    case Enum.filter(state.entries, &String.contains?(&1["id"], id)) do
      [entry] ->
        {:ok, entry}

      _ ->
        {:error,
         %Error{status: 404, code: "not_found", message: "no outbox entry matches `#{id}`"}}
    end
  end

  defp transition(op, id, fun) do
    with {:ok, state} <- guard(op),
         {:ok, entry} <- find(state, id),
         {:ok, updated} <- fun.(entry) do
      update(:entries, fn entries ->
        Enum.map(entries, &if(&1["id"] == updated["id"], do: updated, else: &1))
      end)

      Events.publish(
        "outbox.changed",
        event(%{"id" => updated["id"], "state" => updated["state"]})
      )

      {:ok, updated}
    end
  end

  defp conflict(message), do: %Error{status: 409, code: "conflict", message: message}

  defp event(data), do: Map.put(data, "ts", from_now(0))

  defp until(duration) do
    case Integer.parse(duration) do
      {n, "m"} -> from_now(n * 60)
      {n, "h"} -> from_now(n * 3600)
      {n, "d"} -> from_now(n * 86_400)
      _ -> from_now(3600)
    end
  end

  defp from_now(seconds) do
    DateTime.utc_now()
    |> DateTime.add(seconds, :second)
    |> DateTime.truncate(:second)
    |> DateTime.to_iso8601()
  end

  defp deep_merge(left, right) do
    Map.merge(left, right, fn
      _key, %{} = l, %{} = r -> deep_merge(l, r)
      _key, _l, r -> r
    end)
  end

  defp stringify(%{} = map), do: Map.new(map, fn {k, v} -> {to_string(k), stringify(v)} end)
  defp stringify(other), do: other

  defp initial(opts) do
    %{
      running: true,
      failures: %{},
      delay: Keyword.get(opts, :delay, 0),
      status: example_status(),
      ledger: example_ledger(),
      entries: example_entries(),
      config: example_config(),
      projects: example_projects()
    }
  end

  # CLANK_HUB_FAKE=team shows two agents, one working and one idle.
  defp example_status do
    status = single_agent_status()

    if System.get_env("CLANK_HUB_FAKE") == "team" do
      claude =
        status
        |> Map.take(["headroom", "gate", "next_check_at"])
        |> Map.merge(%{
          "name" => "claude",
          "kind" => "claude",
          "model" => "opus",
          "unit" => Map.put(status["unit"], "agent", "claude")
        })

      codex = %{
        "name" => "codex",
        "kind" => "codex",
        "model" => "gpt-6.2-sol",
        "unit" => nil,
        "next_check_at" => from_now(900),
        "gate" => %{
          "ok" => false,
          "reason" => "primary (168h): 71% used, 69% elapsed",
          "as_of" => from_now(-120)
        },
        "headroom" => %{
          "state" => "holding",
          "reason" => "primary (168h): 71% used with 69% of the window elapsed",
          "as_of" => from_now(-120),
          "windows" => [
            %{
              "name" => "primary (168h)",
              "utilization" => 0.71,
              "elapsed" => 0.69,
              "resets_at" => from_now(2 * 86_400)
            }
          ]
        }
      }

      Map.merge(status, %{"agents" => [claude, codex], "units" => [claude["unit"]]})
    else
      status
    end
  end

  defp single_agent_status do
    %{
      "version" => "0.1.0",
      "donor" => "ada",
      "agent" => "claude",
      "mode" => "queue",
      "paused" => nil,
      "windows" => %{"open" => true, "spec" => ["22:00-07:00"]},
      "budget" => %{
        "day" => %{"used" => 1, "max" => 3},
        "week" => %{"used" => 4, "max" => 12}
      },
      "headroom" => %{
        "state" => "giving",
        "reason" => "seven_day: 31% used, 69% elapsed",
        "as_of" => from_now(-60),
        "windows" => [
          %{
            "name" => "seven_day",
            "utilization" => 0.31,
            "elapsed" => 0.69,
            "resets_at" => from_now(2 * 86_400)
          },
          %{
            "name" => "five_hour",
            "utilization" => 0.12,
            "elapsed" => nil,
            "resets_at" => from_now(3 * 3600)
          }
        ]
      },
      "gate" => %{
        "ok" => true,
        "reason" => "1/3 units today, 4/12 this week",
        "as_of" => from_now(-60)
      },
      "unit" => %{
        "repo" => "owner/name",
        "kind" => "fix",
        "number" => 7,
        "title" => "greet prints Helo",
        "phase" => "claude is working on it",
        "started" => from_now(-45)
      },
      "outbox" => %{"pending" => 0, "soonest_claim_expiry" => nil},
      "totals" => %{"units" => 12, "projects" => 3, "posted" => 7, "agent_seconds" => 5400},
      "next_check_at" => nil
    }
  end

  defp example_ledger do
    [
      %{
        "repo" => "owner/name",
        "kind" => "fix",
        "number" => 7,
        "outcome" => "queued",
        "duration_s" => 133
      },
      %{
        "repo" => "owner/name",
        "kind" => "triage",
        "number" => 12,
        "outcome" => "queued",
        "duration_s" => 201
      },
      %{
        "repo" => "octo/tools",
        "kind" => "review",
        "number" => 31,
        "outcome" => "auto",
        "duration_s" => 96
      },
      %{
        "repo" => "octo/tools",
        "kind" => "fix",
        "number" => 28,
        "outcome" => "abandoned",
        "duration_s" => 412
      },
      %{
        "repo" => "owner/name",
        "kind" => "triage",
        "number" => 5,
        "outcome" => "dry-run",
        "duration_s" => 64
      }
    ]
    |> Enum.with_index()
    |> Enum.map(fn {row, i} ->
      Map.merge(row, %{"ts" => from_now(-(i + 1) * 5400), "agent" => "claude"})
    end)
  end

  defp example_entries do
    [
      %{
        "id" => "greeter-fix-7-l2dw",
        "created" => from_now(-3600),
        "state" => "pending",
        "repo" => "owner/name",
        "kind" => "fix",
        "number" => 7,
        "item_title" => "greet prints Helo",
        "status" => "fixed",
        "title" => "Fix #7: greet prints Helo",
        "body" =>
          "Fixes #7.\n\n`greet.sh` printed `Helo` because of a typo in the format string.\n\n" <>
            "## Checks\n\n- `sh test.sh`: passed\n\n" <>
            "Donated by @ada with [clank@home](https://github.com/crashtestbrandt/clankathome).",
        "agent" => "claude",
        "donor" => "ada",
        "label" => "clank:fix",
        "branch" => "clank/fix-7-20261205-182100",
        "base" => "main",
        "draft" => true,
        "changes" => ["greet.sh +1 -1"],
        "claim_expires" => from_now(4 * 3600),
        "result_ref" => nil,
        "verified" => true,
        "duration_s" => 133,
        "patch" =>
          "diff --git a/greet.sh b/greet.sh\nindex 3b18e51..0a0b1c2 100755\n--- a/greet.sh\n+++ b/greet.sh\n" <>
            "@@ -1,3 +1,3 @@\n #!/bin/sh\n-printf 'Helo, %s\\n' \"$1\"\n+printf 'Hello, %s\\n' \"$1\"\n exit 0\n",
        "url" => nil
      },
      %{
        "id" => "greeter-triage-12-9xqa",
        "created" => from_now(-1800),
        "state" => "pending",
        "repo" => "owner/name",
        "kind" => "triage",
        "number" => 12,
        "item_title" => "Crash when the name is empty",
        "status" => "reproduced",
        "title" => "Triage of #12: Crash when the name is empty",
        "body" =>
          "Reproduced on `main`.\n\n1. Run `./greet.sh ''`\n2. The script exits 1 with `name required`\n\n" <>
            "The check on line 4 treats an empty string as missing.",
        "agent" => "claude",
        "donor" => "ada",
        "label" => "clank:triage",
        "branch" => nil,
        "base" => nil,
        "draft" => false,
        "changes" => [],
        "claim_expires" => from_now(20 * 3600),
        "result_ref" => nil,
        "duration_s" => 201,
        "patch" => nil,
        "url" => nil
      }
    ]
  end

  defp example_config do
    %{
      "path" => "/Users/ada/.clankathome/config.toml",
      "mode" => "queue",
      "agent" => %{"kind" => "claude", "model" => nil, "timeout_minutes" => 30},
      "budget" => %{
        "max_units_per_day" => 3,
        "max_units_per_week" => 12,
        "windows" => ["22:00-07:00"],
        "poll_minutes" => 20
      },
      "headroom" => %{
        "enabled" => true,
        "require" => false,
        "reserve" => 0.15,
        "max_short_window" => 0.5
      },
      "work" => %{"kinds" => ["fix", "triage", "review"]},
      "projects" => %{"repos" => ["owner/name"], "registries" => [], "tags" => []},
      "discover" => %{"enabled" => false, "topics" => ["clankathome"], "min_stars" => 10},
      "project" => %{
        "owner/name" => %{"kinds" => ["triage"], "mode" => "auto", "max_units_per_week" => 2}
      }
    }
  end

  defp example_projects do
    [
      %{
        "repo" => "owner/name",
        "discovered" => false,
        "skipped" => nil,
        "summary" => "A tiny greeter",
        "kinds" => ["fix", "triage"],
        "items" => [
          %{
            "number" => 7,
            "kind" => "fix",
            "title" => "greet prints Helo",
            "available" => true,
            "reason" => nil
          },
          %{
            "number" => 12,
            "kind" => "triage",
            "title" => "Crash when the name is empty",
            "available" => false,
            "reason" => "claimed by another donor"
          }
        ]
      },
      %{
        "repo" => "octo/archive",
        "discovered" => true,
        "skipped" => "archived",
        "summary" => nil,
        "kinds" => [],
        "items" => []
      }
    ]
  end
end
