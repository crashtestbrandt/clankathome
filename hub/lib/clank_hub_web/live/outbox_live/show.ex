defmodule ClankHubWeb.OutboxLive.Show do
  @moduledoc """
  One outbox entry: the exact text that will be posted, the result the agent
  reported, and the patch, side by side, with Submit and Discard.

  `title`, `item_title`, `body`, `patch`, `changes` and `status` were written
  by an agent that read strangers' issues. The body goes through
  `ClankHub.Markdown`; everything else is rendered as escaped text.
  """
  use ClankHubWeb, :live_view

  alias ClankHub.Daemon.Error
  alias ClankHub.{Diff, Markdown, Outbox}
  alias ClankHubWeb.{Format, LiveGate}
  alias ClankHubWeb.OutboxLive.Index

  @soon 6 * 3600

  @impl true
  def mount(%{"id" => id}, _session, socket) do
    {:ok,
     socket
     |> assign(id: id, confirm: nil, action_error: nil, busy: false)
     |> load()}
  end

  # ── Events ───────────────────────────────────────────────────────────

  @impl true
  def handle_event("ask", %{"action" => action}, socket) when action in ["submit", "discard"] do
    {:noreply, assign(socket, confirm: action, action_error: nil)}
  end

  def handle_event("cancel", _params, socket), do: {:noreply, assign(socket, confirm: nil)}

  def handle_event(
        "confirm",
        _params,
        %{assigns: %{confirm: action, entry: %{} = entry}} = socket
      )
      when action in ["submit", "discard"] do
    result =
      case action do
        "submit" -> Outbox.submit(entry["id"])
        "discard" -> Outbox.discard(entry["id"])
      end

    case result do
      {:ok, %{} = updated} ->
        {:noreply,
         socket
         |> assign(confirm: nil, action_error: nil)
         |> put_entry(updated)
         |> LiveGate.refresh_status()}

      # A 409 says why the work is no longer wanted. Show it where the buttons are.
      {:error, %Error{message: message}} ->
        {:noreply, assign(socket, confirm: nil, action_error: message)}

      _ ->
        {:noreply, socket |> assign(confirm: nil) |> LiveGate.refresh_status()}
    end
  end

  def handle_event("confirm", _params, socket), do: {:noreply, socket}

  @impl true
  def handle_info({:clank_event, %{type: "outbox.changed"}}, socket), do: {:noreply, load(socket)}
  def handle_info({:daemon, :up}, socket), do: {:noreply, load(socket)}
  def handle_info(_other, socket), do: {:noreply, socket}

  # ── Loading ──────────────────────────────────────────────────────────

  defp load(socket) do
    case Outbox.get(socket.assigns.id) do
      {:ok, %{"id" => _} = entry} ->
        socket |> assign(load_error: nil) |> put_entry(entry)

      {:error, %Error{message: message}} ->
        assign(socket, entry: nil, load_error: message, page_title: "Outbox")

      _ ->
        assign(socket, entry: nil, load_error: nil, page_title: "Outbox")
    end
  end

  # The body and patch are rendered once per load, not on every re-render.
  defp put_entry(socket, entry) do
    assign(socket,
      entry: entry,
      body_html: Markdown.to_html(entry["body"]),
      diff: Diff.parse(entry["patch"]),
      page_title: Format.ref(entry)
    )
  end

  # ── View helpers ─────────────────────────────────────────────────────

  defp expiring?(entry, now) do
    case Format.seconds_until(entry["claim_expires"], now) do
      nil -> false
      seconds -> Outbox.actionable?(entry) and seconds < @soon
    end
  end

  # What submitting does, in the words of the confirm step.
  defp submit_summary(%{"kind" => "fix"} = entry) do
    draft = if entry["draft"], do: "a draft pull request", else: "a pull request"
    "This opens #{draft} on #{entry["repo"]} from your GitHub account."
  end

  defp submit_summary(%{"kind" => "review"} = entry),
    do: "This posts the review on #{Format.ref(entry)} from your GitHub account."

  defp submit_summary(entry),
    do: "This posts the comment on #{Format.ref(entry)} from your GitHub account."

  defp facts(entry) do
    [
      {"Agent", entry["agent"]},
      {"Donor", entry["donor"]},
      {"Label", entry["label"]},
      {"Branch", entry["branch"] && "#{entry["branch"]} → #{entry["base"] || "?"}"},
      {"Took", is_integer(entry["duration_s"]) && Format.duration(entry["duration_s"])}
    ]
    |> Enum.filter(fn {_label, value} -> is_binary(value) and value != "" end)
  end

  defp strings(list) when is_list(list), do: Enum.filter(list, &is_binary/1)
  defp strings(_), do: []

  # ── Template ─────────────────────────────────────────────────────────

  @impl true
  def render(assigns) do
    ~H"""
    <Layouts.app flash={@flash} status={@status} daemon={@daemon} current_path={@current_path}>
      <p class="mb-3"><.link navigate={~p"/outbox"}>← Outbox</.link></p>

      <div :if={!@entry} id="entry-missing" class="space-y-3">
        <h1 class="text-lg">This entry could not be opened</h1>
        <.notice :if={@load_error}>{@load_error}</.notice>
      </div>

      <div :if={@entry} id="entry" class="space-y-4">
        <%!-- Heading and actions --%>
        <section class="panel">
          <div class="panel-body space-y-3">
            <div class="flex flex-wrap items-center gap-2">
              <.kind_tag kind={@entry["kind"]} />
              <span class="font-mono text-xs">{Format.ref(@entry)}</span>
              <span class="muted">{@entry["item_title"]}</span>
              <.tag id="entry-state" tone={Index.state_tone(@entry["state"])}>{@entry["state"]}</.tag>
              <.tag :if={@entry["draft"]} tone={:neutral}>draft</.tag>
              <.tag
                :if={@entry["kind"] == "fix" and @entry["verified"] == true}
                id="entry-verified"
                tone={:success}
                title="Clank rebuilt this change from clean and re-ran the project's checks"
              >
                checks re-run
              </.tag>
              <.tag
                :if={@entry["kind"] == "fix" and @entry["verified"] == false}
                id="entry-unverified"
                tone={:warning}
                title="The check outcomes are the agent's own report"
              >
                checks not re-run
              </.tag>
            </div>

            <dl class="flex flex-wrap gap-x-6 gap-y-1">
              <div :for={{label, value} <- facts(@entry)} class="flex items-baseline gap-2">
                <dt class="detail-label">{label}</dt>
                <dd class="font-mono text-xs break-all">{value}</dd>
              </div>
              <div
                :if={Outbox.actionable?(@entry) and @entry["claim_expires"]}
                class="flex items-baseline gap-2"
              >
                <dt class="detail-label">Claim lapses</dt>
                <dd>
                  <.tag :if={expiring?(@entry, @now)} id="claim-warning" tone={:warning}>
                    <.time at={@entry["claim_expires"]} now={@now} />
                  </.tag>
                  <.time :if={!expiring?(@entry, @now)} at={@entry["claim_expires"]} now={@now} />
                </dd>
              </div>
            </dl>

            <.notice :if={@action_error} id="action-error">{@action_error}</.notice>

            <%= cond do %>
              <% @entry["state"] == "submitted" -> %>
                <.notice id="posted" tone={:success}>
                  Posted.
                  <%= if url = Format.safe_url(@entry["url"]) do %>
                    <a href={url} rel="noopener noreferrer" target="_blank" class="break-all">{url}</a>
                  <% else %>
                    <span :if={is_binary(@entry["url"])} class="font-mono break-all">{@entry["url"]}</span>
                  <% end %>
                </.notice>
              <% @entry["state"] == "discarded" -> %>
                <.notice id="discarded" tone={:info}>
                  Discarded. Nothing was posted and the claim was released.
                </.notice>
              <% @confirm == "submit" -> %>
                <div id="confirm" class="flex flex-wrap items-center gap-3">
                  <span>{submit_summary(@entry)} Post it?</span>
                  <button
                    id="confirm-submit"
                    type="button"
                    class="btn btn-sm btn-primary"
                    phx-click="confirm"
                    phx-disable-with="Posting…"
                  >
                    Yes, post it
                  </button>
                  <button id="cancel" type="button" class="btn btn-sm btn-ghost" phx-click="cancel">Cancel</button>
                </div>
              <% @confirm == "discard" -> %>
                <div id="confirm" class="flex flex-wrap items-center gap-3">
                  <span>This drops the work and releases the claim. It cannot be undone. Discard it?</span>
                  <button
                    id="confirm-discard"
                    type="button"
                    class="btn btn-sm btn-error"
                    phx-click="confirm"
                    phx-disable-with="Discarding…"
                  >
                    Yes, discard it
                  </button>
                  <button id="cancel" type="button" class="btn btn-sm btn-ghost" phx-click="cancel">Cancel</button>
                </div>
              <% true -> %>
                <div id="actions" class="flex flex-wrap items-center gap-2">
                  <button
                    :if={Outbox.submittable?(@entry)}
                    id="submit"
                    type="button"
                    class="btn btn-sm btn-primary"
                    phx-click="ask"
                    phx-value-action="submit"
                  >
                    Submit
                  </button>
                  <button
                    id="discard"
                    type="button"
                    class="btn btn-sm"
                    phx-click="ask"
                    phx-value-action="discard"
                  >
                    Discard
                  </button>
                  <span :if={@entry["state"] == "dry-run"} class="muted">
                    Made in dry-run mode, so it cannot be posted.
                  </span>
                </div>
            <% end %>
          </div>
        </section>

        <div class={["grid gap-4 items-start", @entry["patch"] && "xl:grid-cols-2"]}>
          <div class="space-y-4 min-w-0">
            <%!-- The exact text --%>
            <.panel id="post" title="What will be posted">
              <h2 id="post-title" class="text-base font-semibold mb-3">{@entry["title"]}</h2>
              <div id="post-body" class="prose-post">{@body_html}</div>
            </.panel>

            <%!-- What the agent reported --%>
            <.panel id="checks" title="Reported by the agent">
              <dl class="space-y-3">
                <div>
                  <dt class="detail-label">Result</dt>
                  <dd id="entry-status">{@entry["status"] || "—"}</dd>
                </div>
                <div :if={strings(@entry["changes"]) != []}>
                  <dt class="detail-label">Files changed</dt>
                  <dd>
                    <ul id="entry-changes" class="font-mono text-xs">
                      <li :for={change <- strings(@entry["changes"])}>{change}</li>
                    </ul>
                  </dd>
                </div>
              </dl>
              <p :if={@entry["verified"] == true} id="checks-note" class="muted text-xs mt-3">
                The agent ran the project's checks and wrote their results into the text above. clank then rebuilt the change from clean, with no network, and the checks passed again.
              </p>
              <p :if={@entry["verified"] != true} id="checks-note" class="muted text-xs mt-3">
                The agent ran the project's checks and wrote their results into the text above. clank did not re-run them, so read them as a claim.
              </p>
            </.panel>
          </div>

          <%!-- The patch --%>
          <.panel :if={@entry["patch"]} id="patch" title="Patch" body_class="" class="min-w-0">
            <:actions>
              <span class="text-xs tabular">
                <span style="color: var(--ink-success)">+{@diff.added}</span>
                <span style="color: var(--ink-error)">−{@diff.removed}</span>
              </span>
            </:actions>
            <div class="udiff">
              <div class="udiff-table">
                <div :for={line <- @diff.lines} class={["udiff-line", "udiff-#{line.type}"]}>
                  <span class="udiff-num">{line.old}</span>
                  <span class="udiff-num">{line.new}</span>
                  <span class="udiff-text">{line.text}</span>
                </div>
              </div>
            </div>
            <p :if={@diff.truncated} id="patch-truncated" class="muted text-xs p-3">
              The patch is longer than this page shows. Read the rest on the branch before you submit.
            </p>
          </.panel>
        </div>
      </div>
    </Layouts.app>
    """
  end
end
