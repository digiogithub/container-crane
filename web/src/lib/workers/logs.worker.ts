/// <reference lib="webworker" />
// Log processing worker (ADR 0004): owns a crane-wasm LogBuffer so the main thread
// only holds the visible window of lines.
import * as Comlink from 'comlink';
import init, { LogBuffer } from '#lib/wasm/pkg/crane_wasm.js';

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

let buffer: LogBuffer | null = null;

function requireBuffer(): LogBuffer {
	if (!buffer) throw new Error('log worker not initialised');
	return buffer;
}

const api = {
	async init(maxLines: number): Promise<void> {
		await init();
		buffer?.free();
		buffer = new LogBuffer(maxLines);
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
		requireBuffer().clear();
	},
	search(query: SearchQuery): SearchResult {
		const b = requireBuffer();
		const started = performance.now();
		let indices: Uint32Array;
		let error: string | null = null;
		try {
			indices = b.search(query.text, query.regex, query.caseSensitive, query.level);
		} catch (e) {
			indices = new Uint32Array(0);
			error = e instanceof Error ? e.message : String(e);
		}
		const result: SearchResult = { indices, total: b.len(), dropped: b.dropped(), error, elapsedMs: performance.now() - started };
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
