# ADR-005: An agent is a subscription, and each one has its own loop

**Status:** Accepted (2026-12-05)

## Context

The config named one agent. A donor with both a Claude and a Codex subscription could donate from only one, and the only way around it was a second daemon with a second home directory, which shared nothing: not the unit caps, not the outbox, not the project list.

The earlier roadmap ruled out running units in parallel on the grounds that the subscription's rate limit is the bottleneck. That holds for one subscription. Two subscriptions have two rate limits.

## Decision

- **The config names a team.** Each `[agents.<name>]` table is an agent: a kind, a model, a timeout, and an environment. A single `[agent]` table remains valid and is a team of one.
- **An agent is a subscription.** Usage is read and the headroom rule applied per agent. Two agents of one kind must differ in environment, which is how each is pointed at its own login; a config where they would share an account is refused.
- **The daemon runs one loop per agent.** Each loop gates, finds and works on its own, so each subscription is spent as its own usage allows. At most one unit is in progress per agent.
- **Choosing work is serialized.** An agent decides what to work on while holding a lock. Under it, units in progress count against the shared caps, and projects another agent is working are excluded, because two agents would share one checkout and one dependency cache.
- **Shared by all agents:** the unit caps, time windows, pause, project list, outbox and ledger. They describe the donor and the machine, not a subscription.
- **`clank run` stays serial.** It is a foreground command with one line of progress. It gives the agents turns.
- **The local API adds, and removes nothing.** `agents` and `units` appear in the status; the single-agent fields remain and describe the first agent.

## Consequences

- A donor's total spend per day is still bounded by one pair of caps, however many agents there are.
- Two units can now build at once, so a donor's machine does more work. There is no limit on that other than the number of agents.
- An interrupted run can leave one note per agent. Recovery releases all of them, including a note left by a version from before agents had names.
- Agents are read at start. Changing the team needs a restart of the daemon.
- Projects are locked whole. Two agents cannot work two issues of one project at the same time, even where that would be safe.
- Caps per agent do not exist. A donor who wants to spend one subscription faster than another cannot yet say so.
