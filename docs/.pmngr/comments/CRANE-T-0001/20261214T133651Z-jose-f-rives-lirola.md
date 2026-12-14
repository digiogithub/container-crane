---
type: comment
item: CRANE-T-0001
author: jose-f-rives-lirola
author_name: Jose F. Rives Lirola
author_email: jose@digio.es
created: 2026-12-14T13:36:51Z
kind: comment
---

Implemented with axum-server + rustls (aws-lc-rs) + rcgen. Flags: --bind-https, --https-disabled, --tls-cert/--tls-key (instead of --ssl*; the reference's --sslcert/--sslkey aliases can be added in the migration story). Self-signed cert persisted under <data>/certs, key 0600. Manually verified both listeners and graceful shutdown on 2026-12-14.
