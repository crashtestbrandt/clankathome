defmodule ClankHub.Schedule do
  @moduledoc """
  The settings a donor edits here: mode, unit budgets, time windows and the
  two headroom limits. Everything else in the config is shown read-only and
  edited in the file.

  The daemon validates and writes `config.toml`; this module only turns the
  form into the smallest `PATCH /v1/config` body that expresses the change.
  """

  alias ClankHub.Daemon

  @modes [
    {"dry-run", "Dry run",
     "Do the work and keep the result here. Nothing can be posted; entries can only be read and discarded."},
    {"queue", "Queue", "Do the work and hold each result in the outbox until you approve it."},
    {"auto", "Auto",
     "Post results as soon as they are ready. Work from discovered projects is still held for review."}
  ]

  @doc "`{value, label, explanation}` for each mode."
  def modes, do: @modes

  @doc "`GET /v1/config`."
  def get, do: Daemon.config()

  @doc "The editable part of a config, as the strings a form holds."
  @spec form_values(map()) :: map()
  def form_values(config) do
    budget = config["budget"] || %{}
    headroom = config["headroom"] || %{}

    %{
      "mode" => to_string(config["mode"] || ""),
      "max_units_per_day" => to_string(budget["max_units_per_day"] || ""),
      "max_units_per_week" => to_string(budget["max_units_per_week"] || ""),
      "windows" => List.wrap(budget["windows"]),
      "reserve" => percent(headroom["reserve"]),
      "max_short_window" => percent(headroom["max_short_window"])
    }
  end

  @doc """
  The PATCH body that turns `config` into what the form holds: only fields
  that differ. Returns `{:error, %{field => message}}` for input that is not
  even the right shape; the daemon judges everything else.
  """
  @spec changes(map(), map()) :: {:ok, map()} | {:error, %{String.t() => String.t()}}
  def changes(config, params) do
    current = form_values(config)

    fields = [
      {"mode", &mode/1, ["mode"]},
      {"max_units_per_day", &count/1, ["budget", "max_units_per_day"]},
      {"max_units_per_week", &count/1, ["budget", "max_units_per_week"]},
      {"windows", &windows/1, ["budget", "windows"]},
      {"reserve", &fraction/1, ["headroom", "reserve"]},
      {"max_short_window", &fraction/1, ["headroom", "max_short_window"]}
    ]

    {patch, errors} =
      Enum.reduce(fields, {%{}, %{}}, fn {field, parse, path}, {patch, errors} ->
        raw = Map.get(params, field, current[field])

        cond do
          normalise(raw) == normalise(current[field]) ->
            {patch, errors}

          true ->
            case parse.(raw) do
              {:ok, value} -> {put_path(patch, path, value), errors}
              {:error, message} -> {patch, Map.put(errors, field, message)}
            end
        end
      end)

    if errors == %{}, do: {:ok, patch}, else: {:error, errors}
  end

  @doc "Sends a non-empty patch. Returns the new config."
  def save(patch) when is_map(patch) and map_size(patch) > 0, do: Daemon.patch_config(patch)

  defp normalise(list) when is_list(list),
    do: list |> Enum.map(&String.trim/1) |> Enum.reject(&(&1 == ""))

  defp normalise(text) when is_binary(text), do: String.trim(text)
  defp normalise(other), do: other

  defp mode(value) do
    if Enum.any?(@modes, fn {mode, _, _} -> mode == value end),
      do: {:ok, value},
      else: {:error, "Choose a mode."}
  end

  defp count(text) do
    case Integer.parse(String.trim(to_string(text))) do
      {n, ""} when n >= 0 -> {:ok, n}
      _ -> {:error, "Enter a whole number, 0 or more."}
    end
  end

  defp windows(list) when is_list(list), do: {:ok, normalise(list)}
  defp windows(_), do: {:error, "Enter time windows."}

  defp fraction(text) do
    case Float.parse(String.trim(to_string(text))) do
      {n, ""} when n >= 0 and n <= 100 -> {:ok, n / 100}
      _ -> {:error, "Enter a percentage from 0 to 100."}
    end
  end

  defp percent(nil), do: ""

  defp percent(fraction) when is_number(fraction) do
    value = Float.round(fraction * 100.0, 2)
    if value == trunc(value), do: Integer.to_string(trunc(value)), else: Float.to_string(value)
  end

  defp percent(_), do: ""

  defp put_path(map, [key], value), do: Map.put(map, key, value)

  defp put_path(map, [key | rest], value),
    do: Map.put(map, key, put_path(Map.get(map, key, %{}), rest, value))
end
