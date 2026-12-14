/// <reference lib="webworker" />
// Log processing worker (ADR 0004): owns a crane-wasm LogBuffer so the main thread
// only holds the visible window of lines. When the WASM module cannot be loaded it
// falls back to the TypeScript twins in logs-fallback.ts (same results, slower, and a
// smaller line limit).
import * as Comlink from 'comlink';
import init, { LogBuffer, StreamDecoder } from '#lib/wasm/pkg/crane_wasm.js';
import { JsLogBuffer, JsStreamDecoder } from './logs-fallback.ts';
import { incremental, type LastSearch } from './logs-search.ts';

export interface SearchQuery {
	text: string;
	regex: boolean;
	caseSensitive: boolean;
	/** `error` | `warn` | `info` | `debug` or empty for all levels. */
	level: string;
}

export interface SearchResult {
	/** Matching line indices (transferred, not copied). */
	indices: Uint32Array;
	total: number;
	dropped: number;
	error: string | null;
	elapsedMs: number;
}

export interface WindowLines {
	lines: string[];
	levels: Uint8Array;
}

/** How byte chunks are framed: Docker multiplexed (`docker`), plain (`raw`) or detected (`auto`). */
export type Framing = 'auto' | 'raw' | 'docker';

/** Which implementation runs: the WASM module or the TypeScript fallback. */
export type LogEngine = 'wasm' | 'js';

/** Line limit of the fallback (plain JS strings cost more memory than the WASM buffer). */
export const FALLBACK_MAX_LINES = 200_000;

let buffer: LogBuffer | JsLogBuffer | null = null;
let decoder: StreamDecoder | JsStreamDecoder | null = null;
let framing: Framing = 'auto';
let engine: LogEngine | null = null;

let last: LastSearch | null = null;


function requireBuffer(): LogBuffer | JsLogBuffer {
	if (!buffer) throw new Error('log worker not initialised');
	return buffer;
}

const api = {
	/** Creates the buffer; returns the engine in use (WASM unless it failed to load). */
	async init(maxLines: number): Promise<LogEngine> {
		if (engine === null) {
			try {
				await init();
				engine = 'wasm';
			} catch (e) {
				console.warn('crane-wasm unavailable, using the JavaScript log engine', e);
				engine = 'js';
			}
		}
		buffer?.free();
		last = null;
		buffer = engine === 'wasm' ? new LogBuffer(maxLines) : new JsLogBuffer(Math.min(maxLines, FALLBACK_MAX_LINES));
		return engine;
	},
	/** Sets the framing of byte chunks (resets any partially decoded input). */
	setFraming(next: Framing): void {
		framing = next;
		decoder?.free();
		decoder = null;
	},
	/** Decodes a byte chunk (Docker frames, UTF-8) and appends it; returns the number of stored lines. */
	pushBytes(chunk: Uint8Array): number {
		const b = requireBuffer();
		decoder ??= engine === 'wasm' ? new StreamDecoder(framing) : new JsStreamDecoder(framing);
		const text = decoder.push(chunk);
		if (text) b.push(text);
		return b.len();
	},
	/** Appends a chunk; returns the number of stored lines. */
	push(chunk: string): number {
		const b = requireBuffer();
		b.push(chunk);
		return b.len();
	},
	flush(): number {
		const b = requireBuffer();
		b.flush();
		return b.len();
	},
	clear(): void {
		last = null;
		requireBuffer().clear();
	},
	/** Ends the byte stream: commits held-back text and the last partial line. */
	end(): number {
		const b = requireBuffer();
		if (decoder) {
			const rest = decoder.finish();
			if (rest) b.push(rest);
			decoder.free();
			decoder = null;
		}
		b.flush();
		return b.len();
	},
	search(query: SearchQuery): SearchResult {
		const b = requireBuffer();
		const started = performance.now();
		let indices: Uint32Array;
		let error: string | null = null;
		const key = JSON.stringify([query.text, query.regex, query.caseSensitive, query.level]);
		const len = b.len();
		const dropped = Number(b.dropped());
		const from = (start: number) => b.searchFrom(query.text, query.regex, query.caseSensitive, query.level, start);
		try {
			indices = (last?.key === key && incremental(last, len, dropped, from)) || from(0);
			last = { key, indices: indices.slice(), len, dropped };
		} catch (e) {
			indices = new Uint32Array(0);
			error = e instanceof Error ? e.message : String(e);
			last = null;
		}
		const result: SearchResult = { indices, total: len, dropped, error, elapsedMs: performance.now() - started };
		return Comlink.transfer(result, [indices.buffer as ArrayBuffer]);
	},
	/** Plain (ANSI-stripped) text and levels for the given line indices. */
	linesAt(indices: Uint32Array): WindowLines {
		const b = requireBuffer();
		return { lines: b.linesAt(indices, true), levels: b.levelsAt(indices) };
	}
};

export type LogWorkerApi = typeof api;

Comlink.expose(api);
