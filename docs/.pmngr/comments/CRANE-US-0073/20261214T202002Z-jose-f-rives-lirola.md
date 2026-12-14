---
type: comment
item: CRANE-US-0073
author: jose-f-rives-lirola
author_name: Jose F. Rives Lirola
author_email: jose@digio.es
created: 2026-12-14T20:20:02Z
kind: comment
---

Implemented in 9a71096 per ADR 0017: stored sources (encrypted credentials, access, ls-remote health check on write/test/interval), workflows as a view over Git stacks linked by normalised URL, implicit sources for existing Git stack repositories, file preview. Test tests/gitops.rs (local dumb-HTTP repo with basic auth). Not covered: edge stack workflows (edge stacks have no Git source here).
