/// <reference lib="webworker" />
// Metrics worker (ADR 0004): parses metrics-server listings and keeps the rolling window
// of usage samples, sums and downsampled series, so the main thread only renders.
import * as Comlink from 'comlink';
import { MetricsStore, type IngestSummary, type Latest, type MetricsList, type NodeMetrics, type PodMetrics, type SeriesData, type SeriesKind } from '#lib/metrics.ts';

const store = new MetricsStore();

const api = {
	reset(): void {
		store.reset();
	},
	/** A `NodeMetricsList` as JSON text. */
	ingestNodes(text: string, now: number): IngestSummary {
		return store.ingestNodes(JSON.parse(text) as MetricsList<NodeMetrics>, now);
	},
	/**
	 * A `PodMetricsList` as JSON text, covering `scope` (a namespace, `` for all), or one
	 * `PodMetrics` object (no namespace or application sums then).
	 */
	ingestPods(text: string, scope: string, now: number): IngestSummary {
		const body = JSON.parse(text) as MetricsList<PodMetrics> | PodMetrics;
		if ('items' in body) return store.ingestPods(body, scope, now);
		return store.ingestPods({ items: [body as PodMetrics] }, scope, now, false);
	},
	/** Downsampled series; their buffers are transferred, not copied. */
	series(ids: string[], maxPoints: number): SeriesData[] {
		const out = store.series(ids, maxPoints);
		return Comlink.transfer(
			out,
			out.flatMap((s) => [s.cpu.t.buffer, s.cpu.v.buffer, s.mem.t.buffer, s.mem.v.buffer])
		);
	},
	latest(kind: SeriesKind, prefix = '', source?: string): Latest[] {
		return store.latest(kind, prefix, source);
	}
};

export type MetricsWorkerApi = typeof api;

Comlink.expose(api);
