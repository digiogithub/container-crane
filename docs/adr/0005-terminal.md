# 0005 — Terminal emulator: xterm.js by default, ghostty-web behind an adapter

Status: Accepted (2026-12-14) — revisit when ghostty-web reaches 1.0

## Context

We need a terminal for container exec/attach, pod exec, the web kubectl shell and log
viewing. The brief names **ghostty-web** (libghostty-vt compiled to WASM with an
xterm.js-compatible API) as first choice and xterm.js as fallback, following Pando
(web UI uses `@xterm/xterm` + fit addon in `web-ui/src/components/terminal/`; desktop uses
libghostty-vt).

Findings (2026-12-14):
- `ghostty-web` (github.com/coder/ghostty-web, MIT) 0.4.0, pre-1.0, frequent `-next`
  builds; ~423 KB WASM; API is xterm-compatible except `await init()` before
  `new Terminal()`; has FitAddon and link providers, **no search or WebGL addons**
  (Canvas 2D renderer). Open issues hit interactive shells directly: Ctrl+Shift+C sends
  ^C (#204), Alt+key without ESC prefix (#203), use-after-free OOB (#210), resize hang
  with OSC 8 links (#240), `write('')` throws (#199), constant repaint (#208).
- libghostty-vt reached a stable C ABI 1.0 (2026-11, unverified); an official WASM
  distribution does not exist yet.
- `@xterm/xterm` 6.0 is stable with fit, web-links, search and WebGL addons.

## Decision

- A thin `Terminal` adapter interface in the UI (`web/src/lib/terminal/`) with two
  implementations: **xterm.js 6** (default) and **ghostty-web** (selectable per user in
  settings → "Experimental terminal engine", lazy-loaded).
- The adapter covers: create/open/dispose, write (string/Uint8Array), onData, onResize,
  fit, theme, font, search (xterm only; ghostty falls back to the log viewer search),
  clickable links, copy/paste handling.
- Transport: websocket binary frames carrying raw bytes (stdin/stdout), a JSON control
  message for resize; the server bridges to Docker exec/attach or Kubernetes exec.
- Default flips to ghostty-web when it reaches 1.0 (or ships on the official libghostty
  WASM build) and the keyboard/clipboard issues above are closed — tracked as a story.

## Alternatives

- ghostty-web only: rejected for now; keyboard and clipboard bugs break shells.
- xterm.js only: loses the path to libghostty's better VT fidelity; the adapter is cheap.

## Consequences

- Both engines are tested with the same e2e suite (Playwright: type, resize, paste, Ctrl
  keys, Unicode, 256-colour output).
