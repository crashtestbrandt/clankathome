defmodule ClankHub.Daemon.HTTPTest do
  use ExUnit.Case, async: false

  alias ClankHub.{Contract, TestDaemon}
  alias ClankHub.Daemon.{Error, HTTP}
  alias ClankHub.TestDaemon.Plug, as: Reply

  # Answers each route with the contract's example and tells the test what
  # it was asked.
  defp contract_daemon(test) do
    TestDaemon.start(fn conn ->
      send(
        test,
        {:request, conn.method, conn.request_path, conn.query_string, conn.assigns.raw_body}
      )

      case {conn.method, conn.path_info} do
        {"GET", ["v1", "status"]} ->
          Reply.json(conn, 200, Contract.status())

        {"GET", ["v1", "ledger"]} ->
          Reply.json(conn, 200, Contract.ledger())

        {"GET", ["v1", "outbox"]} ->
          Reply.json(conn, 200, "[" <> Contract.entry() <> "]")

        {"GET", ["v1", "outbox", "abc"]} ->
          Reply.json(conn, 404, Contract.error())

        {"GET", ["v1", "outbox", _id]} ->
          Reply.json(conn, 200, Contract.entry())

        {"POST", ["v1", "outbox", "gone", "submit"]} ->
          Reply.error(conn, 409, "conflict", "the label was removed from #7")

        {"POST", ["v1", "outbox", _id, _action]} ->
          Reply.json(conn, 200, Contract.entry())

        {"POST", ["v1", "pause"]} ->
          Reply.json(conn, 200, %{"until" => nil})

        {"POST", ["v1", "resume"]} ->
          Reply.json(conn, 200, %{"paused" => nil})

        {"POST", ["v1", "wake"]} ->
          Elixir.Plug.Conn.send_resp(conn, 202, "")

        {"GET", ["v1", "config"]} ->
          Reply.json(conn, 200, Contract.config())

        {"PATCH", ["v1", "config"]} ->
          Reply.error(
            conn,
            422,
            "invalid",
            "budget.windows[0]: `25:00-07:00` is not a time window"
          )

        {"GET", ["v1", "projects"]} ->
          Reply.json(conn, 200, Contract.projects())

        _ ->
          Reply.error(conn, 404, "not_found", "no such route")
      end
    end)
  end

  describe "against the contract's examples" do
    setup do
      contract_daemon(self())
      :ok
    end

    test "status" do
      assert {:ok, status} = HTTP.status()
      assert_received {:request, "GET", "/v1/status", "", _}

      assert status["mode"] == "queue"
      assert status["paused"] == nil
      assert status["budget"]["week"] == %{"used" => 4, "max" => 12}
      assert [seven, five] = status["headroom"]["windows"]

      assert seven == %{
               "name" => "seven_day",
               "utilization" => 0.31,
               "elapsed" => 0.69,
               "resets_at" => "2026-12-07T23:00:00Z"
             }

      assert five["elapsed"] == nil
      assert status["unit"]["phase"] == "claude is working on it"
      assert status["outbox"]["pending"] == 2
      assert status["totals"]["agent_seconds"] == 5400
    end

    test "ledger sends the limit" do
      assert {:ok, [row]} = HTTP.ledger(25)
      assert_received {:request, "GET", "/v1/ledger", "limit=25", _}
      assert row["outcome"] == "queued"
      assert row["duration_s"] == 133
    end

    test "outbox sends the state filter" do
      assert {:ok, [entry]} = HTTP.outbox("all")
      assert_received {:request, "GET", "/v1/outbox", "state=all", _}
      assert entry["id"] == "greeter-fix-7-l2dw"
    end

    test "one entry in full" do
      assert {:ok, entry} = HTTP.outbox_entry("greeter-fix-7-l2dw")
      assert entry["body"] == "Fixes #7.\n\n…"
      assert entry["patch"] =~ "diff --git a/greet.sh b/greet.sh"
      assert entry["changes"] == ["greet.sh +1 -1"]
      assert entry["url"] == nil
      assert entry["draft"] == true
    end

    test "an entry id cannot add path segments" do
      assert {:ok, _} = HTTP.outbox_entry("a/../../status?x=1")
      assert_received {:request, "GET", "/v1/outbox/a%2F..%2F..%2Fstatus%3Fx%3D1", "", _}
    end

    test "a 404 becomes an error with the contract's code and message" do
      assert {:error,
              %Error{status: 404, code: "not_found", message: "no outbox entry matches `abc`"}} =
               HTTP.outbox_entry("abc")
    end

    test "submit and discard post to the entry" do
      assert {:ok, %{"id" => "greeter-fix-7-l2dw"}} = HTTP.submit("greeter-fix-7-l2dw")
      assert_received {:request, "POST", "/v1/outbox/greeter-fix-7-l2dw/submit", _, _}
      assert {:ok, _} = HTTP.discard("greeter-fix-7-l2dw")
      assert_received {:request, "POST", "/v1/outbox/greeter-fix-7-l2dw/discard", _, _}
    end

    test "a 409 carries the daemon's message" do
      assert {:error,
              %Error{status: 409, code: "conflict", message: "the label was removed from #7"}} =
               HTTP.submit("gone")
    end

    test "pause sends a duration, or an empty object to pause until resumed" do
      assert {:ok, %{"until" => nil}} = HTTP.pause("2h")
      assert_received {:request, "POST", "/v1/pause", _, body}
      assert Jason.decode!(body) == %{"for" => "2h"}

      assert {:ok, _} = HTTP.pause(nil)
      assert_received {:request, "POST", "/v1/pause", _, body}
      assert Jason.decode!(body) == %{}
    end

    test "resume and wake" do
      assert {:ok, %{"paused" => nil}} = HTTP.resume()
      assert {:ok, _} = HTTP.wake()
      assert_received {:request, "POST", "/v1/wake", _, _}
    end

    test "config" do
      assert {:ok, config} = HTTP.config()
      assert config["path"] == "/Users/ada/.clankathome/config.toml"
      assert config["budget"]["windows"] == ["22:00-07:00"]
      assert config["headroom"]["reserve"] == 0.15
      assert config["project"]["owner/name"]["mode"] == "auto"
    end

    test "a config patch sends only what it is given, and a 422 carries the field" do
      assert {:error, %Error{status: 422, code: "invalid", message: message}} =
               HTTP.patch_config(%{"budget" => %{"windows" => ["25:00-07:00"]}})

      assert message =~ "budget.windows[0]"
      assert_received {:request, "PATCH", "/v1/config", _, body}
      assert Jason.decode!(body) == %{"budget" => %{"windows" => ["25:00-07:00"]}}
    end

    test "projects" do
      assert {:ok, [project]} = HTTP.projects()
      assert project["skipped"] == nil
      assert [%{"number" => 7, "available" => true}] = project["items"]
    end
  end

  describe "finding the daemon" do
    test "no daemon.json means not running" do
      TestDaemon.use_home()
      assert HTTP.status() == {:error, :not_running}
    end

    test "a daemon.json that is not valid means not running" do
      home = TestDaemon.use_home()
      File.write!(Path.join(home, "daemon.json"), "{ not json")
      assert HTTP.status() == {:error, :not_running}

      File.write!(Path.join(home, "daemon.json"), ~s({"port": "x", "token": 1}))
      assert HTTP.status() == {:error, :not_running}
    end

    test "a stale daemon.json with nothing on its port means not running" do
      {:ok, socket} = :gen_tcp.listen(0, ip: {127, 0, 0, 1})
      {:ok, port} = :inet.port(socket)
      :gen_tcp.close(socket)

      home = TestDaemon.use_home()
      TestDaemon.write(home, port)
      assert HTTP.status() == {:error, :not_running}
    end

    test "the file is read on every call, so a new port and token are picked up" do
      test = self()

      port =
        TestDaemon.start(fn conn ->
          send(test, :first) && Reply.json(conn, 200, %{"mode" => "queue"})
        end)

      assert {:ok, %{"mode" => "queue"}} = HTTP.status()
      assert_received :first

      # The token in the file no longer matches: the daemon answers 401.
      TestDaemon.write(System.get_env("CLANK_HOME"), port, %{"token" => "stale"})
      assert {:error, %Error{status: 401, code: "unauthorized"}} = HTTP.status()
    end

    test "sends the Host the daemon requires and the bearer token" do
      test = self()

      TestDaemon.start(fn conn ->
        send(
          test,
          {:headers, Elixir.Plug.Conn.get_req_header(conn, "host"),
           Elixir.Plug.Conn.get_req_header(conn, "authorization"), conn.port}
        )

        Reply.json(conn, 200, %{})
      end)

      assert {:ok, %{}} = HTTP.status()
      assert_received {:headers, [host], ["Bearer test-token"], port}
      assert host == "127.0.0.1:#{port}"
    end

    test "an error body that is not the contract's shape still becomes an error" do
      TestDaemon.start(fn conn -> Elixir.Plug.Conn.send_resp(conn, 500, "boom") end)
      assert {:error, %Error{status: 500, code: "internal"}} = HTTP.status()
    end
  end
end
