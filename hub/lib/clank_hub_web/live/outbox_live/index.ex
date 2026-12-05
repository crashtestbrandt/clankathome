defmodule ClankHubWeb.OutboxLive.Index do
  @moduledoc "Finished work waiting to be read. `?state=all` includes what was already decided."
  use ClankHubWeb, :live_view

  alias ClankHub.Daemon.Error
  alias ClankHub.Outbox
  alias ClankHubWeb.Format

  # A claim with less than this left gets a warning.
  @soon 6 * 3600

  @impl true
  def mount(_params, _session, socket) do
    {:ok, assign(socket, page_title: "Outbox", entries: [], load_error: nil, filter: "pending")}
  end

  @impl true
  def handle_params(params, _uri, socket) do
    filter = if params["state"] == "all", do: "all", else: "pending"
    {:noreply, socket |> assign(filter: filter) |> load()}
  end

  @impl true
  def handle_info({:clank_event, %{type: "outbox.changed"}}, socket), do: {:noreply, load(socket)}
  def handle_info({:daemon, :up}, socket), do: {:noreply, load(socket)}
  def handle_info(:clank_tick, socket), do: {:noreply, load(socket)}
  def handle_info(_other, socket), do: {:noreply, socket}

  defp load(socket) do
    case Outbox.list(socket.assigns.filter) do
      {:ok, entries} when is_list(entries) ->
        assign(socket, entries: Enum.filter(entries, &is_binary(&1["id"])), load_error: nil)

      {:error, %Error{message: message}} ->
        assign(socket, entries: [], load_error: message)

      _ ->
        assign(socket, entries: [], load_error: nil)
    end
  end

  defp expiring?(entry, now) do
    case Format.seconds_until(entry["claim_expires"], now) do
      nil -> false
      seconds -> Outbox.actionable?(entry) and seconds < @soon
    end
  end

  @doc false
  def state_tone("pending"), do: :accent
  def state_tone("dry-run"), do: :info
  def state_tone("submitted"), do: :success
  def state_tone(_), do: :neutral

  @impl true
  def render(assigns) do
    ~H"""
    <Layouts.app flash={@flash} status={@status} daemon={@daemon} current_path={@current_path}>
      <div class="flex flex-wrap items-center justify-between gap-3 mb-4">
        <h1 class="text-lg">Outbox</h1>
        <div class="join" id="outbox-filter">
          <.link
            patch={~p"/outbox"}
            class={["btn btn-sm join-item", @filter == "pending" && "btn-active"]}
          >
            Waiting
          </.link>
          <.link
            patch={~p"/outbox?state=all"}
            class={["btn btn-sm join-item", @filter == "all" && "btn-active"]}
          >
            All
          </.link>
        </div>
      </div>

      <.notice :if={@load_error} id="outbox-error">{@load_error}</.notice>

      <.panel :if={!@load_error} id="outbox" body_class="">
        <.empty :if={@entries == []} id="outbox-empty">
          Nothing waiting. Finished work lands here for you to read before it is posted.
        </.empty>

        <div :if={@entries != []} class="overflow-x-auto">
          <table class="table">
            <thead>
              <tr>
                <th>Work</th>
                <th>Title</th>
                <th>Result</th>
                <th>State</th>
                <th>Claim lapses</th>
              </tr>
            </thead>
            <tbody>
              <tr :for={entry <- @entries} id={"entry-#{entry["id"]}"}>
                <td>
                  <span class="inline-flex items-center gap-2">
                    <.kind_tag kind={entry["kind"]} />
                    <span class="font-mono text-xs whitespace-nowrap">{Format.ref(entry)}</span>
                  </span>
                </td>
                <td class="max-w-md">
                  <.link navigate={~p"/outbox/#{entry["id"]}"} class="font-medium">
                    {entry["title"] || entry["item_title"] || entry["id"]}
                  </.link>
                </td>
                <td>{entry["status"]}</td>
                <td>
                  <.tag tone={state_tone(entry["state"])}>{entry["state"]}</.tag>
                </td>
                <td>
                  <%= cond do %>
                    <% !Outbox.actionable?(entry) -> %>
                      <span class="muted">—</span>
                    <% expiring?(entry, @now) -> %>
                      <.tag tone={:warning} data-expiring>
                        <.time at={entry["claim_expires"]} now={@now} />
                      </.tag>
                    <% true -> %>
                      <.time at={entry["claim_expires"]} now={@now} />
                  <% end %>
                </td>
              </tr>
            </tbody>
          </table>
        </div>
      </.panel>

      <p :if={@entries != []} class="muted text-xs mt-3">
        A claim tells other donors this item is taken. When it lapses, someone else may do the same work.
      </p>
    </Layouts.app>
    """
  end
end
