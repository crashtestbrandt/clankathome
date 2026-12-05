defmodule ClankHubWeb.Plugs.HostCheck do
  @moduledoc """
  Rejects any request whose `Host` header is not `127.0.0.1:<port>` or
  `localhost:<port>`, with 403.

  This defeats DNS rebinding: a hostile page can point its own name at
  127.0.0.1, but the browser still sends that name in `Host`. The plug runs
  first in the endpoint, before static files and the router.

  `<port>` is the port the endpoint is configured to listen on.
  """

  @behaviour Plug

  import Plug.Conn

  @impl true
  def init(opts), do: opts

  @impl true
  def call(conn, _opts) do
    case requested_host(conn) do
      {:ok, host} -> if String.downcase(host) in allowed(), do: conn, else: reject(conn)
      :error -> reject(conn)
    end
  end

  # The header as the client sent it. Without one (HTTP/1.0, or Plug's test
  # adapter, which carries the host on the conn instead of in a header) the
  # server's own reading of host and port is checked the same way.
  defp requested_host(conn) do
    case get_req_header(conn, "host") do
      [host] -> {:ok, host}
      [] -> {:ok, "#{conn.host}:#{conn.port}"}
      _repeated -> :error
    end
  end

  @doc "The two `Host` values the hub answers to."
  @spec allowed() :: [String.t()]
  def allowed do
    port = ClankHubWeb.Endpoint.config(:http)[:port]
    ["127.0.0.1:#{port}", "localhost:#{port}"]
  end

  defp reject(conn) do
    conn
    |> put_resp_content_type("text/plain")
    |> send_resp(403, "Forbidden: unexpected Host header.\n")
    |> halt()
  end
end
