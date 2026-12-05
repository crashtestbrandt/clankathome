import Config

# Local mode serves plain HTTP on loopback, so there is no force_ssl here.
config :clank_hub, ClankHubWeb.Endpoint, cache_static_manifest: "priv/static/cache_manifest.json"

config :logger, level: :info
