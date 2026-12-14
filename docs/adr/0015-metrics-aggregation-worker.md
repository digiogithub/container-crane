# 0015 — Usage metrics: TypeScript aggregation in a web worker

Status: Accepted (2026-12-14). Amends [0004](0004-wasm-workers.md) for its `metrics` module only.

## Context

Kubernetes CPU and memory charts read metrics-server (`metrics.k8s.io/v1beta1`) through
the existing Kubernetes proxy, polling every 5 s while a page is open. Each poll yields
one listing (nodes, the pods of a namespace or of the cluster, or one pod) that has to be
parsed (quantities such as `250m`, `1234567n`, `128Mi`), kept in a rolling window, summed
per namespace, application and cluster, and downsampled per series for drawing.

ADR 0004 placed "downsampling (LTTB) and windowed aggregation" in `crane-wasm`. The data
here is small: a listing is at most a few thousand objects, the window holds one point
per metrics-server scrape (15 s or more) for 15 minutes, and a chart asks for a few
series of a few hundred points.

## Decision

- The aggregation is TypeScript (`web/src/lib/metrics.ts`, pure, unit-tested with
  vitest) running in its own module worker (`web/src/lib/workers/metrics.worker.ts`,
  `comlink`), not in `crane-wasm`. The main thread fetches through the shared HTTP
  client (session expiry, proxy, errors) and hands the response text to the worker,
  which parses it; downsampled series come back as transferred `Float64Array`s.
- Samples are stamped with the scrape time metrics-server reports (`timestamp`), so
  polling faster than its resolution adds no duplicate points.
- One shared worker per tab keeps the history while the user moves between pages of the
  same environment; it is reset when the environment changes.
- Missing metrics-server is detected with a discovery GET on
  `/apis/metrics.k8s.io/v1beta1` (404: not installed, 503: not answering), so a 404 for
  a single pod that has not been scraped yet is not mistaken for a missing API.

## Alternatives

- Rust in `crane-wasm`, as ADR 0004 planned: the work per poll is a JSON parse plus a
  few thousand additions. Crossing the WASM boundary needs the same JSON text in and
  JSON (or copied arrays) out, so it would add a build dependency to the feature without
  making the main thread do less; the worker already keeps it off the main thread.
- Server-side aggregation: would need per-user scoping and state on the server for data
  only an open page uses.

## Consequences

- If usage history grows (longer windows, Prometheus-sized data), move `MetricsStore`
  to `crane-wasm` behind the same worker API; pages do not change.
- Users restricted to namespaces get node metrics (cluster-info reads) and pod metrics
  of their namespaces only, through the proxy's existing scoping (ADR 0007).
