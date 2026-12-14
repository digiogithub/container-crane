import * as Comlink from 'comlink';
import type { YamlReport, YamlWorkerApi } from './yaml.worker';

export type { YamlDiagnostic, YamlReport } from './yaml.worker';

let remote: Comlink.Remote<YamlWorkerApi> | null = null;

function worker(): Comlink.Remote<YamlWorkerApi> {
	if (!remote) {
		const w = new Worker(new URL('./yaml.worker.ts', import.meta.url), { type: 'module', name: 'crane-yaml' });
		remote = Comlink.wrap<YamlWorkerApi>(w);
	}
	return remote;
}

/** Validates YAML in a shared, lazily started worker. */
export function validateYaml(text: string): Promise<YamlReport> {
	return worker().validate(text);
}

/** Renders a value as YAML in the worker (keys sorted). */
export function toYaml(value: unknown): Promise<string> {
	return worker().toYaml(JSON.stringify(value));
}
