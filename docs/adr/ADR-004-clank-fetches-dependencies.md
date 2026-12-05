# ADR-004: Clank fetches dependencies; the agent never has a network

**Status:** Accepted (2026-12-05)

## Context

A project's build needs its dependencies, and downloading them needs a network. Until now the agent ran the project's `setup` inside its own sandbox, with the package registries reachable. That had three costs:

- The agent, which reads untrusted issue text, had a network destination it could write to.
- Codex's sandbox has no per-host allowlist, so projects that download anything could not be worked under Codex.
- The checks were re-run in the checkout the agent had built in, so build output or installed dependencies the agent had altered could make a failing check pass.

## Decision

A unit runs a project's commands in three steps, the first and last by clank in its own sandbox.

1. **Fetch.** Clank runs `setup` with no agent present. The sandbox can write to the checkout and to a cache directory kept for that project. Its only way out is a proxy clank starts for the step, which tunnels HTTPS to the hosts the project asked for and the donor allows.
2. **Work.** The agent runs with no network. Build tools are pointed at the cache, which the agent's sandbox cannot write.
3. **Rebuild.** For a fix, clank removes everything git does not track, runs `setup` again with no network against a throwaway copy of the cache, and runs the checks.

On macOS the sandbox profile permits the proxy's loopback port and no other destination. On Linux the sandbox has an empty network namespace, so the proxy listens on a Unix socket in the scratch directory and clank runs a relay inside the sandbox that forwards a loopback port to it.

Where clank has no sandbox it can use, the old behaviour remains: the agent runs `setup` with the allowed hosts reachable, and nothing is rebuilt.

## Consequences

- The agent has no exfiltration path but its own answer.
- A setup failure costs no subscription, and its message names the hosts that were refused.
- Manifests must download everything in `setup`. A check that fetches on first use now fails. `clank manifest try` exists so maintainers find this out themselves.
- Every fix pays for a full build from clean. `sandbox.verify_timeout_minutes` defaults to 30 for that reason.
- The rebuild gets a copy of the cache because some tools (Hex) write to it even offline. The copy is cheap only on filesystems that share file contents between copies.
- The proxy is allowlisted by host name and tunnels HTTPS only. Plain HTTP and SSH are refused.
- Sandboxed commands may listen on loopback (Mix takes its build lock that way). Connecting to loopback on macOS is the donor's choice, `sandbox.loopback`, because it cannot be limited to ports the sandbox itself opened.
