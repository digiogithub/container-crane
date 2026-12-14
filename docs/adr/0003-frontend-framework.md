# 0003 — Frontend framework: SvelteKit (Svelte 5) SPA + Rust/WASM workers

Status: Accepted (2026-12-14)

## Context

The reference UI mixes AngularJS-era code with React and is slow with large lists. We
need: virtualised tables, command palette, keyboard navigation, live updates, themes,
an installable PWA with an offline shell, Web Workers + WASM for heavy work, a terminal
widget (JS libraries: xterm.js / ghostty-web), a YAML/code editor, and a bundle that
embeds into the Rust binary. Candidates evaluated (versions as of 2026-12-14):

| Criterion | Leptos 0.8 (CSR) | Dioxus 0.7 (web) | SolidJS (Vite SPA) | SvelteKit 3 / Svelte 5 (SPA) |
|---|---|---|---|---|
| Language | Rust end to end | Rust end to end | TypeScript | TypeScript |
| Shared types with backend | native | native | generated (OpenAPI) | generated (OpenAPI) |
| Reactivity / perf | fine-grained, very fast | VDOM, fast | fine-grained, very fast | compiled runes, very fast |
| Initial bundle | WASM ~0.3–1 MB gz (unverified) | similar or larger | ~10–30 KB runtime | ~10–30 KB runtime |
| UI component ecosystem | thin (thaw stalled since 2025-08) | thin | good, but **split**: solid-js 2.0 (2026-11-17) vs 1.9; TanStack Virtual, corvu, SolidStart still 1.x-only; Kobalte 2.x requires 2.0 | good and coherent (bits-ui, TanStack Table/Virtual adapters) |
| Workers | gloo-worker / leptos_workers | manual | standard ES-module workers | standard ES-module workers |
| JS interop (terminal, editor) | hand-written bindings | hand-written bindings | direct | direct |
| PWA | manual SW | manual SW | vite-plugin-pwa 2 | @vite-pwa/sveltekit 2 |
| Dev loop | Rust compile per change | hot-patching | Vite HMR | Vite HMR |
| Hiring/contributors | small pool | small pool | medium | large |

## Decision

- **SvelteKit (Svelte 5 runes) with `adapter-static` in SPA mode** (`ssr = false`,
  `fallback: index.html`), TypeScript strict, Vite, pnpm.
- **Heavy work in Rust compiled to WASM** (`crates/crane-wasm`, ADR 0004) running in
  module Web Workers, called through `comlink`.
- **API types** generated from the server's OpenAPI document (`utoipa` →
  `openapi-typescript` + `openapi-fetch`), checked in CI for drift.
- UI building blocks: headless components (bits-ui) + our own design tokens (CSS
  variables, dark/light/system), TanStack Virtual for virtualised tables, CodeMirror 6
  for YAML/compose editing (lighter than Monaco, good for workers-based linting),
  a command palette (Ctrl/Cmd-K) with a global keyboard shortcut registry.
- PWA via `@vite-pwa/sveltekit` (Workbox): precached app shell, runtime caching only for
  static assets (never API responses with data), update prompt.
- Live updates: SSE for resource lists/events, websockets for terminals and log streams.

## Alternatives

- **Leptos / Dioxus**: attractive "Rust everywhere", but larger initial payload, thin
  component ecosystems, and hand-written bindings for the terminal and editor — the two
  most interaction-heavy widgets. We still get Rust where it pays off (workers).
- **SolidJS**: technically excellent, but its ecosystem is mid-migration to 2.0 (peer
  dependency conflicts across router, Kobalte, TanStack Virtual, SolidStart). Revisit
  when it settles.
- **React**: the reference product's direction; heavier runtime and re-render model for
  large live tables.

## Consequences

- Two languages in the repo (Rust + TypeScript); the boundary is the OpenAPI contract
  and the WASM module interface.
- The built SPA (`web/build`) is embedded in the binary (`memory-serve`/`rust-embed`).
