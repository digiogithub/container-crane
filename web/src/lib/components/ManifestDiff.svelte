<script lang="ts">
	import { untrack } from 'svelte';
	import { createVirtualizer } from '@tanstack/svelte-virtual';
	import { changeStarts, nextChange, toSplit, type DiffRow, type LineDiff, type SplitRow } from '#lib/manifest-diff.ts';

	/**
	 * Line diff of a manifest (computed in the diff worker), unified or side by side,
	 * virtualised. Keyboard: focus the lines and press n / p (or j / k) to move between
	 * changes; the arrow keys scroll.
	 */
	interface Props {
		diff: LineDiff;
		mode?: 'unified' | 'split';
		label: string;
		/** Largest height of the scroll area, in pixels. */
		maxHeight?: number;
	}
	let { diff, mode = 'unified', label, maxHeight = 460 }: Props = $props();

	const ROW_HEIGHT = 20;
	const rows = $derived<(DiffRow | SplitRow)[]>(mode === 'split' ? toSplit(diff.rows) : diff.rows);
	const starts = $derived(changeStarts(rows));
	let current = $state(-1);
	let scrollEl = $state<HTMLDivElement | null>(null);

	const virtualizer = createVirtualizer<HTMLDivElement, HTMLDivElement>({
		count: 0,
		getScrollElement: () => scrollEl,
		estimateSize: () => ROW_HEIGHT,
		overscan: 20
	});

	$effect(() => {
		const count = rows.length;
		// Untracked: setOptions updates the store this effect would otherwise depend on.
		untrack(() => {
			$virtualizer.setOptions({ count });
			current = -1;
		});
	});

	const items = $derived($virtualizer.getVirtualItems());
	const height = $derived(Math.min(maxHeight, Math.max(1, rows.length) * ROW_HEIGHT + 2));
	const changeNo = $derived(starts.indexOf(current) + 1);

	function go(dir: 1 | -1) {
		const target = nextChange(starts, current, dir);
		if (target < 0) return;
		current = target;
		$virtualizer.scrollToIndex(target, { align: 'center' });
	}

	function onkeydown(e: KeyboardEvent) {
		if (e.altKey || e.ctrlKey || e.metaKey) return;
		if (e.key === 'n' || e.key === 'j') go(1);
		else if (e.key === 'p' || e.key === 'k') go(-1);
		else return;
		e.preventDefault();
	}

	const SIGN = { a: '+', d: '−', c: ' ' } as const;
	const WORD = { a: 'added', d: 'removed', c: '' } as const;
	const num = (n: number) => (n ? String(n) : '');
</script>

<div class="diff">
	<div class="bar">
		<span class="muted small" aria-live="polite">
			{#if !diff.rows.length}No changes{:else}<span class="add">+{diff.added}</span> <span class="del">−{diff.removed}</span>{#if starts.length}
					· {changeNo ? `change ${changeNo} of ${starts.length}` : `${starts.length} change${starts.length === 1 ? '' : 's'}`}{/if}{/if}
		</span>
		{#if starts.length}
			<span class="btn-row">
				<button class="btn small" type="button" onclick={() => go(-1)} title="Previous change (p)">Previous change</button>
				<button class="btn small" type="button" onclick={() => go(1)} title="Next change (n)">Next change</button>
			</span>
		{/if}
	</div>
	{#if diff.rows.length}
		<!-- Focusable so the keyboard can scroll it and jump between changes (n / p). -->
		<!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
		<div
			class="lines"
			class:split={mode === 'split'}
			bind:this={scrollEl}
			style:height="{height}px"
			role="region"
			aria-label="{label}. Press n or p to move between changes."
			tabindex="0"
			{onkeydown}
		>
			<div class="spacer" style:height="{$virtualizer.getTotalSize()}px">
				{#each items as item (item.index)}
					{@const row = rows[item.index]}
					{#if row}
						<div class="row" class:current={item.index === current} style:transform="translateY({item.start}px)">
							{#if 'k' in row}
								{#if row.k === 'h'}
									<span class="hunk">{row.s}</span>
								{:else}
									<span class="no">{num(row.o)}</span><span class="no">{num(row.n)}</span><span class="text {row.k}"
										><span class="sign" aria-hidden="true">{SIGN[row.k]}</span>{#if WORD[row.k]}<span class="sr-only">{WORD[row.k]}: </span>{/if}{row.s}</span
									>
								{/if}
							{:else if 'hunk' in row}
								<span class="hunk">{row.hunk}</span>
							{:else}
								{#each [row.left, row.right] as cell, side (side)}
									<span class="half">
										<span class="no">{cell ? num(cell.line) : ''}</span><span class="text {cell?.kind ?? 'empty'}"
											>{#if cell}<span class="sign" aria-hidden="true">{SIGN[cell.kind]}</span>{#if WORD[cell.kind]}<span class="sr-only">{WORD[cell.kind]}: </span>{/if}{cell.text}{/if}</span
										>
									</span>
								{/each}
							{/if}
						</div>
					{/if}
				{/each}
			</div>
		</div>
	{/if}
</div>

<style>
	.diff {
		display: grid;
		gap: 6px;
	}
	.bar {
		display: flex;
		align-items: center;
		justify-content: space-between;
		flex-wrap: wrap;
		gap: 8px;
	}
	.add {
		color: var(--ok);
	}
	.del {
		color: var(--danger);
	}
	.lines {
		position: relative;
		overflow: auto;
		border: 1px solid var(--border);
		border-radius: var(--radius);
		background: var(--bg-muted);
		font-family: var(--font-mono);
		font-size: 12.5px;
	}
	.lines:focus-visible {
		outline: 2px solid var(--focus);
		outline-offset: 1px;
	}
	.spacer {
		position: relative;
		min-width: 100%;
	}
	.row {
		position: absolute;
		top: 0;
		left: 0;
		min-width: 100%;
		height: 20px;
		line-height: 20px;
		white-space: pre;
		display: flex;
	}
	.row.current {
		box-shadow: inset 3px 0 0 var(--accent);
	}
	.split .row {
		width: 100%;
	}
	.half {
		display: flex;
		width: 50%;
		overflow: hidden;
	}
	.half + .half {
		border-left: 1px solid var(--border);
	}
	.no {
		flex: none;
		display: inline-block;
		width: 5ch;
		padding-right: 1ch;
		text-align: right;
		color: var(--fg-muted);
		user-select: none;
	}
	.text {
		flex: 1;
		padding-right: 1ch;
	}
	.sign {
		display: inline-block;
		width: 2ch;
		user-select: none;
	}
	.text.a {
		background: color-mix(in srgb, var(--ok) 16%, transparent);
	}
	.text.d {
		background: color-mix(in srgb, var(--danger) 16%, transparent);
	}
	.text.empty {
		background: var(--bg-hover);
	}
	.hunk {
		padding-left: 1ch;
		color: var(--info);
	}
</style>
