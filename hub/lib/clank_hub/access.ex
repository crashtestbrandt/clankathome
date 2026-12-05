defmodule ClankHub.Access do
  @moduledoc """
  The session gate's secret. A random token is made at boot and printed once,
  inside a link. Visiting the link trades the token for a signed session
  cookie; every other request must carry that session.

  The cookie holds a digest of the token, never the token, and a new token is
  made on every boot, so sessions end when the server stops.

  This token is the hub's own. It is unrelated to the daemon's API token,
  which never leaves the server.
  """

  @key {__MODULE__, :token}

  @doc """
  Sets this boot's token. Called once from the application start.

  `clank up` starts the hub and opens the browser itself, so it supplies the
  token in `CLANK_HUB_TOKEN`. Anything shorter than 32 characters is ignored
  and a random token is made, as it is when the hub is started by hand.
  """
  @spec init() :: :ok
  def init do
    token =
      case System.get_env("CLANK_HUB_TOKEN") do
        given when is_binary(given) and byte_size(given) >= 32 -> given
        _ -> Base.url_encode64(:crypto.strong_rand_bytes(32), padding: false)
      end

    :persistent_term.put(@key, token)
  end

  @spec token() :: String.t()
  def token, do: :persistent_term.get(@key)

  @doc "The link to print: the endpoint's address with the token attached."
  @spec url() :: String.t()
  def url, do: ClankHubWeb.Endpoint.url() <> "/?token=" <> token()

  @doc "Constant-time check of a token presented in a link."
  @spec valid_token?(term()) :: boolean()
  def valid_token?(candidate) when is_binary(candidate),
    do: Plug.Crypto.secure_compare(candidate, token())

  def valid_token?(_), do: false

  @doc "The value stored in the session once the token has been presented."
  @spec session_value() :: String.t()
  def session_value, do: Base.encode16(:crypto.hash(:sha256, "clank-hub-session:" <> token()))

  @doc "Whether a session value was issued by this boot."
  @spec valid_session?(term()) :: boolean()
  def valid_session?(value) when is_binary(value),
    do: Plug.Crypto.secure_compare(value, session_value())

  def valid_session?(_), do: false
end
