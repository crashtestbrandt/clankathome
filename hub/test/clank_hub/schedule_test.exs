defmodule ClankHub.ScheduleTest do
  use ExUnit.Case, async: true

  alias ClankHub.Schedule

  @config Jason.decode!(ClankHub.Contract.config())

  test "form values from the contract's config" do
    assert Schedule.form_values(@config) == %{
             "mode" => "queue",
             "max_units_per_day" => "3",
             "max_units_per_week" => "12",
             "windows" => ["22:00-07:00"],
             "reserve" => "15",
             "max_short_window" => "50"
           }
  end

  test "an untouched form is an empty patch" do
    assert Schedule.changes(@config, Schedule.form_values(@config)) == {:ok, %{}}
  end

  test "only changed fields are sent, in the contract's shape" do
    values =
      @config
      |> Schedule.form_values()
      |> Map.merge(%{"mode" => "auto", "max_units_per_week" => "20", "reserve" => "22.5"})

    assert Schedule.changes(@config, values) ==
             {:ok,
              %{
                "mode" => "auto",
                "budget" => %{"max_units_per_week" => 20},
                "headroom" => %{"reserve" => 0.225}
              }}
  end

  test "windows are trimmed, blanks dropped, and sent whole" do
    values =
      Map.put(Schedule.form_values(@config), "windows", [
        " 22:00-07:00 ",
        "",
        "sat,sun 00:00-24:00"
      ])

    assert Schedule.changes(@config, values) ==
             {:ok, %{"budget" => %{"windows" => ["22:00-07:00", "sat,sun 00:00-24:00"]}}}
  end

  test "removing every window sends an empty list" do
    values = Map.put(Schedule.form_values(@config), "windows", [])
    assert Schedule.changes(@config, values) == {:ok, %{"budget" => %{"windows" => []}}}
  end

  test "input of the wrong shape is refused before the daemon is asked" do
    values =
      Map.merge(Schedule.form_values(@config), %{
        "max_units_per_day" => "lots",
        "max_short_window" => "150",
        "mode" => "yolo"
      })

    assert {:error, errors} = Schedule.changes(@config, values)
    assert Map.keys(errors) == ["max_short_window", "max_units_per_day", "mode"]
  end
end
