defmodule ClankHubWeb.Plugs.HostCheckTest do
  use ClankHubWeb.ConnCase, async: false

  # The test endpoint is configured for port 4002.

  for host <- ["127.0.0.1:4002", "localhost:4002", "LOCALHOST:4002"] do
    test "lets #{host} through", %{authed: conn} do
      conn = conn |> local(unquote(host)) |> get(~p"/")
      assert conn.status == 200
    end
  end

  for host <- [
        "evil.example:4002",
        "evil.example",
        "127.0.0.1",
        "localhost",
        "127.0.0.1:4747",
        "localhost:80",
        "127.0.0.1.evil.example:4002",
        "[::1]:4002",
        "0.0.0.0:4002"
      ] do
    test "rejects #{host} with 403, even with a valid session", %{authed: conn} do
      conn = conn |> local(unquote(host)) |> get(~p"/")
      assert conn.status == 403
      assert conn.halted
      assert conn.resp_body =~ "Host"
    end
  end

  # Plug's test adapter cannot carry a Host header, so the header path is
  # exercised on the plug itself with a hand-built conn.
  describe "with a real Host header" do
    defp with_header(values) do
      conn = Plug.Test.conn(:get, "/")
      conn = %{conn | req_headers: Enum.map(values, &{"host", &1})}
      ClankHubWeb.Plugs.HostCheck.call(conn, [])
    end

    test "the header decides, whatever the conn says" do
      refute with_header(["127.0.0.1:4002"]).halted
      refute with_header(["localhost:4002"]).halted
      assert with_header(["evil.example:4002"]).status == 403
      assert with_header(["127.0.0.1"]).status == 403
    end

    test "a repeated Host header is rejected" do
      assert with_header(["127.0.0.1:4002", "evil.example"]).status == 403
    end
  end

  test "static files are behind the check too", %{conn: conn} do
    assert conn |> local("evil.example:4002") |> get("/favicon.svg") |> Map.fetch!(:status) == 403
    assert conn |> get("/favicon.svg") |> Map.fetch!(:status) == 200
  end
end
