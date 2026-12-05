defmodule ClankHubWeb.DashboardLive do
  @moduledoc """
  What the daemon is doing now. Status comes from `ClankHubWeb.LiveGate` and
  is refreshed on every event; this view adds the ledger and the activity
  feed, and the pause, resume and wake controls.
  """
  use ClankHubWeb, :live_view

  alias ClankHub.Daemon.Error
  alias ClankHub.Monitor
  alias ClankHubWeb.{Format, LiveGate}

  @feed_length 50
  @ledger_rows 8

  @impl true
  def mount(_params, _session, socket) do
    feed = Monitor.recent_events() |> Enum.map(&feed_item/1) |> Enum.reject(&is_nil/1)

    {:ok,
     socket
     |> assign(page_title: "Dashboard", feed: feed, action_error: nil, woke: false)
     |> load_ledger()}
  end

  @impl true
  def handle_event("pause", params, socket) do
    act(socket, Monitor.pause(params["for"]))
  end

  def handle_event("resume", _params, socket), do: act(socket, Monitor.resume())

  def handle_event("wake", _params, socket) do
    case Monitor.wake() do
      {:ok, _} -> {:noreply, assign(socket, woke: true, action_error: nil)}
      error -> act(socket, error)
    end
  end

  defp act(socket, {:ok, _}),
    do: {:noreply, socket |> assign(action_error: nil) |> LiveGate.refresh_status()}

  defp act(socket, {:error, %Error{message: message}}),
    do: {:noreply, assign(socket, action_error: message)}

  defp act(socket, {:error, :not_running}), do: {:noreply, LiveGate.refresh_status(socket)}

  @impl true
  def handle_info({:clank_event, event}, socket) do
    socket =
      case feed_item(event) do
        nil -> socket
        item -> assign(socket, feed: Enum.take([item | socket.assigns.feed], @feed_length))
      end

    # A finished unit adds a ledger row; nothing else changes the ledger.
    socket = if event.type == "unit.finished", do: load_ledger(socket), else: socket
    {:noreply, assign(socket, woke: false)}
  end

  def handle_info({:daemon, :up}, socket), do: {:noreply, load_ledger(socket)}
  def handle_info(:clank_tick, socket), do: {:noreply, load_ledger(socket)}
  def handle_info(_other, socket), do: {:noreply, socket}

  defp load_ledger(socket) do
    case Monitor.ledger(@ledger_rows) do
      {:ok, rows} when is_list(rows) -> assign(socket, ledger: Enum.filter(rows, &is_map/1))
      _ -> assign(socket, ledger: [])
    end
  end

  defp feed_item(event) do
    case Format.event_line(event) do
      nil -> nil
      line -> Map.put(line, :ts, event.ts)
    end
  end

  # ── View helpers ─────────────────────────────────────────────────────

  defp mode_tone("auto"), do: :accent
  defp mode_tone("dry-run"), do: :info
  defp mode_tone(_), do: :neutral

  defp headroom_tone("giving"), do: :success
  defp headroom_tone("holding"), do: :warning
  defp headroom_tone(_), do: :neutral

  # "unknown" covers two cases the daemon tells apart by `as_of`: it tried and
  # failed, or it has not looked yet.
  defp headroom_text(%{"state" => "unknown", "as_of" => nil}), do: "Usage not read yet"
  defp headroom_text(%{"state" => state}), do: headroom_text(state)
  defp headroom_text(%{}), do: headroom_text(nil)
  defp headroom_text("giving"), do: "Usage to spare"
  defp headroom_text("holding"), do: "Holding back"
  defp headroom_text("unknown"), do: "Usage could not be read"
  defp headroom_text("off"), do: "Usage is not checked"
  defp headroom_text(other), do: to_string(other)

  defp outcome_tone(outcome) when outcome in ["queued", "auto", "dry-run"], do: :success
  defp outcome_tone("abandoned"), do: :warning
  defp outcome_tone("error"), do: :error
  defp outcome_tone(_), do: :neutral

  defp budget_fraction(%{"used" => used, "max" => max})
       when is_number(used) and is_number(max) and max > 0,
       do: used / max

  defp budget_fraction(_), do: 0

  defp budget_tone(budget), do: if(budget_fraction(budget) >= 1, do: :warning, else: :accent)

  defp windows(agent) do
    case get_in(agent, ["headroom", "windows"]) do
      list when is_list(list) -> Enum.filter(list, &is_map/1)
      _ -> []
    end
  end

  # Element ids carry the agent's name only when there are several, so a
  # single agent keeps the plain ids.
  defp suffix([_one], _agent), do: ""
  defp suffix(_agents, agent), do: "-#{agent["name"]}"

  defp working(agents), do: Enum.filter(agents, &is_map(&1["unit"]))

  defp soonest_check(agents) do
    agents
    |> Enum.map(& &1["next_check_at"])
    |> Enum.filter(&is_binary/1)
    |> Enum.min(fn -> nil end)
  end

  @impl true
  def render(assigns) do
    assigns = assign(assigns, :agents, ClankHub.Monitor.agents(assigns.status))

    ~H"""
    <Layouts.app flash={@flash} status={@status} daemon={@daemon} current_path={@current_path}>
      <div :if={@status} id="dashboard" class="space-y-4">
        <%!-- State and controls --%>
        <section class="panel">
          <div class="panel-body flex flex-wrap items-center gap-x-6 gap-y-3">
            <div>
              <div class="detail-label">Mode</div>
              <.tag id="mode" tone={mode_tone(@status["mode"])}>{@status["mode"]}</.tag>
            </div>

            <div class="min-w-0 flex-1">
              <div class="detail-label">Last decision</div>
              <div id="gate" class="flex flex-wrap items-center gap-2">
                <%= case @status["gate"] do %>
                  <% %{"ok" => true} = gate -> %>
                    <.tag tone={:success}>Clear to start</.tag>
                    <span>{gate["reason"]}</span>
                    <.time at={gate["as_of"]} now={@now} class="muted" />
                  <% %{} = gate -> %>
                    <.tag tone={:warning}>Holding</.tag>
                    <span>{gate["reason"]}</span>
                    <.time at={gate["as_of"]} now={@now} class="muted" />
                  <% _ -> %>
                    <span class="muted">The daemon has not checked yet.</span>
                <% end %>
              </div>
            </div>

            <div id="controls" class="flex flex-wrap items-center gap-2">
              <%= if @status["paused"] do %>
                <.tag id="paused" tone={:warning}>
                  <%= if @status["paused"]["until"] do %>
                    Paused, resumes <.time at={@status["paused"]["until"]} now={@now} />
                  <% else %>
                    Paused until resumed
                  <% end %>
                </.tag>
                <.button
                  id="resume"
                  phx-click="resume"
                  variant="primary"
                  class="btn btn-primary btn-sm"
                >
                  Resume
                </.button>
              <% else %>
                <span class="detail-label">Pause for</span>
                <div class="join">
                  <button
                    :for={{value, label} <- Monitor.pause_choices()}
                    id={"pause-#{value || "indefinite"}"}
                    type="button"
                    class="btn btn-sm join-item"
                    phx-click="pause"
                    phx-value-for={value}
                  >
                    {label}
                  </button>
                </div>
              <% end %>
              <button
                id="wake"
                type="button"
                class="btn btn-sm btn-primary"
                phx-click="wake"
                disabled={@woke}
              >
                {if @woke, do: "Asked. Looking soon.", else: "Look for work now"}
              </button>
            </div>
          </div>
          <div :if={@action_error} class="px-4 pb-4">
            <.notice id="action-error">{@action_error}</.notice>
          </div>
        </section>

        <div class="grid gap-4 lg:grid-cols-3">
          <%!-- Unit in progress --%>
          <.panel id="unit" title="Now" class="lg:col-span-2">
            <div class="space-y-4">
              <div
                :for={agent <- working(@agents)}
                id={"unit-row#{suffix(@agents, agent)}"}
              >
                <div class="flex flex-wrap items-center gap-2">
                  <span :if={length(@agents) > 1} class="data-pill">{agent["name"]}</span>
                  <.kind_tag kind={agent["unit"]["kind"]} />
                  <span class="font-mono text-xs">{Format.ref(agent["unit"])}</span>
                  <span class="font-medium">{agent["unit"]["title"]}</span>
                </div>
                <div class="mt-3 flex items-center gap-2">
                  <span class="live-dot"></span>
                  <span id={"unit-phase#{suffix(@agents, agent)}"}>{agent["unit"]["phase"]}</span>
                  <span class="muted">
                    · started <.time at={agent["unit"]["started"]} now={@now} />
                  </span>
                </div>
              </div>
            </div>
            <p :if={working(@agents) == []} id="unit-idle">
              Nothing in progress.
              <span :if={soonest_check(@agents)} class="muted">
                Next look for work <.time at={soonest_check(@agents)} now={@now} />
              </span>
            </p>
            <p
              :if={working(@agents) != [] and length(working(@agents)) < length(@agents)}
              id="unit-others"
              class="muted text-xs mt-3"
            >
              {(@agents -- working(@agents)) |> Enum.map_join(", ", & &1["name"])} idle.
              <span :if={soonest_check(@agents -- working(@agents))}>
                Next look for work
                <.time at={soonest_check(@agents -- working(@agents))} now={@now} />
              </span>
            </p>

            <div
              :if={get_in(@status, ["outbox", "pending"]) not in [nil, 0]}
              id="outbox-callout"
              class="mt-4 pt-3 border-t border-base-300 flex flex-wrap items-center gap-2"
            >
              <span>
                <span class="font-medium tabular">{@status["outbox"]["pending"]}</span>
                waiting for you in the outbox.
              </span>
              <span :if={@status["outbox"]["soonest_claim_expiry"]} class="muted">
                The first claim lapses
                <.time at={@status["outbox"]["soonest_claim_expiry"]} now={@now} />
              </span>
              <.link navigate={~p"/outbox"} class="ml-auto">Review</.link>
            </div>
          </.panel>

          <%!-- Budget --%>
          <.panel id="budget" title="Budget">
            <div class="space-y-4">
              <div :for={{key, label} <- [{"day", "Today"}, {"week", "This week"}]}>
                <div class="flex items-baseline justify-between">
                  <span>{label}</span>
                  <span id={"budget-#{key}"} class="tabular">
                    {get_in(@status, ["budget", key, "used"])} / {get_in(@status, [
                      "budget",
                      key,
                      "max"
                    ])}
                    <span class="muted">units</span>
                  </span>
                </div>
                <.meter
                  value={budget_fraction(get_in(@status, ["budget", key]))}
                  tone={budget_tone(get_in(@status, ["budget", key]))}
                  label={"Units used " <> String.downcase(label)}
                />
              </div>
              <div class="flex items-center gap-2 text-xs">
                <.tag tone={if(get_in(@status, ["windows", "open"]), do: :success, else: :neutral)}>
                  {if get_in(@status, ["windows", "open"]), do: "Window open", else: "Window closed"}
                </.tag>
                <span
                  :for={spec <- List.wrap(get_in(@status, ["windows", "spec"]))}
                  class="data-pill"
                >
                  {spec}
                </span>
              </div>
            </div>
          </.panel>
        </div>

        <div class="grid gap-4 lg:grid-cols-3">
          <%!-- Subscription usage --%>
          <.panel id="usage" title="Subscription usage" class="lg:col-span-2">
            <div class="space-y-6">
              <div :for={agent <- @agents} id={"usage-agent#{suffix(@agents, agent)}"}>
                <div class="flex flex-wrap items-center gap-2 mb-4">
                  <span :if={length(@agents) > 1} class="font-medium">{agent["name"]}</span>
                  <span :if={length(@agents) > 1 and is_binary(agent["model"])} class="data-pill">
                    {agent["model"]}
                  </span>
                  <.tag
                    id={"headroom#{suffix(@agents, agent)}"}
                    tone={headroom_tone(get_in(agent, ["headroom", "state"]))}
                  >
                    {headroom_text(agent["headroom"] || %{})}
                  </.tag>
                  <span
                    :if={get_in(agent, ["headroom", "reason"]) != "not read yet"}
                    id={"headroom-reason#{suffix(@agents, agent)}"}
                  >
                    {get_in(agent, ["headroom", "reason"])}
                  </span>
                  <span :if={get_in(agent, ["headroom", "as_of"])} class="muted">
                    read <.time at={get_in(agent, ["headroom", "as_of"])} now={@now} />
                  </span>
                </div>

                <.empty :if={windows(agent) == []}>No usage figures yet.</.empty>

                <div class="space-y-5">
                  <.usage_window
                    :for={window <- windows(agent)}
                    window={window}
                    now={@now}
                    suffix={suffix(@agents, agent)}
                  />
                </div>
              </div>
            </div>

            <p :if={Enum.any?(@agents, &(windows(&1) != []))} class="muted text-xs mt-4">
              The vertical mark is how much of the window has gone by. Usage to its left is behind pace: leftover that would otherwise reset unspent.
            </p>
          </.panel>

          <%!-- Totals --%>
          <.panel id="totals" title="Given so far">
            <dl class="grid grid-cols-2 gap-4">
              <div :for={
                {label, value} <- [
                  {"Units", get_in(@status, ["totals", "units"])},
                  {"Projects", get_in(@status, ["totals", "projects"])},
                  {"Posted", get_in(@status, ["totals", "posted"])},
                  {"Agent time", Format.duration(get_in(@status, ["totals", "agent_seconds"]))}
                ]
              }>
                <dt class="detail-label">{label}</dt>
                <dd class="text-xl font-semibold tabular">{value || "—"}</dd>
              </div>
            </dl>
          </.panel>
        </div>

        <div class="grid gap-4 lg:grid-cols-2">
          <%!-- Activity --%>
          <.panel id="activity" title="Activity" body_class="">
            <.empty :if={@feed == []} id="activity-empty">
              Quiet so far. What the daemon does will show up here as it happens.
            </.empty>
            <ol id="feed" class="max-h-96 overflow-y-auto divide-y divide-base-300">
              <li :for={item <- @feed} class="flex items-baseline gap-2 px-4 py-1.5">
                <.time at={item.ts} now={@now} class="muted text-xs w-16 flex-none" />
                <.kind_tag :if={item.kind} kind={item.kind} />
                <.tag :if={!item.kind && item.tone != :neutral} tone={item.tone}>
                  {tone_word(item.tone)}
                </.tag>
                <span class="min-w-0 break-words">{item.text}</span>
              </li>
            </ol>
          </.panel>

          <%!-- Ledger --%>
          <.panel id="ledger" title="Recent runs" body_class="">
            <.empty :if={@ledger == []} id="ledger-empty">
              No runs yet. Each unit of work the agent does is recorded here.
            </.empty>
            <div :if={@ledger != []} class="overflow-x-auto">
              <table class="table table-sm">
                <thead>
                  <tr>
                    <th>When</th>
                    <th>Work</th>
                    <th>Outcome</th>
                    <th class="text-right">Took</th>
                  </tr>
                </thead>
                <tbody>
                  <tr :for={row <- @ledger}>
                    <td><.time at={row["ts"]} now={@now} class="muted" /></td>
                    <td>
                      <span class="inline-flex items-center gap-2">
                        <.kind_tag kind={row["kind"]} />
                        <span class="font-mono text-xs">{Format.ref(row)}</span>
                      </span>
                    </td>
                    <td>
                      <.tag tone={outcome_tone(row["outcome"])}>{row["outcome"]}</.tag>
                    </td>
                    <td class="text-right tabular">{Format.duration(row["duration_s"])}</td>
                  </tr>
                </tbody>
              </table>
            </div>
          </.panel>
        </div>
      </div>
    </Layouts.app>
    """
  end

  attr :window, :map, required: true
  attr :now, :any, required: true
  attr :suffix, :string, default: ""

  defp usage_window(assigns) do
    {tone, pace_label} = Format.pace(assigns.window["utilization"], assigns.window["elapsed"])
    assigns = assign(assigns, tone: tone, pace_label: pace_label)

    ~H"""
    <div id={"window-#{@window["name"]}#{@suffix}"}>
      <div class="flex flex-wrap items-baseline justify-between gap-x-4 mb-1.5">
        <span class="font-medium">{Format.window_name(@window["name"])}</span>
        <span class="tabular">
          {Format.percent(@window["utilization"])} used
          <span :if={is_number(@window["elapsed"])} class="muted">
            · {Format.percent(@window["elapsed"])} elapsed
          </span>
        </span>
      </div>
      <.meter
        value={@window["utilization"]}
        pace={@window["elapsed"]}
        tone={@tone}
        label={Format.window_name(@window["name"]) <> " used"}
      />
      <div class="mt-1.5 flex flex-wrap items-center justify-between gap-x-4 text-xs">
        <.tag tone={@tone} data-pace={@tone}>{@pace_label}</.tag>
        <span class="muted">resets <.time at={@window["resets_at"]} now={@now} /></span>
      </div>
    </div>
    """
  end

  defp tone_word(:success), do: "ok"
  defp tone_word(:warning), do: "hold"
  defp tone_word(:error), do: "error"
  defp tone_word(:info), do: "note"
  defp tone_word(:accent), do: "start"
  defp tone_word(_), do: ""
end
