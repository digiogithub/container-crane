<script lang="ts" generics="T">
	import { untrack, type Snippet } from 'svelte';
	import { createVirtualizer } from '@tanstack/svelte-virtual';
	import { filterRows, nextSort, sortRows, type Column, type SortState } from './table';

	interface Props {
		rows: readonly T[];
		columns: Column<T>[];
		/** Stable key for a row. */
		key: (row: T) => string | number;
		label: string;
		rowHeight?: number;
		filterPlaceholder?: string;
		/** Optional custom cell renderer. */
		cell?: Snippet<[T, Column<T>]>;
		/** Optional controls rendered next to the filter. */
		toolbar?: Snippet;
		/** Shown when there are no rows at all (as opposed to none matching the filter). */
		emptyText?: string;
	}

	let { rows, columns, key, label, rowHeight = 34, filterPlaceholder = 'Filter…', cell, toolbar, emptyText = 'Nothing here yet.' }: Props = $props();

	const uid = $props.id();
	let query = $state('');
	let sort = $state<SortState | null>(null);
	let scrollEl = $state<HTMLDivElement | null>(null);
	let activeRow = $state(0);

	const filtered = $derived(filterRows(rows, columns, query));
	const view = $derived(sortRows(filtered, columns, sort));
	const template = $derived(columns.map((c) => c.width ?? 'minmax(0, 1fr)').join(' '));

	const virtualizer = createVirtualizer<HTMLDivElement, HTMLDivElement>({
		count: 0,
		getScrollElement: () => scrollEl,
		estimateSize: () => rowHeight,
		overscan: 12
	});

	$effect(() => {
		const count = view.length;
		untrack(() => {
			$virtualizer.setOptions({ count });
			activeRow = Math.min(activeRow, Math.max(0, count - 1));
		});
	});

	function toggleSort(column: Column<T>) {
		if (column.sortable === false) return;
		sort = nextSort(sort, column.id);
	}

	function ariaSort(column: Column<T>): 'ascending' | 'descending' | 'none' {
		if (sort?.column !== column.id) return 'none';
		return sort.direction === 'asc' ? 'ascending' : 'descending';
	}

	function display(row: T, column: Column<T>): string {
		return column.format ? column.format(row) : String(column.value(row) ?? '');
	}

	function onBodyKeydown(e: KeyboardEvent) {
		const page = Math.max(1, Math.floor((scrollEl?.clientHeight ?? rowHeight * 10) / rowHeight) - 1);
		const last = view.length - 1;
		const moves: Record<string, number> = { ArrowDown: 1, ArrowUp: -1, PageDown: page, PageUp: -page };
		if (e.key in moves) activeRow = Math.min(last, Math.max(0, activeRow + moves[e.key]!));
		else if (e.key === 'Home') activeRow = 0;
		else if (e.key === 'End') activeRow = Math.max(0, last);
		else return;
		e.preventDefault();
		$virtualizer.scrollToIndex(activeRow, { align: 'auto' });
	}
</script>

<div class="datatable">
	<div class="toolbar">
		<label class="sr-only" for="{uid}-filter">Filter {label}</label>
		<input id="{uid}-filter" class="input filter" type="search" placeholder={filterPlaceholder} bind:value={query} data-filter-input />
		<span class="count muted" aria-live="polite">{view.length.toLocaleString()} of {rows.length.toLocaleString()} rows</span>
		{@render toolbar?.()}
	</div>
	<div class="table" role="table" aria-label={label} aria-rowcount={view.length + 1}>
		<div class="head" role="rowgroup">
			<div class="row" role="row" aria-rowindex={1} style:grid-template-columns={template}>
				{#each columns as column (column.id)}
					<div role="columnheader" aria-sort={ariaSort(column)} class:end={column.align === 'end'}>
						{#if column.sortable === false}
							{column.header}
						{:else}
							<button type="button" class="sort" onclick={() => toggleSort(column)}>
								{column.header}
								<span aria-hidden="true" class="arrow">{sort?.column === column.id ? (sort.direction === 'asc' ? '▲' : '▼') : ''}</span>
							</button>
						{/if}
					</div>
				{/each}
			</div>
		</div>
		<!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
		<div class="body" role="rowgroup" bind:this={scrollEl} tabindex="0" onkeydown={onBodyKeydown} aria-label="{label} rows (use arrow keys)">
			<div class="spacer" style:height="{$virtualizer.getTotalSize()}px">
				<!-- The virtualizer's count catches up after render: skip indices past a shrunken view. -->
				{#each $virtualizer.getVirtualItems().filter((i) => i.index < view.length) as item (key(view[item.index]!))}
					{@const row = view[item.index]!}
					<div
						class="row"
						class:active={item.index === activeRow}
						role="row"
						aria-rowindex={item.index + 2}
						style:grid-template-columns={template}
						style:height="{item.size}px"
						style:transform="translateY({item.start}px)"
					>
						{#each columns as column (column.id)}
							<div role="cell" class:end={column.align === 'end'}>
								{#if cell}{@render cell(row, column)}{:else}{display(row, column)}{/if}
							</div>
						{/each}
					</div>
				{/each}
			</div>
			{#if rows.length === 0}
				<p class="empty muted">{emptyText}</p>
			{:else if view.length === 0}
				<p class="empty muted">No rows match “{query}”.</p>
			{/if}
		</div>
	</div>
</div>

<style>
	.datatable {
		display: flex;
		flex-direction: column;
		gap: 10px;
		height: 100%;
		min-height: 0;
	}
	.toolbar {
		display: flex;
		align-items: center;
		gap: 10px;
		flex-wrap: wrap;
	}
	.filter {
		width: min(360px, 100%);
	}
	.table {
		display: flex;
		flex-direction: column;
		flex: 1;
		min-height: 0;
		border: 1px solid var(--border);
		border-radius: var(--radius);
		background: var(--bg-elevated);
		overflow: hidden;
	}
	.head {
		border-bottom: 1px solid var(--border);
		background: var(--bg-muted);
		font-weight: 600;
	}
	.row {
		display: grid;
		align-items: center;
	}
	.row > div {
		padding: 0 12px;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}
	.head .row {
		height: 38px;
	}
	.sort {
		display: inline-flex;
		gap: 4px;
		padding: 4px 0;
		border: 0;
		background: none;
		font-weight: 600;
		cursor: pointer;
	}
	.arrow {
		font-size: 10px;
		color: var(--accent);
	}
	.end {
		text-align: right;
		justify-content: flex-end;
	}
	.body {
		position: relative;
		flex: 1;
		min-height: 200px;
		overflow: auto;
		contain: strict;
	}
	.spacer {
		position: relative;
		width: 100%;
	}
	.body .row {
		position: absolute;
		top: 0;
		left: 0;
		width: 100%;
		border-bottom: 1px solid var(--border);
		font-variant-numeric: tabular-nums;
	}
	.body .row:hover {
		background: var(--bg-hover);
	}
	.body:focus-visible .row.active {
		background: var(--accent-soft);
	}
	.empty {
		padding: 16px;
	}
</style>
