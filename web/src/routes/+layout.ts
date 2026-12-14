// Pure SPA (ADR 0003): no server rendering, no prerendering; adapter-static writes
// the index.html fallback and the Rust server serves it for every UI path.
export const ssr = false;
export const prerender = false;
export const trailingSlash = 'never';
