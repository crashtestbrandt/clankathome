defmodule ClankHub.Daemon.Stream do
  @moduledoc """
  Holds the hub's one connection to `GET /v1/events` and feeds
  `ClankHub.Events`.

  It reads `daemon.json` on every connection attempt, reconnects with backoff
  (#{500} ms doubling to 5 s), and sends `Last-Event-ID` so the daemon replays
  only what was missed. When the file names a different daemon process the id
  is forgotten, because a restarted daemon numbers its events afresh.

  The daemon sends a comment every 15 seconds; 45 seconds of silence is
  treated as a dead connection.
  """

  use GenServer

  require Logger

  alias ClankHub.Daemon.{Discovery, HTTP, SSE}
  alias ClankHub.Events

  @min_backoff 500
  @max_backoff 5_000
  @silence 45_000

  def start_link(opts) do
    GenServer.start_link(__MODULE__, opts, name: Keyword.get(opts, :name, __MODULE__))
  end

  @impl true
  def init(opts) do
    state = %{
      events: Keyword.get(opts, :events, Events),
      resp: nil,
      parser: SSE.new(),
      last_id: nil,
      identity: nil,
      backoff: @min_backoff
    }

    {:ok, state, {:continue, :connect}}
  end

  @impl true
  def handle_continue(:connect, state), do: {:noreply, connect(state)}

  @impl true
  def handle_info(:connect, state), do: {:noreply, connect(state)}

  def handle_info(message, %{resp: %Req.Response{} = resp} = state) do
    case Req.parse_message(resp, message) do
      {:ok, parts} ->
        {:noreply, Enum.reduce_while(parts, state, &part/2)}

      {:error, reason} ->
        Logger.debug("clank event stream closed: #{inspect(reason)}")
        {:noreply, retry(state)}

      :unknown ->
        {:noreply, state}
    end
  end

  def handle_info(_message, state), do: {:noreply, state}

  defp part({:data, chunk}, state) do
    {events, parser} = SSE.feed(state.parser, chunk)
    {:cont, Enum.reduce(events, %{state | parser: parser}, &deliver/2)}
  end

  defp part(:done, state), do: {:halt, retry(state)}
  defp part(_other, state), do: {:cont, state}

  # `data` must be a JSON object; anything else is skipped, not fatal.
  defp deliver(%{id: id, event: type, data: data}, state) do
    numeric =
      case is_binary(id) && Integer.parse(id) do
        {n, ""} -> n
        _ -> nil
      end

    case Jason.decode(data) do
      {:ok, %{} = decoded} -> Events.publish(state.events, type, decoded, numeric)
      _ -> :ok
    end

    %{state | last_id: id || state.last_id}
  end

  defp connect(state) do
    state = close(state)

    with {:ok, daemon} <- Discovery.read(),
         {:ok, base} <- HTTP.base_options() do
      state = identify(state, daemon)

      headers = if state.last_id, do: [{"last-event-id", state.last_id}], else: []

      options =
        Keyword.merge(base,
          url: "/events",
          headers: [{"accept", "text/event-stream"} | headers],
          into: :self,
          receive_timeout: @silence
        )

      case Req.get(options) do
        {:ok, %Req.Response{status: 200} = resp} ->
          Events.daemon(state.events, :up)
          %{state | resp: resp, parser: SSE.new(), backoff: @min_backoff}

        {:ok, %Req.Response{status: status} = resp} ->
          Req.cancel_async_response(resp)
          Logger.warning("clank event stream refused with status #{status}")
          retry(state)

        {:error, _reason} ->
          retry(state)
      end
    else
      {:error, :not_running} -> retry(state)
    end
  end

  # A new pid or start time means a new daemon: its event ids start over.
  defp identify(state, daemon) do
    identity = {daemon.pid, daemon.started}

    if state.identity not in [nil, identity] do
      Events.reset(state.events)
      %{state | identity: identity, last_id: nil}
    else
      %{state | identity: identity}
    end
  end

  defp retry(state) do
    state = close(state)
    Events.daemon(state.events, :down)
    Process.send_after(self(), :connect, state.backoff)
    %{state | backoff: min(state.backoff * 2, @max_backoff)}
  end

  defp close(%{resp: nil} = state), do: state

  defp close(%{resp: resp} = state) do
    Req.cancel_async_response(resp)
    %{state | resp: nil}
  end
end
