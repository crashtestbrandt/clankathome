# General application configuration. Environment files and runtime.exs refine it.
import Config

# Which module answers ClankHub.Daemon calls. `ClankHub.Daemon.HTTP` talks to
# the running `clank daemon`; `ClankHub.Daemon.Fake` is an in-memory stand-in
# (tests, and `CLANK_HUB_FAKE=1`).
config :clank_hub, :daemon, ClankHub.Daemon.HTTP

config :clank_hub, ClankHubWeb.Endpoint,
  url: [host: "127.0.0.1"],
  adapter: Bandit.PhoenixAdapter,
  render_errors: [
    formats: [html: ClankHubWeb.ErrorHTML, json: ClankHubWeb.ErrorJSON],
    layout: false
  ],
  pubsub_server: ClankHub.PubSub,
  live_view: [signing_salt: "4F0XMaFE"]

config :phoenix_live_view,
  # the attribute set on all root tags. Used for Phoenix.LiveView.ColocatedCSS.
  root_tag_attribute: "phx-r"

config :esbuild,
  version: "0.25.4",
  clank_hub: [
    args:
      ~w(js/app.js --bundle --target=es2022 --outdir=../priv/static/assets/js --external:/fonts/* --external:/images/* --alias:@=.),
    cd: Path.expand("../assets", __DIR__),
    env: %{"NODE_PATH" => [Path.expand("../deps", __DIR__), Mix.Project.build_path()]}
  ]

config :tailwind,
  version: "4.3.3",
  clank_hub: [
    args: ~w(
      --input=assets/css/app.css
      --output=priv/static/assets/css/app.css
    ),
    cd: Path.expand("..", __DIR__),
    env: %{"NODE_PATH" => [Path.expand("../deps", __DIR__), Mix.Project.build_path()]}
  ]

config :logger, :default_formatter,
  format: "$time $metadata[$level] $message\n",
  metadata: [:request_id]

config :phoenix, :json_library, Jason

import_config "#{config_env()}.exs"
