/// <reference lib="webworker" />
// Manifest diff worker (ADR 0004): YAML parsing, normalisation and line diffs of
// Kubernetes objects run in crane-wasm, off the main thread.
import * as Comlink from 'comlink';
import init, { manifestDiff, yamlToJson } from '#lib/wasm/pkg/crane_wasm.js';
import type { LineDiff } from '#lib/manifest-diff.ts';

const ready = init();

const api = {
	/** Diff of two objects given as JSON text (`null` for a missing side). */
	async diff(left: string, right: string, context: number): Promise<LineDiff> {
		await ready;
		return JSON.parse(manifestDiff(left, right, context)) as LineDiff;
	},
	/** Documents of a multi-document YAML text, as JSON text of an array. Throws on invalid YAML. */
	async parse(text: string): Promise<string> {
		await ready;
		return yamlToJson(text);
	}
};

export type DiffWorkerApi = typeof api;

Comlink.expose(api);
