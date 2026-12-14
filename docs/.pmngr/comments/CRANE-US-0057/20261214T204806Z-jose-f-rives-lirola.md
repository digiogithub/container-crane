---
type: comment
item: CRANE-US-0057
author: jose-f-rives-lirola
author_name: Jose F. Rives Lirola
author_email: jose@digio.es
created: 2026-12-14T20:48:06Z
kind: comment
---

Implemented (José asked to build it despite being outside the CE surface). Protocol observed from the agent image plus a prose description of its public code; ADR 0010 amendment. Snapshots (full + RFC 6902 patches checked by FNV-1a), queued container/image/volume commands, Docker API served from the snapshot. Tests: edge_async::async_agent_snapshots_and_commands, tests/edge_agent.rs::real_async_edge_agent (real agent 2.27.9, passed).
