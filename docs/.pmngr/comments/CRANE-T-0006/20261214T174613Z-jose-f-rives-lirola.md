---
type: comment
item: CRANE-T-0006
author: jose-f-rives-lirola
author_name: Jose F. Rives Lirola
author_email: jose@digio.es
created: 2026-12-14T17:46:13Z
kind: comment
---

Done: TS fallback for the log worker (parity tests against the WASM build in vitest), incremental search (searchFrom in crane-wasm + logs-search.ts). Boundary tests are vitest initSync tests instead of wasm-bindgen-test (no headless browser); ADR 0004 amended.
