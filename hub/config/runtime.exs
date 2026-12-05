import Config

# Local mode. Everything here applies to dev and prod alike: the hub can post
# under the donor's GitHub identity (through the daemon), so it listens on
# loopback only and never on a public interface.

if System.get_env("PHX_SERVER") do
  config :clank_hub, ClankHubWeb.Endpoint, server: true
end

if System.get_env("CLANK_HUB_FAKE") in ~w(1 true yes team) do
  config :clank_hub, :daemon, ClankHub.Daemon.Fake
end

if config_env() != :test do
  port = String.to_integer(System.get_env("CLANK_HUB_PORT", "4747"))

  config :clank_hub, ClankHubWeb.Endpoint,
    http: [ip: {127, 0, 0, 1}, port: port],
    url: [host: "127.0.0.1", port: port, scheme: "http"],
    # The LiveView socket accepts the same two origins the Host plug accepts.
    check_origin: ["http://127.0.0.1:#{port}", "http://localhost:#{port}"],
    # A fresh secret each boot: sessions end when the server stops, and no
    # secret lives in the repository. SECRET_KEY_BASE overrides it.
    secret_key_base:
      System.get_env("SECRET_KEY_BASE") ||
        Base.encode64(:crypto.strong_rand_bytes(48))
end

if config_env() == :dev do
  config :clank_hub, ClankHubWeb.Endpoint,
    live_reload: [
      web_console_logger: true,
      patterns: [
        ~r"priv/static/(?!uploads/).*\.(js|css|png|jpeg|jpg|gif|svg)$",
        ~r"lib/clank_hub_web/router\.ex$",
        ~r"lib/clank_hub_web/(controllers|live|components)/.*\.(ex|heex)$"
      ]
    ]
end
