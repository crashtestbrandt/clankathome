defmodule ClankHubWeb.ScheduleLiveTest do
  use ClankHubWeb.ConnCase, async: false

  import Phoenix.LiveViewTest

  defp params(overrides) do
    Map.merge(
      %{
        "mode" => "queue",
        "max_units_per_day" => "3",
        "max_units_per_week" => "12",
        "windows" => ["22:00-07:00"],
        "reserve" => "15",
        "max_short_window" => "50"
      },
      overrides
    )
  end

  test "shows the editable settings and the rest read-only", %{authed: conn} do
    {:ok, view, _html} = live(conn, ~p"/schedule")

    assert has_element?(view, "#mode-queue[checked]")
    assert has_element?(view, ~s(#max_units_per_day[value="3"]))
    assert has_element?(view, ~s(#max_units_per_week[value="12"]))
    assert has_element?(view, ~s(#window-0[value="22:00-07:00"]))
    assert has_element?(view, ~s(#reserve[value="15"]))
    assert has_element?(view, ~s(#max_short_window[value="50"]))

    assert has_element?(view, "#config-path", "/Users/ada/.clankathome/config.toml")
    assert has_element?(view, "#config-repos", "owner/name")
    assert has_element?(view, "#config-overrides", "2 a week")
  end

  test "windows can be added and removed", %{authed: conn} do
    {:ok, view, _html} = live(conn, ~p"/schedule")

    view |> element("#add-window") |> render_click()
    assert has_element?(view, "#window-1")

    view |> element("#remove-window-0") |> render_click()
    view |> element("#remove-window-0") |> render_click()
    assert has_element?(view, "#windows-empty")
  end

  test "saving sends the change and shows the result", %{authed: conn} do
    {:ok, view, _html} = live(conn, ~p"/schedule")

    view
    |> form("#schedule-form")
    |> render_submit(%{
      "schedule" =>
        params(%{
          "mode" => "auto",
          "max_units_per_day" => "5",
          "windows" => ["sat,sun 00:00-24:00"]
        })
    })

    assert has_element?(view, "#saved")
    assert has_element?(view, "#mode-auto[checked]")

    assert {:ok, config} = Fake.config()
    assert config["mode"] == "auto"
    assert config["budget"]["max_units_per_day"] == 5
    assert config["budget"]["windows"] == ["sat,sun 00:00-24:00"]
    # Untouched fields were left as they were.
    assert config["headroom"]["reserve"] == 0.15
    assert config["budget"]["poll_minutes"] == 20
  end

  test "a 422 from the daemon is shown and nothing is marked saved", %{authed: conn} do
    Fake.fail(:patch_config, %Error{
      status: 422,
      code: "invalid",
      message: "budget.windows[0]: `25:00-07:00` is not a time window"
    })

    {:ok, view, _html} = live(conn, ~p"/schedule")

    view
    |> form("#schedule-form")
    |> render_submit(%{"schedule" => params(%{"windows" => ["25:00-07:00"]})})

    assert has_element?(
             view,
             "#save-error",
             "budget.windows[0]: `25:00-07:00` is not a time window"
           )

    refute has_element?(view, "#saved")
    # What was typed is still in the form.
    assert has_element?(view, ~s(#window-0[value="25:00-07:00"]))
  end

  test "input of the wrong shape is caught before the daemon is asked", %{authed: conn} do
    {:ok, view, _html} = live(conn, ~p"/schedule")

    view
    |> form("#schedule-form")
    |> render_submit(%{"schedule" => params(%{"reserve" => "150"})})

    assert has_element?(view, "#error-reserve")
    assert {:ok, %{"headroom" => %{"reserve" => 0.15}}} = Fake.config()
  end

  test "a change made elsewhere reloads an untouched form", %{authed: conn} do
    {:ok, view, _html} = live(conn, ~p"/schedule")
    {:ok, _} = Fake.patch_config(%{"budget" => %{"max_units_per_day" => 9}})
    assert has_element?(view, ~s(#max_units_per_day[value="9"]))
  end

  test "a change made elsewhere does not overwrite unsaved edits", %{authed: conn} do
    {:ok, view, _html} = live(conn, ~p"/schedule")

    view
    |> form("#schedule-form")
    |> render_change(%{"schedule" => params(%{"max_units_per_week" => "30"})})

    {:ok, _} = Fake.patch_config(%{"budget" => %{"max_units_per_day" => 9}})

    assert has_element?(view, "#stale")
    assert has_element?(view, ~s(#max_units_per_week[value="30"]))
  end
end
