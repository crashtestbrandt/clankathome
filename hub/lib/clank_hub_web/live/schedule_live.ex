defmodule ClankHubWeb.ScheduleLive do
  @moduledoc """
  A form over `GET` and `PATCH /v1/config` for when clank may work and how
  much. Only changed fields are sent. The daemon validates the whole config
  and answers 422 with a message when it will not accept the change; that
  message is shown above the Save button, and nothing is written.
  """
  use ClankHubWeb, :live_view

  alias ClankHub.Daemon.Error
  alias ClankHub.Schedule

  @impl true
  def mount(_params, _session, socket) do
    {:ok,
     socket
     |> assign(page_title: "Schedule", saved: false, save_error: nil, errors: %{}, stale: false)
     |> load()}
  end

  defp load(socket) do
    case Schedule.get() do
      {:ok, %{} = config} ->
        assign(socket,
          config: config,
          values: Schedule.form_values(config),
          load_error: nil,
          stale: false
        )

      {:error, %Error{message: message}} ->
        assign(socket, config: nil, values: nil, load_error: message)

      _ ->
        assign(socket, config: nil, values: nil, load_error: nil)
    end
  end

  defp dirty?(%{config: %{} = config, values: %{} = values}),
    do: Schedule.changes(config, values) != {:ok, %{}}

  defp dirty?(_), do: false

  # ── Events ───────────────────────────────────────────────────────────

  @impl true
  def handle_event("change", %{"schedule" => params}, socket) do
    {:noreply, assign(socket, values: merge(socket.assigns.values, params), saved: false)}
  end

  def handle_event("add_window", _params, socket) do
    values = Map.update!(socket.assigns.values, "windows", &(&1 ++ [""]))
    {:noreply, assign(socket, values: values, saved: false)}
  end

  def handle_event("remove_window", %{"index" => index}, socket) do
    values =
      Map.update!(socket.assigns.values, "windows", &List.delete_at(&1, String.to_integer(index)))

    {:noreply, assign(socket, values: values, saved: false)}
  end

  def handle_event("reset", _params, socket) do
    {:noreply, socket |> assign(errors: %{}, save_error: nil, saved: false) |> load()}
  end

  def handle_event("save", %{"schedule" => params}, socket) do
    values = merge(socket.assigns.values, params)
    socket = assign(socket, values: values, saved: false, save_error: nil, errors: %{})

    case Schedule.changes(socket.assigns.config, values) do
      {:ok, patch} when map_size(patch) == 0 ->
        {:noreply, socket}

      {:ok, patch} ->
        case Schedule.save(patch) do
          {:ok, %{} = config} ->
            {:noreply,
             assign(socket,
               config: config,
               values: Schedule.form_values(config),
               saved: true,
               stale: false
             )}

          {:error, %Error{message: message}} ->
            {:noreply, assign(socket, save_error: message)}

          _ ->
            {:noreply, ClankHubWeb.LiveGate.refresh_status(socket)}
        end

      {:error, errors} ->
        {:noreply, assign(socket, errors: errors)}
    end
  end

  # The form always sends every field it shows; windows arrive as a list
  # (or not at all when the last row was removed).
  defp merge(values, params) do
    values
    |> Map.merge(
      Map.take(params, ~w(mode max_units_per_day max_units_per_week reserve max_short_window))
    )
    |> Map.put(
      "windows",
      params |> Map.get("windows", []) |> List.wrap() |> Enum.filter(&is_binary/1)
    )
  end

  # The config changed (here or elsewhere). Reload unless there are unsaved
  # edits to protect; then just say so.
  @impl true
  def handle_info({:clank_event, %{type: "config.changed"}}, socket) do
    if dirty?(socket.assigns),
      do: {:noreply, assign(socket, stale: true)},
      else: {:noreply, load(socket)}
  end

  def handle_info({:daemon, :up}, socket) do
    if dirty?(socket.assigns), do: {:noreply, socket}, else: {:noreply, load(socket)}
  end

  def handle_info(_other, socket), do: {:noreply, socket}

  # ── View helpers ─────────────────────────────────────────────────────

  defp words(value) when is_list(value) and value != [],
    do: Enum.map_join(value, ", ", &to_string/1)

  defp words(_), do: "none"

  defp overrides(config) do
    case config["project"] do
      %{} = map -> Enum.sort_by(map, fn {repo, _} -> repo end)
      _ -> []
    end
  end

  attr :field, :string, required: true
  attr :errors, :map, required: true

  defp field_error(assigns) do
    ~H"""
    <p
      :if={@errors[@field]}
      id={"error-#{@field}"}
      class="text-xs mt-1"
      style="color: var(--ink-error)"
    >
      {@errors[@field]}
    </p>
    """
  end

  # ── Template ─────────────────────────────────────────────────────────

  # A daemon from before agents were listed sends only `agent`.
  defp agents(%{"agents" => [_ | _] = agents}), do: Enum.filter(agents, &is_map/1)
  defp agents(%{"agent" => %{} = agent}), do: [agent]
  defp agents(_), do: []

  @impl true
  def render(assigns) do
    ~H"""
    <Layouts.app flash={@flash} status={@status} daemon={@daemon} current_path={@current_path}>
      <h1 class="text-lg mb-4">Schedule</h1>

      <.notice :if={@load_error} id="schedule-error">{@load_error}</.notice>

      <div :if={@config} class="grid gap-4 lg:grid-cols-5 items-start">
        <.form
          for={%{}}
          as={:schedule}
          id="schedule-form"
          phx-change="change"
          phx-submit="save"
          class="lg:col-span-3 space-y-4"
        >
          <.panel title="Mode">
            <fieldset class="space-y-3">
              <legend class="sr-only">Mode</legend>
              <label
                :for={{value, label, explanation} <- Schedule.modes()}
                class="flex items-start gap-3 cursor-pointer"
              >
                <input
                  type="radio"
                  class="radio radio-primary radio-sm mt-1"
                  name="schedule[mode]"
                  id={"mode-#{value}"}
                  value={value}
                  checked={@values["mode"] == value}
                />
                <span>
                  <span class="font-medium">{label}</span>
                  <span class="block muted">{explanation}</span>
                </span>
              </label>
            </fieldset>
            <.field_error field="mode" errors={@errors} />
          </.panel>

          <.panel title="How much">
            <div class="grid gap-4 sm:grid-cols-2">
              <div>
                <label for="max_units_per_day" class="detail-label">Units per day</label>
                <input
                  type="number"
                  min="0"
                  step="1"
                  inputmode="numeric"
                  class="input input-sm w-full"
                  id="max_units_per_day"
                  name="schedule[max_units_per_day]"
                  value={@values["max_units_per_day"]}
                />
                <.field_error field="max_units_per_day" errors={@errors} />
              </div>
              <div>
                <label for="max_units_per_week" class="detail-label">Units per week</label>
                <input
                  type="number"
                  min="0"
                  step="1"
                  inputmode="numeric"
                  class="input input-sm w-full"
                  id="max_units_per_week"
                  name="schedule[max_units_per_week]"
                  value={@values["max_units_per_week"]}
                />
                <.field_error field="max_units_per_week" errors={@errors} />
              </div>
            </div>
            <p class="muted text-xs mt-2">
              A unit is one issue fixed, one bug reproduced or one pull request reviewed.
            </p>
          </.panel>

          <.panel title="When">
            <p :if={@values["windows"] == []} id="windows-empty" class="muted mb-2">
              No windows. clank may work at any time.
            </p>
            <ul id="windows" class="space-y-2">
              <li
                :for={{window, index} <- Enum.with_index(@values["windows"])}
                class="flex items-center gap-2"
              >
                <input
                  type="text"
                  class="input input-sm font-mono flex-1"
                  id={"window-#{index}"}
                  name="schedule[windows][]"
                  value={window}
                  placeholder="22:00-07:00"
                  autocomplete="off"
                  spellcheck="false"
                  aria-label={"Time window #{index + 1}"}
                />
                <button
                  type="button"
                  class="btn btn-sm btn-ghost"
                  id={"remove-window-#{index}"}
                  phx-click="remove_window"
                  phx-value-index={index}
                  aria-label={"Remove time window #{index + 1}"}
                >
                  <.icon name="hero-x-mark" class="size-4" />
                </button>
              </li>
            </ul>
            <button type="button" id="add-window" class="btn btn-sm mt-3" phx-click="add_window">
              Add a window
            </button>
            <.field_error field="windows" errors={@errors} />
            <p class="muted text-xs mt-3">
              Hours in your local time, such as <span class="data-pill">22:00-07:00</span>. Put days first to limit a window to them: <span class="data-pill">sat,sun 00:00-24:00</span>.
            </p>
          </.panel>

          <.panel title="Subscription headroom">
            <div class="grid gap-4 sm:grid-cols-2">
              <div>
                <label for="reserve" class="detail-label">Reserve (%)</label>
                <input
                  type="number"
                  min="0"
                  max="100"
                  step="any"
                  class="input input-sm w-full"
                  id="reserve"
                  name="schedule[reserve]"
                  value={@values["reserve"]}
                />
                <.field_error field="reserve" errors={@errors} />
                <p class="muted text-xs mt-1">
                  How far behind pace your usage must be before clank spends any. Higher keeps more for you.
                </p>
              </div>
              <div>
                <label for="max_short_window" class="detail-label">Short-window ceiling (%)</label>
                <input
                  type="number"
                  min="0"
                  max="100"
                  step="any"
                  class="input input-sm w-full"
                  id="max_short_window"
                  name="schedule[max_short_window]"
                  value={@values["max_short_window"]}
                />
                <.field_error field="max_short_window" errors={@errors} />
                <p class="muted text-xs mt-1">
                  clank holds back while a short window, such as the 5-hour one, is fuller than this.
                </p>
              </div>
            </div>
            <p :if={get_in(@config, ["headroom", "enabled"]) == false} class="muted text-xs mt-3">
              Headroom checking is turned off in the config file, so these two are not used.
            </p>
          </.panel>

          <.notice :if={@save_error} id="save-error">{@save_error}</.notice>
          <.notice :if={@stale} id="stale" tone={:warning}>
            The settings were changed somewhere else while you were editing. Saving sends only the fields you changed.
          </.notice>
          <.notice :if={@saved} id="saved" tone={:success}>
            Saved. It applies from the daemon's next check.
          </.notice>

          <div class="flex items-center gap-2">
            <button
              type="submit"
              id="save"
              class="btn btn-primary btn-sm"
              phx-disable-with="Saving…"
            >
              Save
            </button>
            <button type="button" id="reset" class="btn btn-ghost btn-sm" phx-click="reset">
              Undo changes
            </button>
          </div>
        </.form>

        <%!-- The rest of the config, read-only --%>
        <.panel id="config-rest" title="Set in the config file" class="lg:col-span-2">
          <p class="mb-3">
            These are edited in
            <span id="config-path" class="data-pill break-all">{@config["path"]}</span>
          </p>
          <dl class="space-y-3">
            <div>
              <dt class="detail-label">
                {if length(agents(@config)) > 1, do: "Agents", else: "Agent"}
              </dt>
              <dd :for={agent <- agents(@config)} id={"agent-#{agent["name"] || agent["kind"]}"}>
                {agent["name"] || agent["kind"]}
                <span :if={agent["name"] not in [nil, agent["kind"]]} class="muted">
                  · {agent["kind"]}
                </span>
                <span :if={agent["model"]} class="muted">· {agent["model"]}</span>
                <span :if={agent["timeout_minutes"]} class="muted">
                  · stops after {agent["timeout_minutes"]} minutes
                </span>
              </dd>
            </div>
            <div>
              <dt class="detail-label">Kinds of work</dt>
              <dd class="flex flex-wrap gap-1.5 mt-1">
                <.kind_tag :for={kind <- List.wrap(get_in(@config, ["work", "kinds"]))} kind={kind} />
              </dd>
            </div>
            <div :if={get_in(@config, ["budget", "poll_minutes"])}>
              <dt class="detail-label">Looks for work</dt>
              <dd>every {get_in(@config, ["budget", "poll_minutes"])} minutes</dd>
            </div>
            <div>
              <dt class="detail-label">Projects</dt>
              <dd id="config-repos" class="font-mono text-xs break-all">
                {words(get_in(@config, ["projects", "repos"]))}
              </dd>
            </div>
            <div>
              <dt class="detail-label">Registries</dt>
              <dd class="font-mono text-xs break-all">
                {words(get_in(@config, ["projects", "registries"]))}
              </dd>
            </div>
            <div>
              <dt class="detail-label">Tags</dt>
              <dd class="font-mono text-xs break-all">
                {words(get_in(@config, ["projects", "tags"]))}
              </dd>
            </div>
            <div>
              <dt class="detail-label">Discovery</dt>
              <dd>
                <%= if get_in(@config, ["discover", "enabled"]) do %>
                  On, for topics {words(get_in(@config, ["discover", "topics"]))}
                  <span :if={get_in(@config, ["discover", "min_stars"])} class="muted">
                    · at least {get_in(@config, ["discover", "min_stars"])} stars
                  </span>
                <% else %>
                  Off
                <% end %>
              </dd>
            </div>
            <div :if={overrides(@config) != []}>
              <dt class="detail-label">Per-project settings</dt>
              <dd>
                <ul id="config-overrides" class="space-y-1 mt-1">
                  <li :for={{repo, settings} <- overrides(@config)}>
                    <span class="font-mono text-xs">{repo}</span>
                    <span :if={is_map(settings)} class="muted">
                      <span :if={settings["mode"]}>· {settings["mode"]}</span>
                      <span :if={settings["kinds"]}>· {words(settings["kinds"])}</span>
                      <span :if={settings["max_units_per_week"]}>
                        · {settings["max_units_per_week"]} a week
                      </span>
                    </span>
                  </li>
                </ul>
              </dd>
            </div>
          </dl>
        </.panel>
      </div>
    </Layouts.app>
    """
  end
end
