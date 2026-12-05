# ADR-003: One Phoenix application serves the local interface and the hosted coordinator

**Status:** Accepted (2026-12-05)

## Context

The project needs two web surfaces: a local interface for a donor to schedule, monitor and review work, and a hosted coordinator with dashboards for donors and maintainers. They show much of the same thing. The coordinator's hard problems (leases, timeouts, live state) suit OTP, and its live views suit LiveView.

## Decision

Both are one Phoenix LiveView application, `hub/`, with a mode chosen at start:

- **Local mode** (built first): no database and no accounts. It talks to the daemon's local API on the same machine and binds to loopback.
- **Hosted mode** (later): adds Postgres, accounts and the coordination services.

Conventions follow the owner's reference application: daisyUI themes on warm neutral surfaces, a `STYLE.md` that documents every token, and layer discipline (LiveViews call contexts; contexts call clients).

## Consequences

- Dashboards and components are written once.
- The repository holds two languages. The Rust client never depends on the Elixir application; the dependency runs one way, through the contract.
- Shipping local mode means shipping a BEAM release beside the Rust binary. Each release archive carries one, built per platform; from a source checkout the interface runs with `mix`.
