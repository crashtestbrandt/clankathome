defmodule ClankHubWeb.Layouts do
  @moduledoc """
  The root document, the app shell every page sits in, and the pieces of
  chrome they share: the floating navigation bar at the bottom of the screen
  with its wordmark and theme toggle, flash, and the
  full-page state shown when the daemon is not running.
  """
  use ClankHubWeb, :html

  embed_templates "layouts/*"

  @doc """
  The app shell. Every LiveView template starts with it and passes the shared
  assigns from `ClankHubWeb.LiveGate`.

  When the daemon is not running the page's content is replaced by an
  explanation; the LiveView stays mounted and the content returns when the
  daemon does.
  """
  attr :flash, :map, required: true
  attr :status, :any, default: nil
  attr :daemon, :any, default: :up
  attr :current_path, :string, default: "/"
  slot :inner_block, required: true

  def app(assigns) do
    ~H"""
    <%!-- No header and no sidebar: the page is the content, and a floating
         bar at the bottom carries navigation and controls. `pb-28` keeps the
         end of the page clear of it. --%>
    <div class="brand-rule"></div>

    <main class="mx-auto max-w-7xl px-4 sm:px-6 pt-6 pb-28">
      <%= case @daemon do %>
        <% :up -> %>
          {render_slot(@inner_block)}
        <% :down -> %>
          <.daemon_down />
        <% {:error, message} -> %>
          <.daemon_error message={message} />
      <% end %>
    </main>

    <nav id="nav" class="pillnav" aria-label="Primary navigation">
      <.wordmark />
      <div class="pillnav-items">
        <.nav_link path="/" current={@current_path} icon="hero-squares-2x2-micro">
          Dashboard
        </.nav_link>
        <.nav_link path="/outbox" current={@current_path} icon="hero-inbox-micro">
          Outbox
          <span :if={pending(@status) > 0} id="nav-pending" class="nav-count">
            {pending(@status)}
          </span>
        </.nav_link>
        <.nav_link path="/schedule" current={@current_path} icon="hero-clock-micro">
          Schedule
        </.nav_link>
        <.nav_link path="/projects" current={@current_path} icon="hero-folder-micro">
          Projects
        </.nav_link>
      </div>
      <span :if={@status} id="nav-who" class="hidden md:inline muted text-xs whitespace-nowrap">
        {@status["donor"]} · {ClankHub.Monitor.team_label(@status)}
      </span>
      <.theme_toggle />
    </nav>

    <.flash_group flash={@flash} />
    """
  end

  defp pending(%{"outbox" => %{"pending" => n}}) when is_integer(n), do: n
  defp pending(_), do: 0

  attr :path, :string, required: true
  attr :current, :string, required: true
  attr :icon, :string, required: true
  slot :inner_block, required: true

  defp nav_link(assigns) do
    active =
      assigns.current == assigns.path or
        (assigns.path != "/" and String.starts_with?(assigns.current, assigns.path <> "/"))

    assigns = assign(assigns, :active, active)

    ~H"""
    <.link
      navigate={@path}
      class={["nav-link", @active && "nav-link-active"]}
      aria-current={@active && "page"}
    >
      <.icon name={@icon} class="size-4 shrink-0" />
      {render_slot(@inner_block)}
    </.link>
    """
  end

  @doc ~S|The wordmark: the text "clank@home" with "clank" in the brand gradient.|
  def wordmark(assigns) do
    ~H"""
    <a href="/" class="wordmark" aria-label="clank@home" title="Dashboard"><span class="wordmark-clank">clank</span>@home</a>
    """
  end

  @doc "The full-page state when there is no daemon to talk to."
  def daemon_down(assigns) do
    ~H"""
    <div id="daemon-down" class="mx-auto max-w-xl py-16 space-y-4">
      <h1 class="text-lg">The daemon is not running</h1>
      <p>
        This page shows what the <span class="data-pill">clank</span>
        daemon is doing and asks it to act. It holds nothing itself, so there is nothing to show until the daemon starts.
      </p>
      <p>Start it in a terminal:</p>
      <p><span class="command">clank daemon</span></p>
      <p class="muted flex items-center gap-2">
        <span class="live-dot"></span> Waiting for it. This page will fill in by itself.
      </p>
    </div>
    """
  end

  attr :message, :string, required: true

  def daemon_error(assigns) do
    ~H"""
    <div id="daemon-error" class="mx-auto max-w-xl py-16 space-y-4">
      <h1 class="text-lg">The daemon answered with an error</h1>
      <.notice>{@message}</.notice>
      <p class="muted">
        If the daemon was just restarted, wait a moment. This page tries again by itself.
      </p>
    </div>
    """
  end

  @doc "Flash messages, plus the two connection notices LiveView drives."
  attr :flash, :map, required: true
  attr :id, :string, default: "flash-group"

  def flash_group(assigns) do
    ~H"""
    <div id={@id} aria-live="polite">
      <.flash kind={:info} flash={@flash} />
      <.flash kind={:error} flash={@flash} />

      <.flash
        id="client-error"
        kind={:error}
        title="Lost the connection to this page's server"
        phx-disconnected={
          show(".phx-client-error #client-error")
          |> JS.remove_attribute("hidden", to: ".phx-client-error #client-error")
        }
        phx-connected={hide("#client-error") |> JS.set_attribute({"hidden", ""})}
        hidden
      >
        Trying to reconnect
        <.icon name="hero-arrow-path" class="ml-1 size-3 motion-safe:animate-spin" />
      </.flash>

      <.flash
        id="server-error"
        kind={:error}
        title="Something went wrong"
        phx-disconnected={
          show(".phx-server-error #server-error")
          |> JS.remove_attribute("hidden", to: ".phx-server-error #server-error")
        }
        phx-connected={hide("#server-error") |> JS.set_attribute({"hidden", ""})}
        hidden
      >
        Trying to reconnect
        <.icon name="hero-arrow-path" class="ml-1 size-3 motion-safe:animate-spin" />
      </.flash>
    </div>
    """
  end

  @doc """
  Dark / light / system. The choice is kept in `localStorage["phx:theme"]` and
  applied by the script in `root.html.heex`; dark is the default.
  """
  def theme_toggle(assigns) do
    ~H"""
    <div
      id="theme-toggle"
      class="relative flex flex-row items-center rounded-full border border-base-300 bg-base-100"
    >
      <div class="absolute w-1/3 h-full rounded-full bg-base-300 left-0 [[data-mode=light]_&]:left-1/3 [[data-mode=system]_&]:left-2/3 transition-[left]" />
      <button
        :for={
          {mode, icon, label} <- [
            {"dark", "hero-moon-micro", "Dark theme"},
            {"light", "hero-sun-micro", "Light theme"},
            {"system", "hero-computer-desktop-micro", "Match the system theme"}
          ]
        }
        type="button"
        class="relative flex p-1.5 cursor-pointer w-1/3"
        phx-click={JS.dispatch("phx:set-theme")}
        data-phx-theme={mode}
        aria-label={label}
        title={label}
      >
        <.icon name={icon} class="size-4 opacity-75 hover:opacity-100" />
      </button>
    </div>
    """
  end
end
