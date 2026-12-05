defmodule ClankHub.Daemon.HTTP do
  @moduledoc """
  The real `ClankHub.Daemon`: HTTP/1.1 to `http://127.0.0.1:<port>/v1` with the
  bearer token from `daemon.json`, re-read for every request.

  The token stays in this process. It is never placed in assigns, logs or
  anything rendered.
  """

  @behaviour ClankHub.Daemon

  alias ClankHub.Daemon.{Discovery, Error}

  # GET /v1/projects calls GitHub and "can take several seconds".
  @slow_timeout 60_000
  @timeout 15_000

  @impl true
  def status, do: request(:get, "/status")

  @impl true
  def ledger(limit), do: request(:get, "/ledger", params: [limit: limit])

  @impl true
  def outbox(state), do: request(:get, "/outbox", params: [state: state])

  @impl true
  def outbox_entry(id), do: request(:get, "/outbox/" <> segment(id))

  # Submitting posts to GitHub, so it gets the slow timeout too.
  @impl true
  def submit(id),
    do: request(:post, "/outbox/#{segment(id)}/submit", json: %{}, receive_timeout: @slow_timeout)

  @impl true
  def discard(id),
    do:
      request(:post, "/outbox/#{segment(id)}/discard", json: %{}, receive_timeout: @slow_timeout)

  @impl true
  def pause(nil), do: request(:post, "/pause", json: %{})

  def pause(duration) when is_binary(duration),
    do: request(:post, "/pause", json: %{for: duration})

  @impl true
  def resume, do: request(:post, "/resume", json: %{})

  @impl true
  def wake, do: request(:post, "/wake", json: %{})

  @impl true
  def config, do: request(:get, "/config")

  @impl true
  def patch_config(changes) when is_map(changes), do: request(:patch, "/config", json: changes)

  @impl true
  def projects, do: request(:get, "/projects", receive_timeout: @slow_timeout)

  @doc """
  Request options shared with the event stream: base URL, bearer token, no
  retries, no redirects. Returns `{:error, :not_running}` without a daemon.
  """
  @spec base_options() :: {:ok, keyword()} | {:error, :not_running}
  def base_options do
    with {:ok, daemon} <- Discovery.read() do
      {:ok,
       [
         base_url: Discovery.base_url(daemon),
         auth: {:bearer, daemon.token},
         retry: false,
         redirect: false,
         connect_options: [timeout: 2_000]
       ]}
    end
  end

  defp request(method, path, opts \\ []) do
    with {:ok, base} <- base_options() do
      options =
        base
        |> Keyword.merge(method: method, url: path, receive_timeout: @timeout)
        |> Keyword.merge(opts)

      case Req.request(options) do
        {:ok, %Req.Response{status: status, body: body}} when status in 200..299 ->
          {:ok, body}

        {:ok, %Req.Response{status: status, body: body}} ->
          {:error, Error.from_response(status, body)}

        {:error, %{reason: reason}} when reason in [:econnrefused, :nxdomain, :ehostunreach] ->
          {:error, :not_running}

        {:error, exception} ->
          {:error,
           %Error{
             status: nil,
             code: "transport",
             message: "Could not reach the daemon: #{Exception.message(exception)}"
           }}
      end
    end
  end

  # An entry id goes into the path; encode it so it can never add segments.
  defp segment(id), do: URI.encode(to_string(id), &URI.char_unreserved?/1)
end
