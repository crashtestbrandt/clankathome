defmodule ClankHub.Diff do
  @moduledoc """
  Splits a unified diff into typed lines so a template can colour it. The text
  is never interpreted beyond its first characters, and the template escapes
  it like any other string.

  Each line is `%{type, text, old, new}` where `type` is one of `:file`,
  `:hunk`, `:add`, `:del`, `:context` or `:note`, and `old`/`new` are line
  numbers where they apply.
  """

  @max_lines 5_000

  @type line :: %{
          type: :file | :hunk | :add | :del | :context | :note,
          text: String.t(),
          old: pos_integer() | nil,
          new: pos_integer() | nil
        }

  @doc "Returns the lines and whether the patch was cut off at #{@max_lines} lines."
  @spec parse(term()) :: %{
          lines: [line()],
          truncated: boolean(),
          added: integer(),
          removed: integer()
        }
  def parse(patch) when is_binary(patch) do
    all =
      patch |> String.replace("\r\n", "\n") |> String.trim_trailing("\n") |> String.split("\n")

    {kept, rest} = Enum.split(all, @max_lines)

    {lines, _state} = Enum.map_reduce(kept, %{hunk: false, old: nil, new: nil}, &line/2)

    %{
      lines: lines,
      truncated: rest != [],
      added: Enum.count(lines, &(&1.type == :add)),
      removed: Enum.count(lines, &(&1.type == :del))
    }
  end

  def parse(_other), do: %{lines: [], truncated: false, added: 0, removed: 0}

  defp line("diff " <> _ = text, state), do: {plain(:file, text), %{state | hunk: false}}

  defp line("@@" <> _ = text, state) do
    {old, new} =
      case Regex.run(~r/^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/, text) do
        [_, old, new] -> {String.to_integer(old), String.to_integer(new)}
        _ -> {nil, nil}
      end

    {plain(:hunk, text), %{state | hunk: true, old: old, new: new}}
  end

  # Before the first hunk of a file everything is header: index, ---, +++, modes.
  defp line(text, %{hunk: false} = state), do: {plain(:file, text), state}

  defp line("+" <> _ = text, state),
    do: {%{type: :add, text: text, old: nil, new: state.new}, bump(state, :new)}

  defp line("-" <> _ = text, state),
    do: {%{type: :del, text: text, old: state.old, new: nil}, bump(state, :old)}

  defp line("\\" <> _ = text, state), do: {plain(:note, text), state}

  defp line(text, state),
    do:
      {%{type: :context, text: text, old: state.old, new: state.new},
       state |> bump(:old) |> bump(:new)}

  defp plain(type, text), do: %{type: type, text: text, old: nil, new: nil}

  defp bump(state, key), do: Map.update!(state, key, &(&1 && &1 + 1))
end
