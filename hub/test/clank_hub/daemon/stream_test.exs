defmodule ClankHub.Daemon.StreamTest do
  use ExUnit.Case, async: false

  import Plug.Conn

  alias ClankHub.{Events, TestDaemon}

  setup do
    Events.reset()
    Events.forget_daemon()
    Events.subscribe()
    :ok
  end

  defp open_stream(conn) do
    conn |> put_resp_content_type("text/event-stream") |> send_chunked(200)
  end

  test "rebroadcasts events, reconnects, and sends Last-Event-ID" do
    test = self()

    TestDaemon.start(fn conn ->
      assert conn.request_path == "/v1/events"
      send(test, {:connected, get_req_header(conn, "last-event-id")})
      conn = open_stream(conn)

      case get_req_header(conn, "last-event-id") do
        [] ->
          # A comment, an event split across two chunks, an unknown type, and
          # data that is not an object. Then the connection drops.
          {:ok, conn} = chunk(conn, ": keepalive\n\nid: 1\nevent: gate\ndata: {\"ok\":true,")

          {:ok, conn} =
            chunk(conn, "\"reason\":\"1/3 units today\",\"ts\":\"2026-12-05T18:20:00Z\"}\n\n")

          {:ok, conn} = chunk(conn, "id: 2\nevent: from.the.future\ndata: {\"x\":1}\n\n")
          {:ok, conn} = chunk(conn, "id: 3\nevent: gate\ndata: [1,2]\n\n")
          conn

        ["3"] ->
          {:ok, conn} = chunk(conn, "id: 4\nevent: resumed\ndata: {}\n\n")
          # Hold the connection open until the test ends.
          receive do
            :never -> conn
          after
            5_000 -> conn
          end
      end
    end)

    start_supervised!({ClankHub.Daemon.Stream, name: :test_stream})

    assert_receive {:connected, []}, 2_000
    assert_receive {:daemon, :up}, 2_000

    assert_receive {:clank_event,
                    %{
                      id: 1,
                      type: "gate",
                      ts: "2026-12-05T18:20:00Z",
                      data: %{"ok" => true, "reason" => "1/3 units today"}
                    }},
                   2_000

    # Unknown types are passed on for consumers to ignore.
    assert_receive {:clank_event, %{id: 2, type: "from.the.future", data: %{"x" => 1}}}, 2_000

    # The stream ended: the daemon is reported down, then the stream comes back.
    assert_receive {:daemon, :down}, 2_000
    assert_receive {:connected, ["3"]}, 3_000
    assert_receive {:daemon, :up}, 2_000
    assert_receive {:clank_event, %{id: 4, type: "resumed"}}, 2_000

    # The event whose data was not an object was skipped.
    refute_received {:clank_event, %{id: 3}}

    assert [%{id: 4}, %{id: 2}, %{id: 1}] = Events.recent()
  end

  test "waits for a daemon that is not there yet, then connects" do
    home = TestDaemon.use_home()
    start_supervised!({ClankHub.Daemon.Stream, name: :test_stream})
    assert_receive {:daemon, :down}, 2_000

    # The daemon appears: same home, a server and its daemon.json.
    test = self()

    server =
      start_supervised!(
        {Bandit,
         plug:
           {TestDaemon.Plug,
            fn conn ->
              send(test, :connected)
              conn = open_stream(conn)

              {:ok, conn} =
                chunk(conn, "id: 1\nevent: idle\ndata: {\"reason\":\"nothing to do\"}\n\n")

              receive do
                :never -> conn
              after
                5_000 -> conn
              end
            end},
         ip: {127, 0, 0, 1},
         port: 0,
         startup_log: false}
      )

    {:ok, {_ip, port}} = ThousandIsland.listener_info(server)
    TestDaemon.write(home, port)

    assert_receive :connected, 8_000
    assert_receive {:daemon, :up}, 2_000
    assert_receive {:clank_event, %{type: "idle"}}, 2_000
  end
end
