defmodule ClankHub.Daemon.SSE do
  @moduledoc """
  An incremental parser for `text/event-stream`, as much of it as the daemon
  uses: `id`, `event` and `data` fields, comment lines, and events ended by a
  blank line. Chunks may split anywhere, including inside a line ending.

      {events, parser} = SSE.feed(SSE.new(), chunk)

  Each event is `%{id: String.t() | nil, event: String.t(), data: String.t()}`.
  Decoding `data` is the caller's job.
  """

  defstruct buffer: "", id: nil, event: nil, data: []

  @type t :: %__MODULE__{}
  @type event :: %{id: String.t() | nil, event: String.t(), data: String.t()}

  @spec new() :: t()
  def new, do: %__MODULE__{}

  @spec feed(t(), binary()) :: {[event()], t()}
  def feed(%__MODULE__{} = parser, chunk) when is_binary(chunk) do
    {lines, rest} = split_lines(parser.buffer <> chunk)

    {events, parser} =
      Enum.reduce(lines, {[], %{parser | buffer: rest}}, fn line, {events, parser} ->
        case line(parser, line) do
          {:emit, event, parser} -> {[event | events], parser}
          {:cont, parser} -> {events, parser}
        end
      end)

    {Enum.reverse(events), parser}
  end

  # Lines end with \n, \r\n or \r. A trailing \r is held back: the \n of a
  # split \r\n may arrive in the next chunk.
  defp split_lines(buffer), do: split_lines(buffer, [])

  defp split_lines(buffer, acc) do
    case :binary.match(buffer, ["\r\n", "\n", "\r"]) do
      :nomatch ->
        {Enum.reverse(acc), buffer}

      {pos, 1} when pos == byte_size(buffer) - 1 and binary_part(buffer, pos, 1) == "\r" ->
        {Enum.reverse(acc), buffer}

      {pos, len} ->
        line = binary_part(buffer, 0, pos)
        rest = binary_part(buffer, pos + len, byte_size(buffer) - pos - len)
        split_lines(rest, [line | acc])
    end
  end

  # A blank line dispatches the event, if it has any data.
  defp line(%{data: []} = parser, ""), do: {:cont, %{parser | event: nil}}

  defp line(parser, "") do
    event = %{
      id: parser.id,
      event: parser.event || "message",
      data: parser.data |> Enum.reverse() |> Enum.join("\n")
    }

    # The last id persists across events, per the specification.
    {:emit, event, %{parser | event: nil, data: []}}
  end

  defp line(parser, ":" <> _comment), do: {:cont, parser}

  defp line(parser, line) do
    {field, value} =
      case String.split(line, ":", parts: 2) do
        [field, " " <> value] -> {field, value}
        [field, value] -> {field, value}
        [field] -> {field, ""}
      end

    case field do
      "data" ->
        {:cont, %{parser | data: [value | parser.data]}}

      "event" ->
        {:cont, %{parser | event: value}}

      "id" ->
        if String.contains?(value, <<0>>),
          do: {:cont, parser},
          else: {:cont, %{parser | id: value}}

      _ ->
        {:cont, parser}
    end
  end
end
