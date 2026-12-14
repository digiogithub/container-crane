---
type: comment
item: CRANE-US-0056
author: jose-f-rives-lirola
author_name: Jose F. Rives Lirola
author_email: jose@digio.es
created: 2026-12-14T18:08:10Z
kind: comment
---

First version (f9640c0) works against the real edge agent but was not merged: an independent security review found that the first poll with any EdgeID claims an unassociated environment (then receives signed requests), EdgeID visible to non-admins, reusable tunnel credentials, session takeover, and pre-auth DoS (stalled handlers, no connection cap). Sent back for fixes: EdgeID pinned at creation, admin-only EdgeID, single-use expiring credentials, one session per environment, handshake timeout and connection limits, window enforcement.
