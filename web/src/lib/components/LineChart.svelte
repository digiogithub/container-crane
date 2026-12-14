<script lang="ts" module>
	export interface ChartSeries {
		id: string;
		label: string;
		color: string;
		t: ArrayLike<number>;
		v: ArrayLike<number>;
		/** Shown after the latest value in the legend, e.g. `of 4 cores (12%)`. */
		note?: string;
	}

	/** Categorical colours readable on the light and dark themes. */
	export const SERIES_COLORS = ['#0d9488', '#2563eb', '#d97706', '#db2777', '#7c3aed', '#16a34a', '#0891b2', '#dc2626'];

</script>

<script lang="ts">
	import { niceCeil } from '#lib/metrics.ts';

	// Small SVG line chart for time series: shared time axis, nice y bound, hover readout
	// and a legend with the latest values. Rendering only: data comes in ready to draw.
	let {
		series,
		format,
		windowMs,
		label,
		height = 150,
		base = 10,
		minMax = 0
	}: {
		series: ChartSeries[];
		format: (v: number) => string;
		/** Longest span shown (the history kept by the worker). */
		windowMs: number;
		/** Accessible name of the chart. */
		label: string;
		height?: number;
		base?: 10 | 1024;
		/** Lower bound of the y-axis maximum (keeps idle series from filling the chart). */
		minMax?: number;
	} = $props();

	/** Element `i` of a series array (0 past the end). */
	const at = (a: ArrayLike<number>, i: number): number => a[i] ?? 0;

	const MIN_SPAN_MS = 2 * 60_000;
	const PAD = { left: 56, right: 10, top: 8, bottom: 20 };
	let width = $state(0);
	let hoverX = $state<number | null>(null);

	const plotW = $derived(Math.max(width - PAD.left - PAD.right, 10));
	const plotH = $derived(height - PAD.top - PAD.bottom);
	const tEnd = $derived(Math.max(0, ...series.map((s) => (s.t.length ? at(s.t, s.t.length - 1) : 0))) || Date.now());
	/** Shown span: grows with the history, from {@link MIN_SPAN_MS} up to the window. */
	const span = $derived.by(() => {
		const first = Math.min(tEnd, ...series.map((s) => (s.t.length ? at(s.t, 0) : tEnd)));
		return Math.min(windowMs, Math.max(MIN_SPAN_MS, tEnd - first));
	});
	const tStart = $derived(tEnd - span);
	const yMax = $derived(
		niceCeil(
			Math.max(
				minMax,
				...series.map((s) => {
					let m = 0;
					for (let i = 0; i < s.v.length; i++) if (at(s.t, i) >= tStart && at(s.v, i) > m) m = at(s.v, i);
					return m;
				})
			),
			base
		) || 1
	);
	const empty = $derived(series.every((s) => s.t.length === 0));

	const x = (t: number) => PAD.left + ((t - tStart) / span) * plotW;
	const y = (v: number) => PAD.top + plotH - (v / yMax) * plotH;

	function path(s: ChartSeries): string {
		let d = '';
		for (let i = 0; i < s.t.length; i++) {
			if (at(s.t, i) < tStart) continue;
			d += `${d ? 'L' : 'M'}${x(at(s.t, i)).toFixed(1)},${y(at(s.v, i)).toFixed(1)}`;
		}
		return d;
	}

	function area(s: ChartSeries): string {
		const line = path(s);
		if (!line) return '';
		let first = 0;
		while (first < s.t.length && at(s.t, first) < tStart) first++;
		const bottom = (PAD.top + plotH).toFixed(1);
		return `${line}L${x(at(s.t, s.t.length - 1)).toFixed(1)},${bottom}L${x(at(s.t, first)).toFixed(1)},${bottom}Z`;
	}

	/** Index of the sample of `s` closest to `t` (binary search), or -1. */
	function nearest(s: ChartSeries, t: number): number {
		let lo = 0;
		let hi = s.t.length - 1;
		if (hi < 0) return -1;
		while (hi - lo > 1) {
			const mid = (lo + hi) >> 1;
			if (at(s.t, mid) < t) lo = mid;
			else hi = mid;
		}
		return Math.abs(at(s.t, lo) - t) <= Math.abs(at(s.t, hi) - t) ? lo : hi;
	}

	const clock = (t: number) => new Date(t).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
	const clockSec = (t: number) => new Date(t).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', second: '2-digit' });

	const hover = $derived.by(() => {
		if (hoverX === null || empty) return null;
		const t = tStart + ((hoverX - PAD.left) / plotW) * span;
		const rows = series
			.map((s) => {
				const i = nearest(s, t);
				return i < 0 || at(s.t, i) < tStart ? null : { s, t: at(s.t, i), v: at(s.v, i) };
			})
			.filter((r) => r !== null);
		if (!rows.length) return null;
		const when = rows.reduce((best, r) => (Math.abs(r.t - t) < Math.abs(best - t) ? r.t : best), rows[0]!.t);
		return { at: when, rows };
	});

	function onmove(e: PointerEvent) {
		const rect = (e.currentTarget as SVGElement).getBoundingClientRect();
		const px = e.clientX - rect.left;
		hoverX = px < PAD.left || px > PAD.left + plotW ? null : px;
	}

	const latest = (s: ChartSeries) => (s.v.length ? format(at(s.v, s.v.length - 1)) : '—');
	const summary = $derived(`${label}: ${series.map((s) => `${s.label} ${latest(s)}`).join(', ') || 'no data'}`);
