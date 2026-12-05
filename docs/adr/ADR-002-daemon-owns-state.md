# ADR-002: The daemon owns state; every interface is a client of its local API

**Status:** Accepted (2026-12-05)

## Context

Local orchestration needs a long-running process, a command line and a web interface. If each kept its own view of schedules, units and the outbox, they would disagree, and each would need its own path to GitHub and to the donor's credentials.

## Decision

One process, `clank daemon`, owns the schedule, the unit lifecycle and every GitHub write. It serves a local API with an event stream, specified in [`contracts/local-api.md`](../../contracts/local-api.md). The web interface is a client of that API and holds no state. `config.toml` stays the source of truth for settings; the API edits the file in place.

The API listens on loopback only, requires a per-run token found in a private file, and rejects unexpected `Host` headers.

## Consequences

- The web interface is optional, replaceable, and never holds a GitHub or agent credential.
- The contract is written before either side and changes to it are deliberate.
- The command line still reads and writes the home directory directly. Moving it onto the API is future work; until then, the two must agree on the files, which they do because both use the same library.
