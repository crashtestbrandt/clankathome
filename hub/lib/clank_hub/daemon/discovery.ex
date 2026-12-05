defmodule ClankHub.Daemon.Discovery do
  @moduledoc """
  Finds the running daemon by reading `daemon.json` from `$CLANK_HOME`, or
  `~/.clankathome` when that is unset.

  The file is read on every call. The port and token change whenever the
  daemon restarts, so nothing here is cached.
  """

  @type t :: %{
          port: pos_integer(),
          token: String.t(),
          pid: integer() | nil,
          started: String.t() | nil,
          version: String.t() | nil
        }

  @doc "The directory the daemon keeps its files in."
  @spec home() :: String.t()
  def home do
    case System.get_env("CLANK_HOME") do
      dir when is_binary(dir) and dir != "" -> dir
      _ -> Path.join(System.user_home!(), ".clankathome")
    end
  end

  @spec path() :: String.t()
  def path, do: Path.join(home(), "daemon.json")

  @doc "Reads and validates `daemon.json`. Any failure means the daemon is not running."
  @spec read() :: {:ok, t()} | {:error, :not_running}
  def read do
    with {:ok, raw} <- File.read(path()),
         {:ok, %{"port" => port, "token" => token} = json} <- Jason.decode(raw),
         true <- is_integer(port) and port > 0 and port < 65_536,
         true <- is_binary(token) and token != "" do
      {:ok,
       %{
         port: port,
         token: token,
         pid: json["pid"],
         started: json["started"],
         version: json["version"]
       }}
    else
      _ -> {:error, :not_running}
    end
  end

  @doc "The API root for a discovered daemon. Always loopback."
  @spec base_url(t()) :: String.t()
  def base_url(%{port: port}), do: "http://127.0.0.1:#{port}/v1"
end
