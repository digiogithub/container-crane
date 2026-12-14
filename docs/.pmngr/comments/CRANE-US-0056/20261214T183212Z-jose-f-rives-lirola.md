---
type: comment
item: CRANE-US-0056
author: jose-f-rives-lirola
author_name: Jose F. Rives Lirola
author_email: jose@digio.es
created: 2026-12-14T18:32:12Z
kind: comment
---

Merged on main (a4ef344..a0112c2, README in the next commit). Two independent security reviews: all findings fixed (EdgeID pinned at creation and admin-only, single-use expiring tunnel credentials, one session per environment, pre-auth deadline until 101, connection caps 256 / 8 per address or IPv6 /64 until Open, rekey backpressure, window ceiling, drop guard). The agent verifies signatures on tunnelled requests (unsigned /info -> 403), documented in ADR 0010. Verified: gates, real portainer/agent:2.27.9 edge test with exec console through the tunnel, browser check (modal, heartbeat, tunnel active, containers). Open: edge stacks/jobs/groups and global-key onboarding (not in scope); idle close counts traffic only.
