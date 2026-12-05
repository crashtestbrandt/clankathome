defmodule ClankHub.Outbox do
  @moduledoc """
  Finished work, held until the donor approves posting it.

  Entry fields `title`, `item_title`, `body` and `patch` are written by an
  agent and are untrusted; see `ClankHub.Markdown` and `ClankHub.Diff`.
  """

  alias ClankHub.Daemon

  @doc "Entries without their bodies, oldest first. `state` is `\"pending\"` or `\"all\"`."
  def list(state \\ "pending") when state in ["pending", "all"], do: Daemon.outbox(state)

  @doc "One entry in full."
  def get(id) when is_binary(id), do: Daemon.outbox_entry(id)

  @doc "Posts a pending entry. A 409 carries a message fit to show."
  def submit(id) when is_binary(id), do: Daemon.submit(id)

  @doc "Drops an entry and releases its claim."
  def discard(id) when is_binary(id), do: Daemon.discard(id)

  @doc "Whether an entry can still be submitted or discarded."
  def actionable?(%{"state" => state}), do: state in ["pending", "dry-run"]
  def actionable?(_), do: false

  @doc "Only pending entries can be posted; a dry-run entry can only be discarded."
  def submittable?(%{"state" => "pending"}), do: true
  def submittable?(_), do: false
end
