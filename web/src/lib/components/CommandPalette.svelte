<script lang="ts" module>
	export interface Command {
		id: string;
		label: string;
		group: string;
		keys?: string;
		run: () => void;
	}
</script>

<script lang="ts">
	import { tick } from 'svelte';
	import { fuzzyFilter } from '#lib/commands/fuzzy.ts';
	import { formatKeys } from '#lib/commands/shortcuts.ts';

	interface Props {
		open: boolean;
		commands: Command[];
	}
	let { open = $bindable(), commands }: Props = $props();

	let dialog: HTMLDialogElement;
	let input = $state<HTMLInputElement | null>(null);
	let query = $state('');
	let selected = $state(0);
	let restoreFocus: HTMLElement | null = null;

	const results = $derived(fuzzyFilter(commands, query, (c) => `${c.group} ${c.label}`).slice(0, 50));

	$effect(() => {
		if (open && !dialog.open) {
			restoreFocus = document.activeElement as HTMLElement | null;
			query = '';
			selected = 0;
			dialog.showModal();
			void tick().then(() => input?.focus());
		} else if (!open && dialog.open) {
			dialog.close();
		}
	});

	$effect(() => {
		// Reset the selection when the result list changes.
		void results;
		selected = 0;
	});

	function close() {
		open = false;
		restoreFocus?.focus();
	}

	function run(command: Command | undefined) {
		if (!command) return;
		close();
		command.run();
	}

	function onkeydown(e: KeyboardEvent) {
		const n = results.length;
		if (e.key === 'ArrowDown' || (e.key === 'n' && e.ctrlKey)) {
			e.preventDefault();
			selected = n ? (selected + 1) % n : 0;
		} else if (e.key === 'ArrowUp' || (e.key === 'p' && e.ctrlKey)) {
			e.preventDefault();
			selected = n ? (selected - 1 + n) % n : 0;
		} else if (e.key === 'Home') {
			e.preventDefault();
			selected = 0;
		} else if (e.key === 'End') {
			e.preventDefault();
			selected = Math.max(0, n - 1);
		} else if (e.key === 'Enter') {
			e.preventDefault();
			run(results[selected]?.item);
		}
	}

	$effect(() => {
		document.getElementById(`cmd-${selected}`)?.scrollIntoView({ block: 'nearest' });
	});

	function highlight(text: string, positions: number[], offset: number): Array<{ text: string; hit: boolean }> {
		const hits = new Set(positions.map((p) => p - offset));
		return [...text].map((ch, i) => ({ text: ch, hit: hits.has(i) }));
	}
</script>

<dialog bind:this={dialog} class="palette" aria-label="Command palette" onclose={() => (open = false)} onclick={(e) => e.target === dialog && close()}>
	<div class="box">
		<input
			bind:this={input}
			bind:value={query}
			{onkeydown}
			class="query"
			type="text"
			placeholder="Type a command or page…"
			role="combobox"
			aria-expanded="true"
			aria-controls="palette-list"
			aria-activedescendant={results.length ? `cmd-${selected}` : undefined}
			aria-autocomplete="list"
			autocomplete="off"
			spellcheck="false"
		/>
		<ul id="palette-list" role="listbox" aria-label="Commands">
			{#each results as { item, positions }, i (item.id)}
				<li
					id={`cmd-${i}`}
					role="option"
					aria-selected={i === selected}
					class:selected={i === selected}
					onclick={() => run(item)}
					onkeydown={() => {}}
					onmousemove={() => (selected = i)}
				>
					<span class="group">{item.group}</span>
					<span class="label">
						{#each highlight(item.label, positions, item.group.length + 1) as part, j (j)}{#if part.hit}<mark>{part.text}</mark>{:else}{part.text}{/if}{/each}
					</span>
					{#if item.keys}<kbd>{formatKeys(item.keys)}</kbd>{/if}
				</li>
			{:else}
				<li class="empty" role="option" aria-selected="false" aria-disabled="true">No matching commands</li>
			{/each}
		</ul>
		<p class="hint muted"><kbd>↑</kbd><kbd>↓</kbd> navigate · <kbd>Enter</kbd> run · <kbd>Esc</kbd> close</p>
	</div>
</dialog>

<style>
	.palette {
		width: min(640px, calc(100vw - 32px));
		margin: 12vh auto auto;
		padding: 0;
		border: 1px solid var(--border);
		border-radius: 12px;
		background: var(--bg-elevated);
		color: var(--fg);
		box-shadow: var(--shadow);
	}
	.palette::backdrop {
		background: rgb(2 6 23 / 0.45);
	}
	.query {
		width: 100%;
		padding: 14px 16px;
		border: 0;
		border-bottom: 1px solid var(--border);
		background: transparent;
		font-size: 16px;
		outline: none;
	}
	ul {
		list-style: none;
		margin: 0;
		padding: 6px;
		max-height: 50vh;
		overflow-y: auto;
	}
	li {
		display: flex;
		align-items: center;
		gap: 10px;
		padding: 8px 10px;
		border-radius: var(--radius);
		cursor: pointer;
	}
	li.selected {
		background: var(--accent-soft);
	}
	.group {
		min-width: 90px;
		font-size: 12px;
		color: var(--fg-muted);
	}
	.label {
		flex: 1;
	}
	mark {
		background: none;
		color: var(--accent);
		font-weight: 700;
	}
	.empty {
		color: var(--fg-muted);
		cursor: default;
	}
	.hint {
		margin: 0;
		padding: 8px 14px;
		border-top: 1px solid var(--border);
		font-size: 12px;
	}
</style>
