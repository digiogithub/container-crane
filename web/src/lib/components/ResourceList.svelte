<script lang="ts" generics="T">
	import { onMount, type Snippet } from 'svelte';
	import DataTable from './DataTable.svelte';
	import ErrorState from './ErrorState.svelte';
	import type { Column } from './table.ts';
	import type { ApiError, ApiResult } from '#lib/api/client.ts';
	import { poll } from '#lib/stores/kube-namespace.svelte.ts';

	/** A polled, filterable resource list (Kubernetes pages). */
	interface Props {
		title: string;
		load: () => Promise<ApiResult<{ items: T[] } | null>>;
		columns: Column<T>[];
		key: (row: T) => string;
		cell?: Snippet<[T, Column<T>]>;
		actions?: Snippet;
		/** Milliseconds between refreshes. */
		interval?: number;
		/** Optional post-processing (e.g. sorting events). */
		transform?: (rows: T[]) => T[];
	}
	let { title, load, columns, key, cell, actions, interval = 10_000, transform }: Props = $props();

	let rows = $state<T[]>([]);
	let loaded = $state(false);
	let error = $state<ApiError | null>(null);
	let seq = 0;

	export async function reload(): Promise<void> {
		const mine = ++seq;
		const r = await load();
		if (mine !== seq) return;
		if (r.ok) {
			const items = r.data?.items ?? [];
			rows = transform ? transform(items) : items;
			error = null;
		} else error = r.error;
		loaded = true;
	}

	onMount(() => poll(() => void reload(), interval));
</script>

<svelte:head><title>{title} · container-crane</title></svelte:head>

<div class="page-header">
	<h1>{title}</h1>
	<div class="btn-row">
		{@render actions?.()}
		<button class="btn" type="button" onclick={reload}>Refresh</button>
	</div>
</div>

{#if error}<ErrorState {error} onretry={reload} />{/if}

<div class="fill">
	{#if loaded}
		<DataTable {rows} {columns} {key} label={title} filterPlaceholder="Filter {title.toLowerCase()}…" {cell} />
	{:else if !error}
		<p class="muted">Loading {title.toLowerCase()}…</p>
	{/if}
</div>

<style>
	.fill {
		flex: 1;
		min-height: 0;
	}
</style>
