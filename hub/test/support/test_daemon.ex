defmodule ClankHub.TestDaemon do
  @moduledoc """
  A real HTTP server on a loopback port that stands in for `clank daemon` in
  tests of the HTTP client and the event stream. It applies the contract's two
  checks (Host, then bearer token) and hands everything else to the test's
  handler. It also writes the `daemon.json` that points at it.
  """

  import ExUnit.Callbacks

  @token "test-token"

  def token, do: @token

  @doc "Starts the server, points `$CLANK_HOME` at a fresh directory, returns the port."
  def start(handler) when is_function(handler, 1) do
    server =
      start_supervised!(
        {Bandit,
         plug: {__MODULE__.Plug, handler}, ip: {127, 0, 0, 1}, port: 0, startup_log: false},
        id: make_ref()
      )

    {:ok, {_ip, port}} = ThousandIsland.listener_info(server)
    home = use_home()
    write(home, port)
    port
  end

  @doc "Points `$CLANK_HOME` at an empty temporary directory for this test."
  def use_home do
    home = Path.join(System.tmp_dir!(), "clank-hub-test-#{System.unique_integer([:positive])}")
    File.mkdir_p!(home)
    previous = System.get_env("CLANK_HOME")
    System.put_env("CLANK_HOME", home)

    on_exit(fn ->
      if previous,
        do: System.put_env("CLANK_HOME", previous),
        else: System.delete_env("CLANK_HOME")

      File.rm_rf!(home)
    end)

    home
  end

  def write(home, port, extra \\ %{}) do
    json =
      Map.merge(
        %{
          "port" => port,
          "token" => @token,
          "pid" => 4242,
          "version" => "0.1.0",
          "started" => "2026-12-05T18:00:00Z"
        },
        extra
      )

    File.write!(Path.join(home, "daemon.json"), Jason.encode!(json))
  end

  defmodule Plug do
    @moduledoc false
    import Elixir.Plug.Conn

    def init(handler), do: handler

    def call(conn, handler) do
      port = conn.port

      cond do
        get_req_header(conn, "host") not in [["127.0.0.1:#{port}"], ["localhost:#{port}"]] ->
          error(conn, 403, "forbidden_host", "unexpected Host header")

        get_req_header(conn, "authorization") != ["Bearer " <> ClankHub.TestDaemon.token()] ->
          error(conn, 401, "unauthorized", "missing or wrong token")

        true ->
          {:ok, body, conn} = read_body(conn)
          conn |> fetch_query_params() |> assign(:raw_body, body) |> handler.()
      end
    end

    def json(conn, status, body) when is_binary(body) do
      conn |> put_resp_content_type("application/json") |> send_resp(status, body)
    end

    def json(conn, status, body), do: json(conn, status, Jason.encode!(body))

    def error(conn, status, code, message),
      do: json(conn, status, %{"error" => %{"code" => code, "message" => message}})
  end
end
