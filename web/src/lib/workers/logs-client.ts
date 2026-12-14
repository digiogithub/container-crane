import * as Comlink from 'comlink';
import type { LogWorkerApi } from './logs.worker';

export type { Framing, LogEngine, SearchQuery, SearchResult, WindowLines } from './logs.worker';
import type { LogEngine } from './logs.worker';

export interface LogWorker {
	api: Comlink.Remote<LogWorkerApi>;
	/** `js` when the WASM module could not be loaded (fewer lines kept, slower search). */
	engine: LogEngine;
	terminate(): void;
}

/** Starts a log worker with its own WASM LogBuffer of `maxLines` lines. */
export async function startLogWorker(maxLines = 1_000_000): Promise<LogWorker> {
	const worker = new Worker(new URL('./logs.worker.ts', import.meta.url), { type: 'module', name: 'crane-logs' });
	const api = Comlink.wrap<LogWorkerApi>(worker);
	const engine = await api.init(maxLines);
	return {
		api,
		engine,
		terminate() {
			// Terminating frees the worker and its WASM memory; no RELEASE round trip needed.
			worker.terminate();
		}
	};
}
