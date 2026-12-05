# clank@home hub

The web interface for [clank@home](../README.md): review the outbox, watch a unit move through its phases, and edit when and how much clank may work.

It is a Phoenix LiveView application and a client of the `clank` daemon's local API ([`contracts/local-api.md`](../contracts/local-api.md)). It holds no state of its own: no database, no accounts. The same application will later run as the hosted coordinator; today it has only this local mode.

## Run it

A download from the releases page carries this application already built, with its own runtime: `clank up` there needs nothing below. To run it from source you need Elixir 1.17 and Erlang/OTP 27 (`.tool-versions` pins them for asdf).

```sh
clank up
```

That starts the daemon and this application together, runs `mix setup` the first time, and opens the browser already signed in. To run the two halves yourself:

```sh
mix setup            # dependencies and assets, once
clank daemon         # in another terminal
mix phx.server
```

Started that way, the server prints a link:

```
clank@home is ready. Open http://127.0.0.1:4747/?token=…
```

Open that link. It sets a session cookie and removes the token from the address bar. Any other way in shows a page telling you to open the link. The link changes each time the server starts.

| Variable | Default | What it does |
| --- | --- | --- |
| `CLANK_HUB_PORT` | `4747` | Port to listen on. The address is always `127.0.0.1`. |
| `CLANK_HOME` | `~/.clankathome` | Where to find the daemon's `daemon.json`. |
| `CLANK_HUB_FAKE` | unset | `1` uses an in-memory stand-in for the daemon, with example data. `team` does the same with two agents. |
| `SECRET_KEY_BASE` | random per boot | Signs the session cookie. A restart ends every session either way, because the access token changes. |

To look at the interface without a daemon: `CLANK_HUB_FAKE=1 mix phx.server`.

## How it is put together

Layers call downward only. LiveViews call contexts; contexts call `ClankHub.Daemon`; nothing skips a layer.

| Layer | Modules |
| --- | --- |
| Pages | `ClankHubWeb.DashboardLive`, `OutboxLive.Index`, `OutboxLive.Show`, `ScheduleLive`, `ProjectsLive` |
| Shared mount | `ClankHubWeb.LiveGate`: session check, status, event subscription, slow refresh |
| Contexts | `ClankHub.Monitor`, `ClankHub.Outbox`, `ClankHub.Schedule`, `ClankHub.Projects` |
| Daemon client | `ClankHub.Daemon` (behaviour), `Daemon.HTTP` (Req), `Daemon.Fake` (in memory) |
| Events | `ClankHub.Daemon.Stream` holds `GET /v1/events`; `ClankHub.Events` rebroadcasts on PubSub |
| Untrusted text | `ClankHub.Markdown`, `ClankHub.Diff` |

`ClankHub.Daemon.Discovery` reads `daemon.json` on every request and every connection attempt, because the port and token change when the daemon restarts.

## Security

The hub can ask the daemon to post under the donor's GitHub identity, so:

- **Loopback only.** The endpoint binds `127.0.0.1` in every environment (`config/runtime.exs`).
- **Host check.** `ClankHubWeb.Plugs.HostCheck` answers 403 to any request whose `Host` is not `127.0.0.1:<port>` or `localhost:<port>`. It wraps the endpoint, so sockets and static files are behind it too. This defeats DNS rebinding. The LiveView socket also checks `Origin` against the same two values.
- **Session gate.** `ClankHubWeb.Plugs.SessionGate` and `ClankHubWeb.LiveGate` require a session opened with the boot token (`ClankHub.Access`).
- **The daemon's token stays on the server.** It is read from `daemon.json` per request inside `ClankHub.Daemon.HTTP` and is never assigned, logged or rendered.
- **Agent output is untrusted.** Entry bodies, patches, titles and event text were written by an agent reading strangers' issues. Markdown is rendered from an allow-list with every string escaped, raw HTML shown as text, links limited to `http`, `https` and `mailto` with `rel="noopener noreferrer nofollow"`, and images not loaded. Everything else is escaped by the template.
- **Content security policy.** `ClankHubWeb.Plugs.SecurityHeaders` allows only the hub's own scripts and styles, as a second line behind the escaping.

## Check it

```sh
mix format --check-formatted
mix compile --warnings-as-errors
mix test
```

The tests use the fake daemon for pages and a real loopback HTTP server (`test/support/test_daemon.ex`) for the client and the event stream.

Styling is documented in [`STYLE.md`](STYLE.md).
