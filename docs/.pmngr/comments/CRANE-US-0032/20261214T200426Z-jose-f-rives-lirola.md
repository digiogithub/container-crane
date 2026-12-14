---
type: comment
item: CRANE-US-0032
author: jose-f-rives-lirola
author_name: Jose F. Rives Lirola
author_email: jose@digio.es
created: 2026-12-14T20:04:26Z
kind: comment
---

2026-12-14 progress (commits efa553f..f99a0b5): storage class / PV / PVC lists and single GETs in the reference's K8s* shapes, body-addressed resize and reclaim policy, storage_classes/delete; jobs and cron_jobs as K8sJob/K8sCronJob (includeCronJobChildren); POST registries/{id}/configure (encrypted management config used by browsing); system/nodes and empty motd; stacks/{id}/associate (400: no orphans exist here); deployments POST/PUT/PATCH from the form model and PVC POST; rollback {revision} body; container gpus. Left out by design (documented in api-coverage): oauth/validate, system/upgrade, pods/{name}/restart (k8s 1.35 alpha). GitOps sources/workflows split into CRANE-US-0073.
