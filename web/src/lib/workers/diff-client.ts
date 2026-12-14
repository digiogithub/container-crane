import * as Comlink from 'comlink';
import type { DiffWorkerApi } from './diff.worker';
import type { LineDiff } from '#lib/manifest-diff.ts';

let remote: Comlink.Remote<DiffWorkerApi> | null = null;

function worker(): Comlink.Remote<DiffWorkerApi> {
	if (!remote) {
		const w = new Worker(new URL('./diff.worker.ts', import.meta.url), { type: 'module', name: 'crane-diff' });
		remote = Comlink.wrap<DiffWorkerApi>(w);
	}
	return remote;
}

/**
 * Line diff of the live object and the new one (either may be null), computed in a
 * shared, lazily started worker. `context` lines around changes; negative keeps all.
 */
export function diffObjects(live: unknown, next: unknown, context = 3): Promise<LineDiff> {
	return worker().diff(JSON.stringify(live ?? null), JSON.stringify(next ?? null), context);
}

/** Parses multi-document YAML in the worker. Rejects with the parser's message. */
export async function parseYamlDocuments(text: string): Promise<unknown[]> {
	return JSON.parse(await worker().parse(text)) as unknown[];
}
