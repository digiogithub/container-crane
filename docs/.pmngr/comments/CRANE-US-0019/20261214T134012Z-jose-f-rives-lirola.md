---
type: comment
item: CRANE-US-0019
author: jose-f-rives-lirola
author_name: Jose F. Rives Lirola
author_email: jose@digio.es
created: 2026-12-14T13:40:12Z
kind: comment
---

API-layer enforcement done (2026-12-14): standard users (ownership-bound roles) are limited to granted namespaces plus 'default'; cluster-wide lists of namespaced resources and the namespace list are filtered; cluster-scoped resources other than nodes/storage/ingress classes are closed. Admin API: GET/PUT /api/crane/environments/{id}/namespaces/{ns}/access. Pending: per-user ServiceAccount for the kubectl shell (US-0025).
