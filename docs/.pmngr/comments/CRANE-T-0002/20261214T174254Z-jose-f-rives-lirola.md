---
type: comment
item: CRANE-T-0002
author: jose-f-rives-lirola
author_name: Jose F. Rives Lirola
author_email: jose@digio.es
created: 2026-12-14T17:42:54Z
kind: comment
---

Done with k3s in Docker instead of k3d (not installed): scripts/chart-install-test.sh. It found a real bug: toggling rbac.minimal on upgrade failed (ClusterRoleBinding roleRef is immutable); fixed by naming the minimal binding -minimal.
