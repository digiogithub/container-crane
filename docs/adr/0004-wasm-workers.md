# 0004 — WebAssembly + Web Worker strategy

Status: Accepted (2026-12-14). The `metrics` module is amended by [0015](0015-metrics-aggregation-worker.md).

## Context

Some client work is CPU-heavy and would freeze the UI thread: filtering and searching
large, fast log streams (regex, level detection, ANSI stripping), aggregating metrics
series, diffing manifests/compose files, validating YAML against schemas, parsing large
JSON (inspect outputs, Helm values).

## Decision

- One crate, `crates/crane-wasm` (`cdylib`, `wasm-bindgen`), built with
  `wasm-pack build --target web --release` into `web/src/lib/wasm/pkg` (gitignored),
  `opt-level="z"`, `wasm-opt -Oz`. It depends only on pure crates (`regex`,
  `serde_yaml`/`serde_json`, `similar` for diffs, a JSON Schema validator), never tokio.
- Exposed modules (stable function-level API, plain data across the boundary):
  - `logs`: incremental ring buffer of lines with `push(chunk)`, `filter(query)` →
    matching line indices, ANSI stripping, level detection; keeps up to N MB in WASM
    memory so the main thread only holds the visible window.
  - `yaml`: parse + validate multi-document YAML (Kubernetes/compose schemas bundled),
    returning diagnostics with positions for the editor.
  - `diff`: line/structural diffs for manifests and compose files.
  - `metrics`: downsampling (LTTB) and windowed aggregation for charts (done in a
    TypeScript worker instead, see ADR 0015).
- Workers are ES-module workers (`new Worker(new URL(...), {type: 'module'})`) that
  `await init()` the WASM module once and expose an API via `comlink`; large buffers
  are transferred (`Comlink.transfer`), not copied. A small pool (one per concern) is
  created lazily.
- The same Rust functions are unit-tested natively (`cargo test -p crane-wasm`); the
  boundary is tested from vitest, which loads the built module (`initSync`) and checks the
  bindings, instead of `wasm-bindgen-test` (no headless browser needed).
- Fallback: if WASM fails to load (old browser, a CSP without `wasm-unsafe-eval`), the
  log worker switches to TypeScript twins of `LogBuffer`/`StreamDecoder`
  (`web/src/lib/workers/logs-fallback.ts`) with the same results (checked against the WASM
  build in vitest), a 200k-line limit and a visible "basic mode" notice. Searches repeated
  on a growing buffer only scan the new lines in both engines (`searchFrom`).

## Consequences

- The UI build depends on wasm-pack; the Dockerfile builds WASM before the UI.
- Business rules shared with the server (e.g. YAML validation messages) live in pure
  crates usable from both sides.
