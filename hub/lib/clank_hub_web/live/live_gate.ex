defmodule ClankHubWeb.LiveGate do
  @moduledoc """
  `on_mount` for every LiveView.

  First the session gate: a socket whose session was not opened with this
  boot's access link is redirected to `/`, where the plug shows the locked
  page.

  Then the assigns every page shares:

    * `:status` – `GET /v1/status`, or `nil`
    * `:daemon` – `:up`, `:down` (not running) or `{:error, message}`
    * `:now` – the time of the last refresh, for relative times
    * `:current_path` – for the navigation

  It subscribes to daemon events and refreshes those assigns when one
  arrives, when the daemon comes or goes, and every #{30} seconds as a slow
  fallback. The messages continue on to the LiveView's own `handle_info/2`,
  which re-fetches whatever else the page shows.
  """

  import Phoenix.Component, only: [assign: 2, assign: 3]
  import Phoenix.LiveView

  alias ClankHub.{Access, Monitor}
  alias ClankHub.Daemon.Error

  @tick 30_000

  def on_mount(:default, _params, session, socket) do
    if Access.valid_session?(session[ClankHubWeb.Plugs.SessionGate.session_key()]) do
      if connected?(socket) do
        Monitor.subscribe()
        Process.send_after(self(), :clank_tick, @tick)
      end

      socket =
        socket
        |> assign(:current_path, "/")
        |> refresh_status()
        |> attach_hook(:clank_path, :handle_params, &on_params/3)
        |> attach_hook(:clank_refresh, :handle_info, &on_info/2)

      {:cont, socket}
    else
      {:halt, redirect(socket, to: "/")}
    end
  end

  @doc "Re-reads status. LiveViews call this after an action that changes it."
  def refresh_status(socket) do
    socket = assign(socket, :now, DateTime.utc_now())

    case Monitor.status() do
      {:ok, %{} = status} -> assign(socket, status: status, daemon: :up)
      {:error, :not_running} -> assign(socket, status: nil, daemon: :down)
      {:error, %Error{message: message}} -> assign(socket, status: nil, daemon: {:error, message})
      _ -> assign(socket, status: nil, daemon: {:error, "The daemon sent something unexpected."})
    end
  end

  defp on_params(_params, uri, socket) do
    {:cont, assign(socket, :current_path, URI.parse(uri).path || "/")}
  end

  defp on_info({:clank_event, _event}, socket), do: {:cont, refresh_status(socket)}
  defp on_info({:daemon, _state}, socket), do: {:cont, refresh_status(socket)}

  defp on_info(:clank_tick, socket) do
    Process.send_after(self(), :clank_tick, @tick)
    {:cont, refresh_status(socket)}
  end

  defp on_info(_other, socket), do: {:cont, socket}
end
