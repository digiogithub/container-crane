---
type: comment
item: CRANE-US-0037
author: jose-f-rives-lirola
author_name: Jose F. Rives Lirola
author_email: jose@digio.es
created: 2026-12-14T14:10:31Z
kind: comment
---

Done in f02f833 for Docker agents: P-256 signature, AGENT_SECRET, cert pinning (TOFU on create / first contact). Contract-tested locally against agent 2.27.9 (accept, AGENT_SECRET, 403 on wrong secret). Pending: X-PortainerAgent-Target multi-node, Kubernetes agent, compose stacks via agent.
