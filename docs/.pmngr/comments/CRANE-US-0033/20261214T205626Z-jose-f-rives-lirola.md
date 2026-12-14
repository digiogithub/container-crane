---
type: comment
item: CRANE-US-0033
author: jose-f-rives-lirola
author_name: Jose F. Rives Lirola
author_email: jose@digio.es
created: 2026-12-14T20:56:26Z
kind: comment
---

Done with OpenTofu (José, 2026-12-14): scripts/tofu-smoke.sh + scripts/tofu-smoke/main.tf, provider portainer/portainer 3.1.2. Core and SMOKE_DOCKER=1 variants pass (apply, empty plan, destroy). Fixed on the way: null lists in compat input, /api/motd Hash as string, TLS flag ignored for unix:// Docker environments.
