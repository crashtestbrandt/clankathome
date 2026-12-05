import Config

config :clank_hub, :daemon, ClankHub.Daemon.Fake

config :clank_hub, ClankHubWeb.Endpoint,
  http: [ip: {127, 0, 0, 1}, port: 4002],
  url: [host: "127.0.0.1", port: 4002],
  secret_key_base: "2/axAGtiuO2zwu1RP4OyIF8bnKMxvEa2tgcALUsenFu6Hz4bcIcZkzmJW44EfNn+",
  server: false

config :logger, level: :warning

config :phoenix, :plug_init_mode, :runtime

config :phoenix_live_view,
  enable_expensive_runtime_checks: true

config :phoenix,
  sort_verified_routes_query_params: true

config :clank_hub, :env, :test
