defmodule ClankHubWeb.Plugs.SessionGate do
  @moduledoc """
  Lets a request through only if its session was opened with this boot's
  access link.

    * `?token=<token>` with the right token: store the session, then redirect
      to the same path without the token so it does not linger in the address
      bar or history.
    * A valid session: continue.
    * Anything else: a 403 page saying to open the link the server printed.

  LiveView mounts are checked again by `ClankHubWeb.LiveGate`.
  """

  @behaviour Plug

  import Plug.Conn

  alias ClankHub.Access

  @session_key "clank_gate"

  def session_key, do: @session_key

  @impl true
  def init(opts), do: opts

  @impl true
  def call(conn, _opts) do
    conn = fetch_query_params(conn)

    cond do
      conn.method == "GET" and Access.valid_token?(conn.query_params["token"]) ->
        conn
        |> configure_session(renew: true)
        |> put_session(@session_key, Access.session_value())
        |> Phoenix.Controller.redirect(to: without_token(conn))
        |> halt()

      Access.valid_session?(get_session(conn, @session_key)) ->
        conn

      true ->
        conn
        |> put_status(:forbidden)
        |> Phoenix.Controller.put_view(html: ClankHubWeb.GateHTML)
        |> Phoenix.Controller.render(:locked)
        |> halt()
    end
  end

  defp without_token(conn) do
    case conn.query_params |> Map.delete("token") |> URI.encode_query() do
      "" -> conn.request_path
      query -> conn.request_path <> "?" <> query
    end
  end
end
