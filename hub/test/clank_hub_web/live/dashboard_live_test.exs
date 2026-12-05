defmodule ClankHubWeb.DashboardLiveTest do
  use ClankHubWeb.ConnCase, async: false

  import Phoenix.LiveViewTest

  alias ClankHub.Events

  test "renders status from the daemon", %{authed: conn} do
    {:ok, view, _html} = live(conn, ~p"/")

    assert has_element?(view, "#mode", "queue")
    assert has_element?(view, "#gate", "Clear to start")
    assert has_element?(view, "#gate", "1/3 units today, 4/12 this week")
    assert has_element?(view, "#budget-day", "1 / 3")
    assert has_element?(view, "#budget-week", "4 / 12")
    assert has_element?(view, "#unit", "greet prints Helo")
    assert has_element?(view, "#unit-phase", "claude is working on it")
    assert has_element?(view, "#totals", "1h 30m")
    assert has_element?(view, "#ledger", "owner/name#7")
    assert has_element?(view, "#nav-pending", "2")
    assert has_element?(view, "#outbox-callout", "waiting for you")
  end

  test "usage bars carry the pace marker and a tone", %{authed: conn} do
    {:ok, view, _html} = live(conn, ~p"/")

    # 31% used, 69% elapsed: comfortably under pace.
    assert has_element?(view, "#window-seven_day .meter.meter-success")
    assert has_element?(view, ~s(#window-seven_day .meter-fill[style="width: 31.0%"]))
    assert has_element?(view, ~s(#window-seven_day .meter-pace[style="left: 69.0%"]))
    assert has_element?(view, "#window-seven_day [data-pace=success]", "under pace")

    # No elapsed for the short window: no marker.
    assert has_element?(view, "#window-five_hour .meter-fill")
    refute has_element?(view, "#window-five_hour .meter-pace")
  end

  test "usage over pace is an error, close to pace a warning", %{authed: conn} do
    Fake.update(:status, fn status ->
      put_in(status, ["headroom", "windows"], [
        %{"name" => "seven_day", "utilization" => 0.9, "elapsed" => 0.5, "resets_at" => nil},
        %{"name" => "one_day", "utilization" => 0.45, "elapsed" => 0.5, "resets_at" => nil}
      ])
    end)

    {:ok, view, _html} = live(conn, ~p"/")
    assert has_element?(view, "#window-seven_day .meter.meter-error")
    assert has_element?(view, "#window-one_day .meter.meter-warning")
  end

  test "pause, then resume", %{authed: conn} do
    {:ok, view, _html} = live(conn, ~p"/")
    refute has_element?(view, "#paused")

    view |> element("#pause-2h") |> render_click()
    assert has_element?(view, "#paused", "Paused, resumes")
    assert has_element?(view, "#resume")

    view |> element("#resume") |> render_click()
    refute has_element?(view, "#paused")
    assert has_element?(view, "#pause-indefinite")
  end

  test "pausing until resumed", %{authed: conn} do
    {:ok, view, _html} = live(conn, ~p"/")
    view |> element("#pause-indefinite") |> render_click()
    assert has_element?(view, "#paused", "Paused until resumed")
  end

  test "look for work now asks the daemon", %{authed: conn} do
    {:ok, view, _html} = live(conn, ~p"/")
    view |> element("#wake") |> render_click()
    # The fake answers a wake with an idle event, which re-enables the button
    # and lands in the feed.
    assert has_element?(view, "#feed", "Idle: nothing to do")
  end

  test "an action the daemon refuses shows its message", %{authed: conn} do
    Fake.fail(:wake, %Error{status: 409, code: "conflict", message: "a unit is already running"})
    {:ok, view, _html} = live(conn, ~p"/")
    view |> element("#wake") |> render_click()
    assert has_element?(view, "#action-error", "a unit is already running")
  end

  test "events update the phase and the feed without a reload", %{authed: conn} do
    {:ok, view, _html} = live(conn, ~p"/")

    Fake.update(:status, &put_in(&1, ["unit", "phase"], "running the checks"))

    Events.publish("unit.phase", %{
      "repo" => "owner/name",
      "kind" => "fix",
      "number" => 7,
      "phase" => "running the checks",
      "ts" => "2026-12-05T18:22:00Z"
    })

    assert has_element?(view, "#unit-phase", "running the checks")
    assert has_element?(view, "#feed", "owner/name#7: running the checks")
  end

  test "an unknown event type is ignored", %{authed: conn} do
    {:ok, view, _html} = live(conn, ~p"/")
    Events.publish("from.the.future", %{"anything" => [1, 2, 3]})
    assert has_element?(view, "#activity-empty")
    assert has_element?(view, "#dashboard")
  end

  test "several agents each show their own unit and usage", %{authed: conn} do
    {:ok, status} = Fake.status()

    busy = %{
      "name" => "claude",
      "kind" => "claude",
      "model" => "opus",
      "headroom" => status["headroom"],
      "gate" => status["gate"],
      "unit" => status["unit"],
      "next_check_at" => nil
    }

    idle = %{
      "name" => "codex",
      "kind" => "codex",
      "model" => "gpt-6.2-sol",
      "headroom" => %{
        "state" => "holding",
        "reason" => "71% used with 69% elapsed",
        "windows" => [%{"name" => "seven_day", "utilization" => 0.71, "elapsed" => 0.69}]
      },
      "gate" => nil,
      "unit" => nil,
      "next_check_at" => DateTime.utc_now() |> DateTime.add(600) |> DateTime.to_iso8601()
    }

    Fake.put(:status, Map.put(status, "agents", [busy, idle]))
    {:ok, view, _html} = live(conn, ~p"/")

    assert has_element?(view, "#unit-row-claude", "greet prints Helo")
    assert has_element?(view, "#unit-phase-claude", "claude is working on it")
    refute has_element?(view, "#unit-row-codex")
    assert has_element?(view, "#unit-others", "codex idle")
    assert has_element?(view, "#headroom-claude", "Usage to spare")
    assert has_element?(view, "#headroom-codex", "Holding")
    assert has_element?(view, "#usage-agent-codex", "gpt-6.2-sol")
    # The same window name under two agents is two elements.
    assert has_element?(view, "#window-seven_day-claude")
    assert has_element?(view, "#window-seven_day-codex")
  end

  test "usage that has not been read yet says so", %{authed: conn} do
    {:ok, status} = Fake.status()

    unread = %{"state" => "unknown", "reason" => "not read yet", "as_of" => nil, "windows" => []}
    Fake.put(:status, Map.put(status, "headroom", unread))
    {:ok, view, _html} = live(conn, ~p"/")
    assert has_element?(view, "#headroom", "Usage not read yet")
    refute has_element?(view, "#headroom-reason")

    # A read that failed carries a time and a reason.
    failed = %{unread | "reason" => "the probe timed out", "as_of" => "2026-12-05T18:00:00Z"}
    Fake.put(:status, Map.put(status, "headroom", failed))
    {:ok, view, _html} = live(conn, ~p"/")
    assert has_element?(view, "#headroom", "Usage could not be read")
    assert has_element?(view, "#headroom-reason", "the probe timed out")
  end

  test "unknown and missing status fields do not break the page", %{authed: conn} do
    Fake.put(:status, %{
      "mode" => "queue",
      "a_field_from_the_future" => %{"x" => 1},
      "headroom" => %{"state" => "brand-new-state", "windows" => [%{"name" => "odd"}, "junk"]}
    })

    {:ok, view, _html} = live(conn, ~p"/")
    assert has_element?(view, "#dashboard")
    assert has_element?(view, "#gate", "has not checked yet")
    assert has_element?(view, "#unit-idle")
    assert has_element?(view, "#headroom", "brand-new-state")
  end

  test "event text is escaped", %{authed: conn} do
    {:ok, view, _html} = live(conn, ~p"/")
    Events.publish("notice", %{"level" => "warning", "message" => "<script>alert(1)</script>"})
    html = render(view)
    refute html =~ "<script>alert(1)"
    assert html =~ "&lt;script&gt;alert(1)"
  end

  describe "when the daemon is not running" do
    test "shows the command to start it, then recovers when it appears", %{authed: conn} do
      Fake.set_running(false)
      {:ok, view, _html} = live(conn, ~p"/")

      assert has_element?(view, "#daemon-down", "The daemon is not running")
      assert has_element?(view, "#daemon-down .command", "clank daemon")
      refute has_element?(view, "#dashboard")

      Fake.set_running(true)
      Events.daemon(:down)
      Events.daemon(:up)

      assert has_element?(view, "#dashboard")
      assert has_element?(view, "#ledger", "owner/name#7")
      refute has_element?(view, "#daemon-down")
    end

    test "the slow refresh recovers too, without an event", %{authed: conn} do
      Fake.set_running(false)
      {:ok, view, _html} = live(conn, ~p"/")
      assert has_element?(view, "#daemon-down")

      Fake.set_running(true)
      send(view.pid, :clank_tick)
      assert has_element?(view, "#dashboard")
    end

    test "a daemon that goes away mid-session is noticed", %{authed: conn} do
      {:ok, view, _html} = live(conn, ~p"/")
      Fake.set_running(false)
      Events.daemon(:up)
      Events.daemon(:down)
      assert has_element?(view, "#daemon-down")
    end

    test "an error from the daemon is shown as one", %{authed: conn} do
      Fake.fail(:status, %Error{
        status: 401,
        code: "unauthorized",
        message: "missing or wrong token"
      })

      {:ok, view, _html} = live(conn, ~p"/")
      assert has_element?(view, "#daemon-error", "missing or wrong token")
    end
  end
end
