# ADR-001: Coordination is GitHub-native first; a coordinator is optional

**Status:** Accepted (2026-12-05)

## Context

Donors' clients must agree on who works which item, and projects must be able to limit how much donated work they receive. A central service does this well but has to be built, hosted, secured and trusted before the first unit of work can run.

## Decision

Clients coordinate through GitHub itself: claims and results are marked comments on the item ([protocol](../protocol.md)). A hosted coordinator is a later, opt-in addition that replaces the claim lifecycle. The manifest format and the client's unit lifecycle are the same in both modes, and GitHub-native mode remains supported permanently.

## Consequences

- The client is useful with no infrastructure, and stays useful if the coordinator is unavailable or a donor declines it.
- Claims add comments to items, two donors can exceed a project's pull request cap by one, and nobody earns credit. The coordinator exists to fix these.
- "Find and claim work" must stay behind one seam in the client so a second implementation can be added.
