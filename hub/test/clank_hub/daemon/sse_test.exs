defmodule ClankHub.Daemon.SSETest do
  use ExUnit.Case, async: true

  alias ClankHub.Daemon.SSE

  defp feed_all(chunks) do
    Enum.reduce(chunks, {[], SSE.new()}, fn chunk, {events, parser} ->
      {new, parser} = SSE.feed(parser, chunk)
      {events ++ new, parser}
    end)
  end

  test "parses an event with id, name and data" do
    {events, _} = SSE.feed(SSE.new(), "id: 7\nevent: gate\ndata: {\"ok\":true}\n\n")
    assert events == [%{id: "7", event: "gate", data: ~s({"ok":true})}]
  end

  test "joins multi-line data with newlines" do
    {events, _} =
      SSE.feed(SSE.new(), "event: notice\ndata: one\ndata: two\ndata:\ndata: four\n\n")

    assert [%{event: "notice", data: "one\ntwo\n\nfour"}] = events
  end

  test "an event split across chunks at every byte parses the same" do
    stream =
      "id: 1\nevent: unit.phase\ndata: {\"phase\":\"a\"}\n\nid: 2\nevent: idle\ndata: {}\n\n"

    {whole, _} = SSE.feed(SSE.new(), stream)
    {split, _} = stream |> String.graphemes() |> feed_all()

    assert length(whole) == 2
    assert split == whole
  end

  test "holds a partial event until its blank line arrives" do
    {events, parser} = SSE.feed(SSE.new(), "id: 3\nevent: gate\ndata: {\"ok\"")
    assert events == []
    {events, parser} = SSE.feed(parser, ":false}\n")
    assert events == []
    {events, _} = SSE.feed(parser, "\n")
    assert events == [%{id: "3", event: "gate", data: ~s({"ok":false})}]
  end

  test "ignores comment lines, including the keepalive" do
    {events, _} =
      feed_all([": keepalive\n\n", ": keepalive\n", "\n", "event: idle\n: mid\ndata: {}\n\n"])

    assert events == [%{id: nil, event: "idle", data: "{}"}]
  end

  test "the last id carries over to events that send none" do
    {events, _} = SSE.feed(SSE.new(), "id: 9\nevent: a\ndata: 1\n\nevent: b\ndata: 2\n\n")
    assert Enum.map(events, & &1.id) == ["9", "9"]
  end

  test "an event without data is not dispatched, and its name does not leak" do
    {events, _} = SSE.feed(SSE.new(), "event: ghost\n\ndata: x\n\n")
    assert events == [%{id: nil, event: "message", data: "x"}]
  end

  test "accepts CRLF and CR line endings, even when CRLF is split across chunks" do
    {events, _} =
      feed_all([
        "id: 1\r\nevent: gate\r",
        "\ndata: {}\r\n\r",
        "\n",
        "event: idle\rdata: {}\r\r",
        ": next\n"
      ])

    assert events == [
             %{id: "1", event: "gate", data: "{}"},
             %{id: "1", event: "idle", data: "{}"}
           ]
  end

  test "a trailing CR is held back until the next byte shows whether it was CRLF" do
    {events, parser} = SSE.feed(SSE.new(), "data: x\r\n\r")
    assert events == []
    {events, _} = SSE.feed(parser, "\n")
    assert [%{data: "x"}] = events
  end

  test "field values keep everything after the first colon and lose one leading space" do
    {events, _} = SSE.feed(SSE.new(), "data:  a: b\ndata:no-space\nunknown: x\n\n")
    assert [%{data: " a: b\nno-space"}] = events
  end
end
