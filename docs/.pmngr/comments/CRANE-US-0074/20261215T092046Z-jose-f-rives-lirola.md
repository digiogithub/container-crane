---
type: comment
item: CRANE-US-0074
author: jose-f-rives-lirola
author_name: Jose F. Rives Lirola
author_email: jose@digio.es
created: 2026-12-15T09:20:46Z
kind: comment
---

Reported on dkh: a namespace-restricted user choosing All namespaces (or opening Namespaces) got 502. Filtered lists dropped Content-Length but kept the upstream Transfer-Encoding: chunked, so hyper closed the connection without a reply (Traefik answered 502). The mock API answered with Content-Length, hiding it. Fixed and reproduced/verified on a throwaway k3s.
