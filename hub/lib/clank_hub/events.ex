defmodule ClankHub.Events do
  @moduledoc """
  The hub's event bus. Whatever the daemon says on `GET /v1/events` is
  rebroadcast here on `Phoenix.PubSub`; LiveViews subscribe and re-fetch what
  an event affects.

  Subscribers receive:

    * `{:clank_event, %{id: integer | nil, type: String.t(), data: map, ts: String.t() | nil}}`
    * `{:daemon, :up | :down}` when the connection to the daemon changes

  The last #{50} events are kept so a page opened mid-unit can show recent
  activity. That buffer is a cache of the daemon's own replay, not state: it
  is dropped when the daemon restarts.

  Event types the hub does not recognise are still broadcast. Consumers match
  on the types they know and ignore the rest, as the contract requires.
  """

  use GenServer

  @topic "clank:events"
  @keep 50

  def start_link(opts) do
    GenServer.start_link(__MODULE__, :ok, name: Keyword.get(opts, :name, __MODULE__))
  end

  @spec subscribe() :: :ok | {:error, term()}
  def subscribe, do: Phoenix.PubSub.subscribe(ClankHub.PubSub, @topic)

  @doc "Recent events, newest first."
  @spec recent(GenServer.server()) :: [map()]
  def recent(server \\ __MODULE__), do: GenServer.call(server, :recent)

  @doc """
  Records and broadcasts one event. An event whose id is not above the last
  one seen is a replay and is dropped.
  """
  @spec publish(GenServer.server(), String.t(), map(), integer() | nil) :: :ok
  def publish(server \\ __MODULE__, type, data, id \\ nil)
      when is_binary(type) and is_map(data) do
    GenServer.call(server, {:publish, type, data, id})
  end

  @doc "Tells subscribers the daemon came or went."
  @spec daemon(GenServer.server(), :up | :down) :: :ok
  def daemon(server \\ __MODULE__, state) when state in [:up, :down] do
    GenServer.call(server, {:daemon, state})
  end

  @doc "Forgets recent events. Called when a different daemon process appears."
  @spec reset(GenServer.server()) :: :ok
  def reset(server \\ __MODULE__), do: GenServer.call(server, :reset)

  @doc false
  # For tests: forget whether the daemon was last up or down, so the next
  # report is broadcast either way.
  def forget_daemon(server \\ __MODULE__), do: GenServer.call(server, :forget_daemon)

  @impl true
  def init(:ok), do: {:ok, %{recent: [], last_id: nil, daemon: nil}}

  @impl true
  def handle_call(:recent, _from, state), do: {:reply, state.recent, state}

  def handle_call(:reset, _from, state), do: {:reply, :ok, %{state | recent: [], last_id: nil}}

  def handle_call(:forget_daemon, _from, state), do: {:reply, :ok, %{state | daemon: nil}}

  def handle_call({:daemon, daemon}, _from, %{daemon: daemon} = state), do: {:reply, :ok, state}

  def handle_call({:daemon, daemon}, _from, state) do
    broadcast({:daemon, daemon})
    {:reply, :ok, %{state | daemon: daemon}}
  end

  def handle_call({:publish, _type, _data, id}, _from, %{last_id: last} = state)
      when is_integer(id) and is_integer(last) and id <= last do
    {:reply, :ok, state}
  end

  def handle_call({:publish, type, data, id}, _from, state) do
    event = %{id: id, type: type, data: data, ts: ts(data)}
    broadcast({:clank_event, event})

    {:reply, :ok,
     %{state | recent: Enum.take([event | state.recent], @keep), last_id: id || state.last_id}}
  end

  defp ts(%{"ts" => ts}) when is_binary(ts), do: ts
  defp ts(_), do: nil

  defp broadcast(message), do: Phoenix.PubSub.broadcast(ClankHub.PubSub, @topic, message)
end
