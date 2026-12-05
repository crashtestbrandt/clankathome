defmodule ClankHub.DiffTest do
  use ExUnit.Case, async: true

  alias ClankHub.Diff

  @patch """
  diff --git a/greet.sh b/greet.sh
  index 3b18e51..0a0b1c2 100755
  --- a/greet.sh
  +++ b/greet.sh
  @@ -1,3 +1,3 @@
   #!/bin/sh
  -printf 'Helo'
  +printf 'Hello'
   exit 0
  \\ No newline at end of file
  """

  test "types each line and numbers the hunk" do
    %{lines: lines, added: 1, removed: 1, truncated: false} = Diff.parse(@patch)

    assert Enum.map(lines, & &1.type) ==
             [:file, :file, :file, :file, :hunk, :context, :del, :add, :context, :note]

    assert %{type: :del, old: 2, new: nil, text: "-printf 'Helo'"} = Enum.at(lines, 6)
    assert %{type: :add, old: nil, new: 2} = Enum.at(lines, 7)
    assert %{type: :context, old: 3, new: 3} = Enum.at(lines, 8)
  end

  test "--- and +++ inside a hunk are changes, not headers" do
    %{lines: lines} =
      Diff.parse("diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n--- old\n+++ new\n")

    assert Enum.map(lines, & &1.type) == [:file, :file, :file, :hunk, :del, :add]
  end

  test "no patch is no lines" do
    assert %{lines: [], added: 0, removed: 0} = Diff.parse(nil)
  end

  test "a very long patch is cut off and says so" do
    patch = "@@ -1 +1 @@\n" <> String.duplicate("+x\n", 6_000)
    assert %{truncated: true, lines: lines} = Diff.parse(patch)
    assert length(lines) == 5_000
  end
end
