<script lang="ts">
	import LineChart, { SERIES_COLORS, type ChartSeries } from '#lib/components/LineChart.svelte';
	import { formatCores, formatMemory, type SeriesData } from '#lib/metrics.ts';
	import { METRICS_WINDOW_MS, type KubeMetrics } from '#lib/stores/kube-metrics.svelte.ts';

	// CPU and memory charts of a set of series from the metrics worker. Re-queries the
	// worker whenever new samples arrive (`metrics.tick`) or the ids change.
	let {
		metrics,
		ids,
		label = (id: string) => id,
		capacity,
		title = ''
	}: {
		metrics: KubeMetrics;
		ids: string[];
		label?: (id: string) => string;
		/** Allocatable CPU (cores) and memory (bytes), for a usage percentage in the legend. */
		capacity?: (id: string) => { cpu?: number; mem?: number } | undefined;
		title?: string;
	} = $props();

	let data = $state<SeriesData[]>([]);
	let request = 0;

	$effect(() => {
		const list = ids;
		if (metrics.tick === 0 || metrics.state !== 'ready') return;
		const seq = ++request;
		void metrics.series(list, 300).then((d) => {
			if (seq === request) data = d;
		});
	});

	const pct = (v: number, of: number | undefined) => (of && of > 0 ? ` (${Math.round((v / of) * 100)}%)` : '');

	function build(metric: 'cpu' | 'mem'): ChartSeries[] {
		return data.map((s, i) => {
			const p = s[metric];
			const last = p.v.at(-1) ?? Number.NaN;
			const cap = capacity?.(s.id)?.[metric];
			const note = cap ? `of ${metric === 'cpu' ? `${formatCores(cap)} cores` : formatMemory(cap)}${Number.isFinite(last) ? pct(last, cap) : ''}` : undefined;
			return { id: s.id, label: label(s.id), color: SERIES_COLORS[i % SERIES_COLORS.length] ?? 'currentColor', t: p.t, v: p.v, note };
		});
	}

	const cpu = $derived(build('cpu'));
	const mem = $derived(build('mem'));
</script>

{#if metrics.state === 'ready' || metrics.state === 'loading'}
	<div class="charts">
		<div>
			<h3>CPU{title ? ` · ${title}` : ''}</h3>
			<LineChart series={cpu} format={formatCores} windowMs={METRICS_WINDOW_MS} minMax={0.01} label="CPU usage{title ? ` of ${title}` : ''}" />
		</div>
		<div>
			<h3>Memory{title ? ` · ${title}` : ''}</h3>
			<LineChart series={mem} format={formatMemory} windowMs={METRICS_WINDOW_MS} base={1024} minMax={2 ** 20} label="Memory usage{title ? ` of ${title}` : ''}" />
		</div>
	</div>
{/if}

<style>
	.charts {
		display: grid;
		grid-template-columns: repeat(auto-fit, minmax(300px, 1fr));
		gap: 16px;
	}
	h3 {
		margin: 0 0 6px;
		font-size: 13px;
		font-weight: 600;
		color: var(--fg-muted);
	}
</style>
