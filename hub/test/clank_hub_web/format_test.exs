defmodule ClankHubWeb.FormatTest do
  use ExUnit.Case, async: true

  alias ClankHubWeb.Format

  @now ~U[2026-12-05 18:00:00Z]

  test "relative times" do
    assert Format.relative("2026-12-05T22:10:00Z", @now) == "in 4h 10m"
    assert Format.relative("2026-12-05T17:57:00Z", @now) == "3m ago"
    assert Format.relative("2026-12-07T23:00:00Z", @now) == "in 2d 5h"
    assert Format.relative("2026-12-05T18:00:10Z", @now) == "now"
    assert Format.relative("…", @now) == "—"
    assert Format.relative(nil, @now) == "—"
  end

  test "durations" do
    assert Format.duration(45) == "45s"
    assert Format.duration(133) == "2m 13s"
    assert Format.duration(5400) == "1h 30m"
    assert Format.duration(nil) == "—"
  end

  test "window names" do
    assert Format.window_name("seven_day") == "7-day window"
    assert Format.window_name("five_hour") == "5-hour window"
    assert Format.window_name("opus_weekly") == "opus weekly"
  end

  test "pace: success comfortably under elapsed, warning when close, error when over" do
    assert {:success, _} = Format.pace(0.31, 0.69)
    assert {:warning, _} = Format.pace(0.62, 0.69)
    assert {:error, _} = Format.pace(0.80, 0.69)
    assert {:neutral, _} = Format.pace(0.12, nil)
  end

  test "widths are clamped" do
    assert Format.width(0.31) == 31.0
    assert Format.width(1.4) == 100.0
    assert Format.width(-1) == 0.0
    assert Format.width("x") == 0.0
  end

  test "only http and https urls are linkable" do
    assert Format.safe_url("https://github.com/owner/name/pull/8") ==
             "https://github.com/owner/name/pull/8"

    assert Format.safe_url("javascript:alert(1)") == nil
    assert Format.safe_url(nil) == nil
  end

  test "known events get a line; unknown event types get none" do
    assert %{tone: :accent, kind: "fix", text: "Started owner/name#7: greet prints Helo"} =
             Format.event_line(%{
               type: "unit.started",
               data: %{
                 "repo" => "owner/name",
                 "kind" => "fix",
                 "number" => 7,
                 "title" => "greet prints Helo"
               }
             })

    assert %{tone: :warning, text: "Holding: outside the window"} =
             Format.event_line(%{
               type: "gate",
               data: %{"ok" => false, "reason" => "outside the window"}
             })

    assert Format.event_line(%{type: "something.new", data: %{"a" => 1}}) == nil
  end

  test "event fields of the wrong type do not crash" do
    assert %{text: "Idle: "} =
             Format.event_line(%{type: "idle", data: %{"reason" => %{"nested" => true}}})

    assert %{text: _} = Format.event_line(%{type: "unit.finished", data: %{}})
  end
end
