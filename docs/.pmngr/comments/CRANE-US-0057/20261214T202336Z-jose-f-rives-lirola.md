---
type: comment
item: CRANE-US-0057
author: jose-f-rives-lirola
author_name: Jose F. Rives Lirola
author_email: jose@digio.es
created: 2026-12-14T20:23:36Z
kind: comment
---

Scope check (2026-12-14): the CE 2.45.5 API spec has no /endpoints/edge/async route, only AsyncMode fields in settings and edge environments; async edge is a Business Edition feature. Implementing it would mean deriving the protocol from the agent alone. Left in backlog pending José's decision (recommendation: cancel, out of CE drop-in scope); /edge/async keeps answering 400.
