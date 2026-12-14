// Polls metrics-server through the Kubernetes proxy while a page is open and feeds the
// listings to the metrics worker, which keeps the window and computes the series.
import * as Comlink from 'comlink';
import { ApiError, send } from '#lib/api/client.ts';
import { kubeBase } from '#lib/api/kube.ts';
import { poll } from '#lib/stores/kube-namespace.svelte.ts';
import { NODES_SOURCE, seriesId, type Latest, type SeriesData, type SeriesKind } from '#lib/metrics.ts';
import type { MetricsWorkerApi } from '#lib/workers/metrics.worker.ts';

/** `missing`: metrics-server is not installed; `unavailable`: installed but not answering. */
export type MetricsState = 'loading' | 'ready' | 'missing' | 'unavailable' | 'forbidden' | 'error';

export const METRICS_INTERVAL_MS = 5000;
/** Width of the rolling window kept by the worker (see `MetricsStore`). */
export const METRICS_WINDOW_MS = 15 * 60_000;

let remote: Comlink.Remote<MetricsWorkerApi> | null = null;
/** Environment whose samples the shared worker holds. */
let remoteEnv: number | null = null;

function worker(): Comlink.Remote<MetricsWorkerApi> {
	if (!remote) {
		const w = new Worker(new URL('../workers/metrics.worker.ts', import.meta.url), { type: 'module', name: 'crane-metrics' });
		remote = Comlink.wrap<MetricsWorkerApi>(w);
	}
	return remote;
}

export interface MetricsSources {
	/** Poll node metrics (and their cluster sum). */
	nodes?: boolean;
	/** Poll pod metrics of a namespace (`` = every namespace the user can see). */
	namespace?: string;
	/** Poll the metrics of one pod only. */
	pod?: { namespace: string; name: string };
}

async function fetchText(path: string): Promise<{ ok: true; text: string } | { ok: false; error: ApiError }> {
	const r = await send('GET', path, { quiet: true, timeout: 10_000 });
	if (!r.ok) return r;
	try {
		return { ok: true, text: await r.data.text() };
	} catch (e) {
		return { ok: false, error: new ApiError('offline', `Response interrupted (${String(e)})`) };
	}
}

/**
 * Usage metrics of one Kubernetes environment for one page. `start()` polls every
 * {@link METRICS_INTERVAL_MS} while the page is visible; `tick` changes whenever new
 * samples arrived, so views re-query the worker. History is shared between pages of the
 * same environment (the worker outlives them) and dropped when the environment changes.
 */
export class KubeMetrics {
	state = $state<MetricsState>('loading');
	/** Explanation for `unavailable` / `forbidden` / `error`. */
	detail = $state('');
	tick = $state(0);
	readonly #env: number;
	readonly #sources: MetricsSources;
	readonly #base: string;
	#busy = false;
	#probed = false;
	#stopped = false;

	constructor(env: number, sources: MetricsSources) {
		this.#env = env;
		this.#sources = sources;
		this.#base = `${kubeBase(env)}/apis/metrics.k8s.io/v1beta1`;
	}

	start(): () => void {
		if (remoteEnv !== this.#env) {
			remoteEnv = this.#env;
			void worker().reset();
		}
		this.#stopped = false;
		const stop = poll(() => void this.#once(), METRICS_INTERVAL_MS);
		return () => {
			this.#stopped = true;
			stop();
		};
	}

	/** Whether the metrics API exists: decides between "not installed" and a missing object. */
	async #probe(): Promise<boolean> {
		const r = await send('GET', this.#base, { quiet: true, timeout: 10_000 });
		if (r.ok) return (this.#probed = true);
		this.#fail(r.error);
		return false;
	}

	#fail(error: ApiError): void {
		if (error.kind === 'not_found') this.state = 'missing';
		else if (error.status === 503) this.state = 'unavailable';
		else if (error.kind === 'forbidden') this.state = 'forbidden';
		else this.state = 'error';
		this.detail = error.text;
	}

	async #once(): Promise<void> {
		if (this.#busy || this.#stopped) return;
		this.#busy = true;
		try {
			if (!this.#probed && !(await this.#probe())) return;
			const { nodes, namespace, pod } = this.#sources;
			const ns = (n: string) => `/namespaces/${encodeURIComponent(n)}`;
			const jobs: Promise<number>[] = [];
			const now = Date.now();
			const failed: { error: ApiError | null } = { error: null };
			const run = (path: string, ingest: (text: string) => Promise<{ added: number }>, missingIsEmpty = false) =>
				jobs.push(
					fetchText(`${this.#base}${path}`).then(async (r) => {
						if (r.ok) return (await ingest(r.text)).added;
						// A pod metrics-server has not scraped yet (or that is gone): no samples.
						if (!(missingIsEmpty && r.error.kind === 'not_found')) failed.error ??= r.error;
						return 0;
					})
				);
			const w = worker();
			if (nodes) run('/nodes', (text) => w.ingestNodes(text, now));
			if (pod) run(`${ns(pod.namespace)}/pods/${encodeURIComponent(pod.name)}`, (text) => w.ingestPods(text, `${pod.namespace}/${pod.name}`, now), true);
			else if (namespace !== undefined) run(namespace ? `${ns(namespace)}/pods` : '/pods', (text) => w.ingestPods(text, namespace, now));
			const added = (await Promise.all(jobs)).reduce((a, b) => a + b, 0);
			if (this.#stopped) return;
			if (failed.error) {
				this.#fail(failed.error);
				// The API may have gone away (metrics-server uninstalled): probe again next time.
				if (failed.error.kind === 'not_found') this.#probed = false;
				return;
			}
			if (this.state !== 'ready') {
				this.state = 'ready';
				this.detail = '';
				this.tick++;
			} else if (added) this.tick++;
		} finally {
			this.#busy = false;
		}
	}

	/** Downsampled series of `ids` from the worker. */
	series(ids: string[], maxPoints = 300): Promise<SeriesData[]> {
		return worker().series(ids, maxPoints);
	}

	/**
	 * Latest values of the series of `kind` (ids starting with `prefix`) in the newest
	 * listing this poller fetched, by CPU.
	 */
	latest(kind: SeriesKind, prefix = ''): Promise<Latest[]> {
		const { pod, namespace } = this.#sources;
		const source = kind === 'node' || kind === 'cluster' ? NODES_SOURCE : seriesId.pods(pod ? `${pod.namespace}/${pod.name}` : (namespace ?? ''));
		return worker().latest(kind, prefix, source);
	}
}
