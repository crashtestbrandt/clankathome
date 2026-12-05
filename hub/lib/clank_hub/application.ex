defmodule ClankHub.Application do
  @moduledoc false

  use Application

  require Logger

  @impl true
  def start(_type, _args) do
    ClankHub.Access.init()

    children =
      [
        ClankHubWeb.Telemetry,
        {Phoenix.PubSub, name: ClankHub.PubSub},
        ClankHub.Events
      ] ++ daemon_children(ClankHub.Daemon.impl()) ++ [ClankHubWeb.Endpoint]

    opts = [strategy: :one_for_one, name: ClankHub.Supervisor]

    with {:ok, pid} <- Supervisor.start_link(children, opts) do
      announce()
      {:ok, pid}
    end
  end

  # The fake needs its store and has no event stream to hold open.
  defp daemon_children(ClankHub.Daemon.Fake) do
    delay = if Application.get_env(:clank_hub, :env) == :test, do: 0, else: 1_200
    [{ClankHub.Daemon.Fake, delay: delay}]
  end

  defp daemon_children(ClankHub.Daemon.HTTP), do: [ClankHub.Daemon.Stream]
  defp daemon_children(_other), do: []

  # The only way in: a link carrying this boot's access token.
  defp announce do
    if Phoenix.Endpoint.server?(:clank_hub, ClankHubWeb.Endpoint) do
      Logger.info("clank@home is ready. Open #{ClankHub.Access.url()}")

      if ClankHub.Daemon.impl() == ClankHub.Daemon.Fake do
        Logger.info("Using the in-memory fake daemon (CLANK_HUB_FAKE).")
      end
    end
  end

  @impl true
  def config_change(changed, _new, removed) do
    ClankHubWeb.Endpoint.config_change(changed, removed)
    :ok
  end
end
