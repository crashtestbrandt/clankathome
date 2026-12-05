defmodule ClankHub.Daemon do
  @moduledoc """
  The hub's only door to the `clank` daemon: a behaviour over the local API
  (`contracts/local-api.md`, version 1) and a dispatcher to the configured
  implementation.

  Contexts (`ClankHub.Monitor`, `ClankHub.Outbox`, `ClankHub.Schedule`,
  `ClankHub.Projects`) call this module. LiveViews call contexts.

  Payloads are returned as decoded JSON: maps with string keys, exactly as the
  contract names them. Nothing is cast to structs, so fields the hub does not
  know are carried along and ignored, as the contract requires.

  Every call returns one of:

    * `{:ok, payload}`
    * `{:error, :not_running}` when there is no `daemon.json` or nothing
      listens on its port
    * `{:error, %ClankHub.Daemon.Error{}}` for an error response or a
      transport failure
  """

  alias ClankHub.Daemon.Error

  @type payload :: map() | [map()]
  @type result :: {:ok, payload()} | {:error, :not_running | Error.t()}

  @callback status() :: result()
  @callback ledger(limit :: pos_integer()) :: result()
  @callback outbox(state :: String.t()) :: result()
  @callback outbox_entry(id :: String.t()) :: result()
  @callback submit(id :: String.t()) :: result()
  @callback discard(id :: String.t()) :: result()
  @callback pause(duration :: String.t() | nil) :: result()
  @callback resume() :: result()
  @callback wake() :: result()
  @callback config() :: result()
  @callback patch_config(changes :: map()) :: result()
  @callback projects() :: result()

  @doc "The configured implementation."
  @spec impl() :: module()
  def impl, do: Application.get_env(:clank_hub, :daemon, ClankHub.Daemon.HTTP)

  def status, do: impl().status()
  def ledger(limit \\ 50), do: impl().ledger(limit)
  def outbox(state \\ "pending"), do: impl().outbox(state)
  def outbox_entry(id), do: impl().outbox_entry(id)
  def submit(id), do: impl().submit(id)
  def discard(id), do: impl().discard(id)
  def pause(duration \\ nil), do: impl().pause(duration)
  def resume, do: impl().resume()
  def wake, do: impl().wake()
  def config, do: impl().config()
  def patch_config(changes), do: impl().patch_config(changes)
  def projects, do: impl().projects()
end