</script>

<figure class="chart">
	<div class="plot" bind:clientWidth={width} style:height="{height}px">
		{#if width > 0}
			<svg {width} {height} role="img" aria-label={summary} onpointermove={onmove} onpointerleave={() => (hoverX = null)}>
				{#each [0, 0.5, 1] as f (f)}
					<line class="grid" x1={PAD.left} x2={PAD.left + plotW} y1={y(yMax * f)} y2={y(yMax * f)} />
					<text class="axis" x={PAD.left - 6} y={y(yMax * f)} text-anchor="end" dominant-baseline="middle">{format(yMax * f)}</text>
				{/each}
				{#each [0, 0.5, 1] as f (f)}
					<text class="axis" x={PAD.left + plotW * f} y={height - 4} text-anchor={f === 0 ? 'start' : f === 1 ? 'end' : 'middle'}>{clock(tStart + span * f)}</text>
				{/each}
				{#if series.length === 1 && series[0] && !empty}
					<path d={area(series[0])} fill={series[0].color} opacity="0.15" />
				{/if}
				{#each series as s (s.id)}
					<path d={path(s)} fill="none" stroke={s.color} stroke-width="1.75" stroke-linejoin="round" stroke-linecap="round" />
					{#if s.t.length === 1 && at(s.t, 0) >= tStart}
						<circle cx={x(at(s.t, 0))} cy={y(at(s.v, 0))} r="2.5" fill={s.color} />
					{/if}
				{/each}
				{#if hover}
					<line class="cursor" x1={x(hover.at)} x2={x(hover.at)} y1={PAD.top} y2={PAD.top + plotH} />
					{#each hover.rows as r (r.s.id)}
						<circle cx={x(r.t)} cy={y(r.v)} r="3" fill={r.s.color} />
					{/each}
				{/if}
			</svg>
			{#if empty}
				<p class="waiting muted">Waiting for the first samples…</p>
			{/if}
			{#if hover}
				<div class="tip" style:left="{Math.min(x(hover.at) + 10, width - 170)}px">
					<div class="muted">{clockSec(hover.at)}</div>
					{#each hover.rows as r (r.s.id)}
						<div><span class="swatch" style:background={r.s.color}></span>{r.s.label}: <strong>{format(r.v)}</strong></div>
					{/each}
				</div>
			{/if}
		{/if}
	</div>
	<figcaption>
		<ul class="legend">
			{#each series as s (s.id)}
				<li><span class="swatch" style:background={s.color}></span><span class="name">{s.label}</span> <strong>{latest(s)}</strong>{#if s.note}<span class="muted"> {s.note}</span>{/if}</li>
			{/each}
		</ul>
	</figcaption>
</figure>

<style>
	.chart {
		margin: 0;
		min-width: 0;
	}
	.plot {
		position: relative;
		width: 100%;
	}
	svg {
		display: block;
		touch-action: pan-y;
	}
	.grid {
		stroke: var(--border);
		stroke-width: 1;
	}
	.cursor {
		stroke: var(--fg-muted);
		stroke-dasharray: 3 3;
	}
	.axis {
		fill: var(--fg-muted);
		font-size: 11px;
		font-variant-numeric: tabular-nums;
	}
	.waiting {
		position: absolute;
		inset: 0;
		display: grid;
		place-items: center;
		margin: 0;
		font-size: 13px;
	}
	.tip {
		position: absolute;
		top: 4px;
		width: 160px;
		padding: 6px 8px;
		border: 1px solid var(--border);
		border-radius: 6px;
		background: var(--bg-elevated);
		box-shadow: var(--shadow);
		font-size: 12px;
		pointer-events: none;
		overflow-wrap: anywhere;
	}
	.legend {
		display: flex;
		flex-wrap: wrap;
		gap: 4px 14px;
		margin: 6px 0 0;
		padding: 0;
		list-style: none;
		font-size: 12px;
	}
	.legend li {
		display: inline-flex;
		align-items: baseline;
		gap: 4px;
		min-width: 0;
	}
	.name {
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
		max-width: 220px;
	}
	.swatch {
		display: inline-block;
		width: 10px;
		height: 3px;
		border-radius: 2px;
		margin-right: 4px;
		vertical-align: middle;
		align-self: center;
	}
</style>
