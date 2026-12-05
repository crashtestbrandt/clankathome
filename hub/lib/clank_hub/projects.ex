defmodule ClankHub.Projects do
  @moduledoc """
  The donor's projects and the work each offers right now. The daemon asks
  GitHub, so this can take several seconds; call it from an async assign.
  """

  alias ClankHub.Daemon

  def list, do: Daemon.projects()
end
