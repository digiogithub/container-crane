<script lang="ts">
	import DataTable from '#lib/components/DataTable.svelte';
	import type { Column } from '#lib/components/table.ts';

	interface Container {
		id: number;
		name: string;
		image: string;
		state: 'running' | 'exited' | 'paused' | 'restarting';
		cpu: number;
		memoryMb: number;
		created: number;
	}

	const IMAGES = ['nginx:1.29', 'postgres:18', 'redis:8', 'traefik:v3.5', 'grafana/grafana:12', 'busybox', 'node:24-alpine', 'rust:1.92'];
	const STATES: Container['state'][] = ['running', 'running', 'running', 'exited', 'paused', 'restarting'];
	const WORDS = ['api', 'web', 'worker', 'cache', 'db', 'proxy', 'metrics', 'auth', 'queue', 'search'];

	/** Deterministic PRNG so the demo data is stable between reloads. */
	function mulberry32(seed: number) {
		return () => {
			seed |= 0;
			seed = (seed + 0x6d2b79f5) | 0;
			let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
			t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
			return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
		};
	}

	function generate(n: number): Container[] {
		const rand = mulberry32(42);
		const pick = <T,>(xs: readonly T[]) => xs[Math.floor(rand() * xs.length)]!;
		const now = Date.now();
		return Array.from({ length: n }, (_, i) => ({
			id: i,
			name: `${pick(WORDS)}-${pick(WORDS)}-${i}`,
			image: pick(IMAGES),
			state: pick(STATES),
			cpu: Math.round(rand() * 4000) / 10,
			memoryMb: Math.round(rand() * 8192),
			created: now - Math.floor(rand() * 90 * 86400_000)
		}));
	}

	const started = performance.now();
	const rows = generate(100_000);
	const generatedMs = performance.now() - started;
	const dateFmt = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' });

	const columns: Column<Container>[] = [
		{ id: 'name', header: 'Name', value: (r) => r.name, width: 'minmax(180px, 2fr)' },
		{ id: 'image', header: 'Image', value: (r) => r.image, width: 'minmax(140px, 1.5fr)' },
		{ id: 'state', header: 'State', value: (r) => r.state, width: '110px' },
		{ id: 'cpu', header: 'CPU %', value: (r) => r.cpu, format: (r) => r.cpu.toFixed(1), width: '90px', align: 'end' },
		{ id: 'memory', header: 'Memory', value: (r) => r.memoryMb, format: (r) => `${r.memoryMb.toLocaleString()} MB`, width: '110px', align: 'end' },
		{ id: 'created', header: 'Created', value: (r) => r.created, format: (r) => dateFmt.format(r.created), width: '170px', filterable: false }
	];
</script>

<svelte:head><title>Table demo · container-crane</title></svelte:head>

<div class="page-header">
	<h1>Table demo</h1>
	<span class="muted">100,000 generated containers in {generatedMs.toFixed(0)} ms · click headers to sort · <kbd>/</kbd> to filter</span>
</div>

<div class="fill">
	<DataTable {rows} {columns} key={(r) => r.id} label="Containers">
		{#snippet cell(row, column)}
			{#if column.id === 'state'}
				<span class="state {row.state}">{row.state}</span>
			{:else if column.format}
				{column.format(row)}
			{:else}
				{column.value(row)}
			{/if}
		{/snippet}
	</DataTable>
</div>

<style>
	.fill {
		flex: 1;
		min-height: 0;
	}
	.state {
		padding: 1px 8px;
		border-radius: 999px;
		font-size: 12px;
		background: var(--bg-muted);
	}
	.state.running {
		color: var(--ok);
	}
	.state.exited {
		color: var(--fg-muted);
	}
	.state.paused {
		color: var(--warn);
	}
	.state.restarting {
		color: var(--danger);
	}
</style>
