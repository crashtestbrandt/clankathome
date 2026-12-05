defmodule ClankHubWeb.ConnCase do
  @moduledoc """
  For tests that go through the endpoint.

  `conn` carries the `Host` header the Host plug expects but no session, so
  it meets the session gate. `authed` is the same connection with a session
  opened by this boot's access token. The fake daemon is reset before each
  test; because it is shared, these tests are not async.
  """

  use ExUnit.CaseTemplate

  using do
    quote do
      @endpoint ClankHubWeb.Endpoint

      use ClankHubWeb, :verified_routes

      import Plug.Conn
      import Phoenix.ConnTest
      import ClankHubWeb.ConnCase

      alias ClankHub.Daemon.{Error, Fake}
    end
  end

  setup _tags do
    ClankHub.Daemon.Fake.reset()
    ClankHub.Events.reset()
    ClankHub.Events.forget_daemon()

    conn = local(Phoenix.ConnTest.build_conn())
    {:ok, conn: conn, authed: authenticate(conn)}
  end

  @doc """
  Makes the request arrive for `host`, as a browser on this machine would
  send it. Plug's test adapter carries the host on the conn, not in a header.
  A host with no port gets the scheme's default, 80, as a server would read it.
  """
  def local(conn, host \\ "127.0.0.1:4002") do
    case Regex.run(~r/^(.*):(\d+)$/, host) do
      [_, name, port] -> %{conn | host: name, port: String.to_integer(port)}
      nil -> %{conn | host: host, port: 80}
    end
  end

  @doc "Opens the session the way the access link does."
  def authenticate(conn) do
    Plug.Test.init_test_session(conn, %{
      ClankHubWeb.Plugs.SessionGate.session_key() => ClankHub.Access.session_value()
    })
  end
end
