/// <reference lib="webworker" />
// YAML validation worker (ADR 0004): runs the crane-wasm validator off the main thread.
import * as Comlink from 'comlink';
import init, { yamlValidate } from '#lib/wasm/pkg/crane_wasm.js';

export interface YamlDiagnostic {
	document: number;
	line: number;
	column: number;
	severity: string;
	message: string;
}

export interface YamlReport {
	ok: boolean;
	documents: number;
	diagnostics: YamlDiagnostic[];
}

const ready = init();

const api = {
	async validate(text: string): Promise<YamlReport> {
		await ready;
		return JSON.parse(yamlValidate(text)) as YamlReport;
	}
};

export type YamlWorkerApi = typeof api;

Comlink.expose(api);
