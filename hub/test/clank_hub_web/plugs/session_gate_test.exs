defmodule ClankHubWeb.Plugs.SessionGateTest do
  use ClankHubWeb.ConnCase, async: false

  alias ClankHub.Access

  @routes ["/", "/outbox", "/outbox/greeter-fix-7-l2dw", "/schedule", "/projects"]

  for path <- @routes do
    test "#{path} without a session shows the locked page", %{conn: conn} do
      conn = get(conn, unquote(path))
      assert conn.status == 403
      assert conn.resp_body =~ "Open the link printed by the server"
      # Nothing from the daemon is on the page.
      refute conn.resp_body =~ "greet prints Helo"
    end
  end

  test "the access link sets the session and redirects without the token", %{conn: conn} do
    conn = get(conn, "/?token=#{Access.token()}")
    assert redirected_to(conn) == "/"
    refute redirected_to(conn) =~ "token"

    # The cookie, carried to the next request, opens the page.
    conn = conn |> recycle() |> local() |> get(~p"/")
    assert html_response(conn, 200) =~ "dashboard"
  end

  test "the token works on any page and keeps the other parameters", %{conn: conn} do
    conn = get(conn, "/outbox?state=all&token=#{Access.token()}")
    assert redirected_to(conn) == "/outbox?state=all"
  end

  test "a wrong token is refused", %{conn: conn} do
    conn = get(conn, "/?token=not-the-token")
    assert conn.status == 403
    assert conn.resp_body =~ "Open the link printed by the server"
  end

  test "a session from another boot is refused", %{conn: conn} do
    conn =
      conn
      |> Plug.Test.init_test_session(%{"clank_gate" => String.duplicate("0", 64)})
      |> get(~p"/")

    assert conn.status == 403
  end

  test "the session cookie holds neither the access token nor the daemon's", %{conn: conn} do
    conn = get(conn, "/?token=#{Access.token()}")
    cookie = conn.resp_cookies["_clank_hub_key"].value
    refute cookie =~ Access.token()
    assert conn.resp_cookies["_clank_hub_key"][:http_only] != false
  end

  test "pages carry a content security policy and are not cached", %{authed: conn} do
    conn = get(conn, ~p"/")
    [policy] = get_resp_header(conn, "content-security-policy")
    assert policy =~ "default-src 'self'"
    assert policy =~ "frame-ancestors 'none'"
    refute policy =~ "script-src 'self' 'unsafe-inline'"
    assert get_resp_header(conn, "cache-control") == ["no-store"]
    assert get_resp_header(conn, "referrer-policy") == ["no-referrer"]
  end

  test "a LiveView mount without the session is halted" do
    socket = %Phoenix.LiveView.Socket{}

    assert {:halt, %{redirected: {:redirect, %{to: "/"}}}} =
             ClankHubWeb.LiveGate.on_mount(:default, %{}, %{}, socket)

    assert {:halt, _} =
             ClankHubWeb.LiveGate.on_mount(:default, %{}, %{"clank_gate" => "forged"}, socket)
  end
end
