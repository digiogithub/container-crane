---
type: comment
item: CRANE-US-0073
author: jose-f-rives-lirola
author_name: Jose F. Rives Lirola
author_email: jose@digio.es
created: 2026-12-14T19:56:01Z
kind: comment
---

Gap found comparing the reference 2.45.5 spec with our router (2026-12-14). 14 routes: Git sources as stored objects (CRUD, access control, connection test, summary), workflows derived from the stacks/apps that use a source (list, get, summary), and POST /gitops/repo/file/preview. Our Git stacks keep their repository settings per stack; this needs a sources table, migration of existing per-stack Git settings into sources, and workflows as a view over stacks. Not started.
