import * as Comlink from 'comlink';
import type { YamlReport, YamlWorkerApi } from './yaml.worker';

export type { YamlDiagnostic, YamlReport } from './yaml.worker';

let remote: Comlink.Remote<YamlWorkerApi> | null = null;

/** Validates YAML in a shared, lazily started worker. */
export function validateYaml(text: string): Promise<YamlReport> {
	if (!remote) {
		const worker = new Worker(new URL('./yaml.worker.ts', import.meta.url), { type: 'module', name: 'crane-yaml' });
		remote = Comlink.wrap<YamlWorkerApi>(worker);
	}
	return remote.validate(text);
}
