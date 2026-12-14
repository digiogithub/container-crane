---
type: comment
item: CRANE-US-0061
author: jose-f-rives-lirola
author_name: Jose F. Rives Lirola
author_email: jose@digio.es
created: 2026-12-14T16:36:39Z
kind: comment
---

2026-12-14: agent as a single-replica Deployment (not DaemonSet: the k8s agent reaches nodes through the API), agent-only install with server.enabled=false; verified with helm install on k3s + kube_agent test, with/without AGENT_SECRET.
