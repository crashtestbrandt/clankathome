defmodule ClankHubWeb.GateHTML do
  @moduledoc "The page shown to a browser that has not opened the access link."
  use ClankHubWeb, :html

  embed_templates "gate_html/*"
end
