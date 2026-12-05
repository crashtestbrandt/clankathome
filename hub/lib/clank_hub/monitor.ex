defmodule ClankHub.Monitor do
  @moduledoc """
  What the daemon is doing now: status, the ledger, the event feed, and the
  three controls a donor has over the loop (pause, resume, look for work).
  """

  alias ClankHub.{Daemon, Events}

  @pause_choices [{"1h", "1 hour"}, {"2h", "2 hours"}, {nil, "Until resumed"}]

  @doc "`GET /v1/status`."
  def status, do: Daemon.status()

  @doc "The most recent agent runs, newest first."
  def ledger(limit \\ 10), do: Daemon.ledger(limit)

  @doc "The pause lengths the interface offers, as `{value, label}`."
  def pause_choices, do: @pause_choices

  @doc "Pauses for one of `pause_choices/0`; anything else pauses until resumed."
  def pause(duration) do
    if Enum.any?(@pause_choices, fn {value, _label} -> value == duration end) do
      Daemon.pause(duration)
    else
      Daemon.pause(nil)
    end
  end

  def resume, do: Daemon.resume()

  @doc "`POST /v1/wake`: look for work now. The gate still applies."
  def wake, do: Daemon.wake()

  @doc "Subscribes the caller to daemon events. See `ClankHub.Events`."
  def subscribe, do: Events.subscribe()

  @doc "Recent events, newest first."
  def recent_events, do: Events.recent()
end
