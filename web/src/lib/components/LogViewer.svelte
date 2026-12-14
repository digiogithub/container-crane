<script lang="ts" module>
	/**
	 * A log source: receives a push function (text, or raw bytes decoded in the worker
	 * according to `framing`) and an `end` callback; returns an unsubscribe function.
	 */
	export type LogSource = (push: (chunk: string | Uint8Array) => void, end: () => void) => () => void;
</script>

<script lang="ts">
	import { onMount, untrack } from 'svelte';
	import { createVirtualizer } from '@tanstack/svelte-virtual';
	import { startLogWorker, type Framing, type LogWorker, type SearchQuery } from '#lib/workers/logs-client.ts';

	interface Props {
		source: LogSource;
		maxLines?: number;
		/** Milliseconds between flushing buffered chunks to the worker. */
		flushInterval?: number;
		/** Framing of byte chunks: Docker multiplexed frames, plain bytes, or detected. */
		framing?: Framing;
		/** Status text shown next to the line counts (e.g. stream state). */
		status?: string;
	}

	let { source, maxLines = 1_000_000, flushInterval = 300, framing = 'auto', status = '' }: Props = $props();

	const LEVEL_NAMES = ['', 'debug', 'info', 'warn', 'error'] as const;
	const ROW_HEIGHT = 20;

	// Not $state: Svelte's dev-mode proxy tagging would call into the comlink proxy.
	let worker: LogWorker | null = null;
	let ready = $state(false);
	/** `js` when the worker fell back to the TypeScript engine. */
	let engine = $state<'wasm' | 'js'>('wasm');
	let loadError = $state<string | null>(null);
	let text = $state('');
	let regex = $state(false);
	let caseSensitive = $state(false);
	let level = $state('');
	let follow = $state(true);

	let matches = $state<Uint32Array>(new Uint32Array(0));
	let total = $state(0);
	let dropped = $state(0);
	let searchError = $state<string | null>(null);
	let searchMs = $state(0);
	let windowStart = $state(0);
	let windowLines = $state<string[]>([]);
	let windowLevels = $state<Uint8Array>(new Uint8Array(0));

	let scrollEl = $state<HTMLDivElement | null>(null);
	let pending = '';
	let pendingBytes: Uint8Array[] = [];
	let ended = false;
	let searchSeq = 0;
	let windowSeq = 0;

	const virtualizer = createVirtualizer<HTMLDivElement, HTMLDivElement>({
		count: 0,
		getScrollElement: () => scrollEl,
		estimateSize: () => ROW_HEIGHT,
		overscan: 30
	});

	const query = $derived<SearchQuery>({ text, regex, caseSensitive, level });

	async function runSearch() {
		if (!worker) return;
		const seq = ++searchSeq;
		const result = await worker.api.search($state.snapshot(query));
		if (seq !== searchSeq) return;
		matches = result.indices;
		total = result.total;
		dropped = result.dropped;
		searchError = result.error;
		searchMs = result.elapsedMs;
	}

	async function loadWindow(start: number, end: number) {
		if (!worker) return;
		const seq = ++windowSeq;
		const slice = matches.slice(start, end);
		const { lines, levels } = await worker.api.linesAt(slice);
		if (seq !== windowSeq) return;
		windowStart = start;
		windowLines = lines;
		windowLevels = levels;
	}

	onMount(() => {
		let disposed = false;
		let stop: (() => void) | null = null;
		let timer: ReturnType<typeof setInterval> | null = null;
		startLogWorker(maxLines)
			.then((w) => {
				if (disposed) return w.terminate();
				worker = w;
				engine = w.engine;
				ready = true;
				const flush = async () => {
					if (!pending && !pendingBytes.length && !ended) return;
					const chunks = pendingBytes;
					const text = pending;
					const end = ended;
					pendingBytes = [];
					pending = '';
					ended = false;
					if (chunks.length) await w.api.pushBytes(concat(chunks));
					if (text) await w.api.push(text);
					if (end) await w.api.end();
					await runSearch();
				};
				void w.api.setFraming(untrack(() => framing)).then(() => {
					if (disposed) return;
					stop = source(
						(chunk) => {
							if (typeof chunk === 'string') pending += chunk;
							else pendingBytes.push(chunk);
						},
						() => (ended = true)
					);
					timer = setInterval(() => void flush(), flushInterval);
				});
			})
			.catch((e: unknown) => {
				loadError = `Could not start the log worker: ${String(e)}`;
			});
		return () => {
			disposed = true;
			stop?.();
			if (timer) clearInterval(timer);
			worker?.terminate();
		};
	});

	// Re-run the search whenever the query changes (debounced for typing).
	$effect(() => {
		void query;
		if (!ready) return;
		const t = setTimeout(() => void runSearch(), 120);
		return () => clearTimeout(t);
	});

	// Keep the virtualizer in sync with the match count; tail when following.
	$effect(() => {
		const count = matches.length;
		untrack(() => {
			$virtualizer.setOptions({ count });
			if (follow && count > 0) $virtualizer.scrollToIndex(count - 1, { align: 'end' });
		});
	});

	const items = $derived($virtualizer.getVirtualItems());
	const range = $derived(items.length ? { start: items[0]!.index, end: items[items.length - 1]!.index + 1 } : { start: 0, end: 0 });

	$effect(() => {
		const { start, end } = range;
		void matches;
		untrack(() => void loadWindow(start, end));
	});

	function onscroll() {
		if (!scrollEl) return;
		const atBottom = scrollEl.scrollHeight - scrollEl.scrollTop - scrollEl.clientHeight < ROW_HEIGHT * 2;
		if (follow !== atBottom) follow = atBottom;
	}

	function concat(chunks: Uint8Array[]): Uint8Array {
		if (chunks.length === 1) return chunks[0]!;
		const out = new Uint8Array(chunks.reduce((n, c) => n + c.length, 0));
		let offset = 0;
		for (const c of chunks) {
			out.set(c, offset);
			offset += c.length;
		}
		return out;
	}

	async function clear() {
		await worker?.api.clear();
		await runSearch();
	}
