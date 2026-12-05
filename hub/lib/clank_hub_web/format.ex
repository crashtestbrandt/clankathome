defmodule ClankHubWeb.Format do
  @moduledoc """
  Turns the daemon's values into words: relative times, durations,
  percentages, window names, and one line of text per event.

  Everything returns plain strings, which templates escape. Nothing here
  produces HTML.
  """

  @doc "Parses an RFC 3339 timestamp, or returns nil."
  @spec parse_time(term()) :: DateTime.t() | nil
  def parse_time(text) when is_binary(text) do
    case DateTime.from_iso8601(text) do
      {:ok, time, _offset} -> time
      _ -> nil
    end
  end

  def parse_time(_), do: nil

  @doc "Seconds from `now` until `timestamp`; negative if past; nil if unknown."
  @spec seconds_until(term(), DateTime.t()) :: integer() | nil
  def seconds_until(timestamp, now) do
    case parse_time(timestamp) do
      nil -> nil
      time -> DateTime.diff(time, now, :second)
    end
  end

  @doc ~S|"in 4h 10m", "3m ago", "now", or an em dash when there is no time.|
  @spec relative(term(), DateTime.t()) :: String.t()
  def relative(timestamp, now) do
    case seconds_until(timestamp, now) do
      nil -> "—"
      s when s > 30 -> "in " <> span(s)
      s when s < -30 -> span(-s) <> " ago"
      _ -> "now"
    end
  end

  @doc "A UTC timestamp for a title attribute."
  @spec absolute(term()) :: String.t() | nil
  def absolute(timestamp) do
    case parse_time(timestamp) do
      nil -> nil
      time -> Calendar.strftime(time, "%Y-%m-%d %H:%M UTC")
    end
  end

  @doc ~S|Whole seconds as "45s", "2m 13s", "1h 30m" or "2d 4h".|
  @spec duration(term()) :: String.t()
  def duration(seconds) when is_integer(seconds) and seconds >= 0 do
    cond do
      seconds < 60 -> "#{seconds}s"
      seconds < 3600 -> join(div(seconds, 60), "m", rem(seconds, 60), "s")
      true -> span(seconds)
    end
  end

  def duration(_), do: "—"

  # Coarser than duration/1: the two largest units, no seconds.
  defp span(seconds) do
    cond do
      seconds < 60 -> "#{seconds}s"
      seconds < 3600 -> "#{div(seconds, 60)}m"
      seconds < 86_400 -> join(div(seconds, 3600), "h", div(rem(seconds, 3600), 60), "m")
      true -> join(div(seconds, 86_400), "d", div(rem(seconds, 86_400), 3600), "h")
    end
  end

  defp join(a, unit_a, 0, _unit_b), do: "#{a}#{unit_a}"
  defp join(a, unit_a, b, unit_b), do: "#{a}#{unit_a} #{b}#{unit_b}"

  @doc ~S|A fraction as a whole percentage: 0.31 is "31%".|
  @spec percent(term()) :: String.t()
  def percent(fraction) when is_number(fraction), do: "#{round(fraction * 100)}%"
  def percent(_), do: "—"

  @doc "A fraction clamped to 0–100 for a CSS width."
  @spec width(term()) :: float()
  def width(fraction) when is_number(fraction),
    do: Float.round(min(max(fraction * 100.0, 0.0), 100.0), 1)

  def width(_), do: 0.0

  @doc ~S|"seven_day" is "7-day window"; unknown names are shown as given.|
  @spec window_name(term()) :: String.t()
  def window_name(name) when is_binary(name) do
    numbers = %{
      "one" => "1",
      "two" => "2",
      "three" => "3",
      "four" => "4",
      "five" => "5",
      "six" => "6",
      "seven" => "7",
      "eight" => "8",
      "twelve" => "12",
      "thirty" => "30"
    }

    case String.split(name, "_") do
      [count, unit] when is_map_key(numbers, count) and unit in ["hour", "day", "week"] ->
        "#{numbers[count]}-#{unit} window"

      parts ->
        Enum.join(parts, " ")
    end
  end

  def window_name(_), do: "window"

  @doc """
  How usage in a rate-limit window sits against the pace of the window.

  With `elapsed` (the fraction of the window gone), usage under pace is
  leftover. `:success` when utilization is 10 points or more under elapsed,
  `:warning` within 10 points, `:error` over. Without `elapsed` (windows
  shorter than a day) there is no pace and the tone is `:neutral`.
  """
  @spec pace(term(), term()) :: {:success | :warning | :error | :neutral, String.t()}
  def pace(utilization, elapsed) when is_number(utilization) and is_number(elapsed) do
    cond do
      utilization > elapsed -> {:error, "over pace"}
      utilization > elapsed - 0.10 -> {:warning, "close to pace"}
      true -> {:success, "under pace"}
    end
  end

  def pace(_utilization, _elapsed), do: {:neutral, "no pace for short windows"}

  @doc "http and https URLs only; anything else is nil and is not linked."
  @spec safe_url(term()) :: String.t() | nil
  def safe_url(url) when is_binary(url) do
    case URI.new(url) do
      {:ok, %URI{scheme: scheme, host: host}}
      when scheme in ["http", "https"] and is_binary(host) ->
        url

      _ ->
        nil
    end
  end

  def safe_url(_), do: nil

  @doc ~S|"owner/name#7" for anything carrying `repo` and `number`.|
  @spec ref(map()) :: String.t()
  def ref(%{"repo" => repo, "number" => number}) when is_binary(repo), do: "#{repo}##{number}"
  def ref(%{"repo" => repo}) when is_binary(repo), do: repo
  def ref(_), do: "—"

  @doc """
  One line for the activity feed: `%{tone, kind, text}`, or nil for an event
  type the hub does not know (the contract lets the daemon add types).
  """
  @spec event_line(map()) :: %{tone: atom(), kind: String.t() | nil, text: String.t()} | nil
  def event_line(%{type: type, data: data}) when is_map(data) do
    case type do
      "gate" ->
        if data["ok"],
          do: line(:success, nil, "Clear to start work: #{text(data["reason"])}"),
          else: line(:warning, nil, "Holding: #{text(data["reason"])}")

      "unit.started" ->
        line(:accent, data["kind"], "Started #{ref(data)}: #{text(data["title"])}")

      "unit.phase" ->
        line(:neutral, data["kind"], "#{ref(data)}: #{text(data["phase"])}")

      "unit.finished" ->
        reason = if data["reason"] in [nil, ""], do: "", else: " (#{text(data["reason"])})"
        outcome = text(data["outcome"])

        tone =
          case outcome do
            o when o in ["queued", "submitted", "dry-run"] -> :success
            o when o in ["abandoned", "lost-claim"] -> :warning
            "error" -> :error
            _ -> :neutral
          end

        line(tone, data["kind"], "Finished #{ref(data)}: #{outcome}#{reason}")

      "outbox.changed" ->
        line(:neutral, nil, "Outbox entry #{text(data["id"])} is now #{text(data["state"])}")

      "config.changed" ->
        line(:neutral, nil, "Settings changed")

      "paused" ->
        case data["until"] do
          nil -> line(:warning, nil, "Paused until resumed")
          until -> line(:warning, nil, "Paused until #{absolute(until) || text(until)}")
        end

      "resumed" ->
        line(:success, nil, "Resumed")

      "idle" ->
        line(:neutral, nil, "Idle: #{text(data["reason"])}")

      "notice" ->
        tone = if data["level"] == "warning", do: :warning, else: :info
        line(tone, nil, text(data["message"]))

      _unknown ->
        nil
    end
  end

  def event_line(_), do: nil

  defp line(tone, kind, text),
    do: %{tone: tone, kind: (is_binary(kind) && kind) || nil, text: text}

  # Event text is untrusted and may be any JSON type; show it as a short string.
  defp text(value) when is_binary(value), do: String.slice(value, 0, 300)
  defp text(nil), do: ""
  defp text(value) when is_number(value) or is_boolean(value), do: to_string(value)
  defp text(_), do: ""
end
