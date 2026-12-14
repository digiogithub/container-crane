---
type: comment
item: CRANE-US-0030
author: jose-f-rives-lirola
author_name: Jose F. Rives Lirola
author_email: jose@digio.es
created: 2026-12-14T13:54:45Z
kind: comment
---

Install test done 2026-12-14 on a throwaway k3s v1.33.6 container (k3d is not installed; k3s-in-Docker is equivalent): image imported into containerd, helm install --wait, setup token from logs, admin init, kubernetes_local environment through the chart ServiceAccount, snapshot, namespace list, UI served, data persisted across pod restart, PVC kept on uninstall.