</script>

<div class="logviewer">
	<div class="toolbar">
		<label class="sr-only" for="log-filter">Filter logs</label>
		<input id="log-filter" class="input filter" type="search" placeholder={regex ? 'Regular expression…' : 'Filter…'} bind:value={text} data-filter-input aria-invalid={searchError ? 'true' : undefined} />
		<label><input type="checkbox" bind:checked={regex} /> Regex</label>
		<label><input type="checkbox" bind:checked={caseSensitive} /> Match case</label>
		<label class="sr-only" for="log-level">Minimum level</label>
		<select id="log-level" class="input" bind:value={level}>
			<option value="">All levels</option>
			<option value="debug">Debug+</option>
			<option value="info">Info+</option>
			<option value="warn">Warn+</option>
			<option value="error">Error</option>
		</select>
		<label><input type="checkbox" bind:checked={follow} /> Follow</label>
		<button class="btn" type="button" onclick={clear}>Clear</button>
	</div>
	<p class="status muted" aria-live="polite">
		{#if loadError}
			<span class="error">{loadError}</span>
		{:else if searchError}
			<span class="error">{searchError}</span>
		{:else}
			{matches.length.toLocaleString()} matching of {total.toLocaleString()} lines{dropped ? ` (${dropped.toLocaleString()} evicted)` : ''} · search {searchMs.toFixed(1)} ms{status
				? ` · ${status}`
				: ''}{#if engine === 'js'}
				<span title="The WebAssembly module could not be loaded: logs are processed in JavaScript and fewer lines are kept."> · basic mode</span>
			{/if}
		{/if}
	</p>
	<div class="lines" bind:this={scrollEl} {onscroll} role="log" aria-label="Log lines" tabindex="-1">
		<div class="spacer" style:height="{$virtualizer.getTotalSize()}px">
			{#each items as item (item.index)}
				{@const i = item.index - windowStart}
				{@const lvl = LEVEL_NAMES[windowLevels[i] ?? 0]}
				<div class="line lvl-{lvl || 'none'}" style:transform="translateY({item.start}px)">
					<span class="no">{(matches[item.index] ?? 0) + 1 + dropped}</span><span class="text">{windowLines[i] ?? ''}</span>
				</div>
			{/each}
		</div>
	</div>
</div>

<style>
	.logviewer {
		display: flex;
		flex-direction: column;
		gap: 8px;
		height: 100%;
		min-height: 0;
	}
	.toolbar {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 12px;
	}
	.filter {
		width: min(360px, 100%);
	}
	.status {
		margin: 0;
		font-size: 12px;
	}
	.error {
		color: var(--danger);
	}
	.lines {
		position: relative;
		flex: 1;
		min-height: 240px;
		overflow: auto;
		border: 1px solid var(--border);
		border-radius: var(--radius);
		background: var(--term-bg);
		font-family: var(--font-mono);
		font-size: 12.5px;
		contain: strict;
	}
	.spacer {
		position: relative;
		min-width: 100%;
	}
	.line {
		position: absolute;
		top: 0;
		left: 0;
		height: 20px;
		line-height: 20px;
		white-space: pre;
	}
	.no {
		display: inline-block;
		width: 8ch;
		padding-right: 1ch;
		text-align: right;
		color: var(--fg-muted);
		user-select: none;
	}
	.lvl-error .text {
		color: var(--danger);
	}
	.lvl-warn .text {
		color: var(--warn);
	}
	.lvl-info .text {
		color: var(--info);
	}
	.lvl-debug .text {
		color: var(--debug);
	}
</style>
