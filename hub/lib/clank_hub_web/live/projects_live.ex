defmodule ClankHubWeb.ProjectsLive do
  @moduledoc """
  The donor's projects and what each has on offer. The daemon asks GitHub for
  this, which takes seconds, so it loads after the page does.
  """
  use ClankHubWeb, :live_view

  alias ClankHub.Daemon.Error
  alias ClankHub.Projects

  @impl true
  def mount(_params, _session, socket) do
    {:ok, socket |> assign(page_title: "Projects") |> fetch()}
  end

  @impl true
  def handle_event("refresh", _params, socket), do: {:noreply, fetch(socket)}

  @impl true
  def handle_info({:daemon, :up}, socket), do: {:noreply, fetch(socket)}
  def handle_info(_other, socket), do: {:noreply, socket}

  defp fetch(socket) do
    assign_async(
      socket,
      :projects,
      fn ->
        case Projects.list() do
          {:ok, list} when is_list(list) -> {:ok, %{projects: Enum.filter(list, &is_map/1)}}
          {:error, %Error{message: message}} -> {:error, message}
          {:error, :not_running} -> {:error, "The daemon is not running."}
          _ -> {:error, "The daemon sent something unexpected."}
        end
      end,
      reset: true
    )
  end

  defp items(project) do
    case project["items"] do
      list when is_list(list) -> Enum.filter(list, &is_map/1)
      _ -> []
    end
  end

  @impl true
  def render(assigns) do
    ~H"""
    <Layouts.app flash={@flash} status={@status} daemon={@daemon} current_path={@current_path}>
      <div class="flex flex-wrap items-center justify-between gap-3 mb-4">
        <h1 class="text-lg">Projects</h1>
        <button
          id="refresh"
          type="button"
          class="btn btn-sm"
          phx-click="refresh"
          disabled={@projects.loading != nil}
        >
          Check again
        </button>
      </div>

      <.async_result :let={projects} assign={@projects}>
        <:loading>
          <div id="projects-loading" class="panel">
            <div class="panel-body flex items-center gap-3">
              <span class="loading loading-spinner loading-sm text-primary"></span>
              <span>Asking GitHub what each project has on offer. This takes a few seconds.</span>
            </div>
          </div>
        </:loading>
        <:failed :let={{:error, reason}}>
          <.notice id="projects-error">
            {if is_binary(reason), do: reason, else: "The projects could not be loaded."}
          </.notice>
        </:failed>

        <.empty :if={projects == []} id="projects-empty">
          No projects yet. Name some under [projects] in your config file, or turn on discovery.
        </.empty>

        <div id="projects" class="space-y-4">
          <.panel :for={project <- projects} id={"project-#{project["repo"]}"} body_class="">
            <div class="panel-head">
              <div class="flex flex-wrap items-center gap-2 min-w-0">
                <span class="font-mono font-medium">{project["repo"]}</span>
                <.tag :if={project["discovered"]} tone={:info}>discovered</.tag>
                <.kind_tag :for={kind <- List.wrap(project["kinds"])} kind={kind} />
              </div>
              <.tag :if={project["skipped"]} tone={:warning}>skipped</.tag>
            </div>
            <div class="panel-body space-y-3">
              <p :if={project["summary"]}>{project["summary"]}</p>
              <p :if={project["skipped"]} class="muted">
                Gets no work: {project["skipped"]}.
              </p>
              <p :if={!project["skipped"] and items(project) == []} class="muted">
                Nothing on offer right now.
              </p>
              <ul :if={items(project) != []} class="divide-y divide-base-300">
                <li :for={item <- items(project)} class="flex flex-wrap items-center gap-2 py-1.5">
                  <.kind_tag kind={item["kind"]} />
                  <span class="font-mono text-xs">#{item["number"]}</span>
                  <span class="min-w-0">{item["title"]}</span>
                  <span class="ml-auto">
                    <.tag :if={item["available"]} tone={:success}>available</.tag>
                    <span :if={!item["available"]} class="muted">{item["reason"] || "not available"}</span>
                  </span>
                </li>
              </ul>
            </div>
          </.panel>
        </div>
      </.async_result>
    </Layouts.app>
    """
  end
end
