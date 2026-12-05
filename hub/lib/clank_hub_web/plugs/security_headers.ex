defmodule ClankHubWeb.Plugs.SecurityHeaders do
  @moduledoc """
  Response headers for every page: a content security policy that allows only
  the hub's own scripts, styles and socket, no framing, no referrer, and no
  caching of pages that show the donor's work.

  The policy is a second line of defence. Untrusted text is escaped where it
  is rendered; if that ever failed, an injected script still would not run.

  The one inline script (the theme switch in the root layout) carries the
  nonce assigned here as `:csp_nonce`.
  """

  @behaviour Plug

  import Plug.Conn

  @impl true
  def init(opts), do: opts

  @impl true
  def call(conn, _opts) do
    nonce = Base.url_encode64(:crypto.strong_rand_bytes(16), padding: false)

    policy =
      Enum.join(
        [
          "default-src 'self'",
          "script-src 'self' 'nonce-#{nonce}'",
          # Meter widths are inline style attributes.
          "style-src 'self' 'unsafe-inline'",
          "img-src 'self' data:",
          "connect-src 'self' ws://#{conn.host}:#{conn.port}",
          "frame-src 'self'",
          "frame-ancestors 'none'",
          "base-uri 'none'",
          "form-action 'self'",
          "object-src 'none'"
        ],
        "; "
      )

    conn
    |> assign(:csp_nonce, nonce)
    |> Phoenix.Controller.put_secure_browser_headers(%{
      "content-security-policy" => policy,
      "referrer-policy" => "no-referrer",
      "x-frame-options" => "DENY",
      "cache-control" => "no-store"
    })
  end
end
