# Third-party software in a clank@home download

The source in this repository is licensed MIT OR Apache-2.0 (see `LICENSE`). A download from the releases page also contains other people's software, built in. This file says what, and under which licence. The Apache-2.0 text is in `LICENSE-APACHE` and the MIT text in `LICENSE-MIT`.

## In `clank`

The Rust crates it is built from, each under MIT, Apache-2.0, or both. `Cargo.lock` lists them.

## In `hub/`, the web interface

| What | Licence | Where from |
| --- | --- | --- |
| Erlang/OTP runtime (`hub/erts-*`, and the OTP applications under `hub/lib`) | Apache-2.0 | https://www.erlang.org |
| Elixir (`hub/lib/elixir-*` and its companions) | Apache-2.0 | https://elixir-lang.org |
| OpenSSL's `libcrypto`, on macOS and Linux (`hub/lib/crypto-*/priv/lib/`) | Apache-2.0 | https://www.openssl.org |
| Phoenix, Phoenix LiveView, Phoenix HTML, Phoenix PubSub, Phoenix Template | MIT | https://www.phoenixframework.org |
| Bandit, Thousand Island, WebSock, WebSock Adapter | MIT | https://hex.pm |
| Plug, Plug.Crypto, Req, Finch, Mint, HPAX, Jason, MIME, Telemetry, Telemetry Metrics, Telemetry Poller, NimbleOptions, NimblePool, EarmarkParser | Apache-2.0 | https://hex.pm |
| Tailwind CSS and daisyUI, as compiled stylesheet output (`hub/lib/clank_hub-*/priv/static/assets`) | MIT | https://tailwindcss.com, https://daisyui.com |
| Heroicons, as inline icons in that stylesheet | MIT | https://heroicons.com |

`hub/mix.lock` in the repository lists the exact version of each Elixir package.

The bundled `libcrypto` is the build machine's copy at the time of the release. A security fix to OpenSSL reaches a download only through a new clank release. The web interface listens on the loopback interface only and makes no outbound TLS connections.
