---
type: comment
item: CRANE-US-0032
author: jose-f-rives-lirola
author_name: Jose F. Rives Lirola
author_email: jose@digio.es
created: 2026-12-14T20:09:10Z
kind: comment
---

2026-12-14 (994544f, 7bb6dec): security fix — the Docker proxy passed the agent file API (/browse/*) with only the generic method permission (read access could list/download host files through an agent); now follows the reference's volume-browser / host-management rules. Added GET endpoints/{id}/dockerhub/{registryId}. Route diff against the reference 2.45.5 now leaves only GitOps (CRANE-US-0073) and the three documented by-design omissions.
