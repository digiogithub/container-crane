<script lang="ts">
	import { formatKeys, shortcuts, type Shortcut } from '#lib/commands/shortcuts.ts';

	let { open = $bindable() }: { open: boolean } = $props();
	let dialog: HTMLDialogElement;
	let list = $state<Shortcut[]>([]);

	const groups = $derived.by(() => {
		const map = new Map<string, Shortcut[]>();
		for (const s of list) {
			const g = s.group ?? 'General';
			map.set(g, [...(map.get(g) ?? []), s]);
		}
		return [...map.entries()];
	});

	$effect(() => {
		if (open && !dialog.open) {
			list = shortcuts.list();
			dialog.showModal();
		} else if (!open && dialog.open) {
			dialog.close();
		}
	});
</script>

<dialog bind:this={dialog} class="help" aria-labelledby="help-title" onclose={() => (open = false)} onclick={(e) => e.target === dialog && (open = false)}>
	<header>
		<h2 id="help-title">Keyboard shortcuts</h2>
		<button class="btn" type="button" onclick={() => (open = false)} aria-label="Close">Esc</button>
	</header>
	{#each groups as [group, items] (group)}
		<h3>{group}</h3>
		<dl>
			{#each items as s (s.id)}
				<dt><kbd>{formatKeys(s.keys)}</kbd></dt>
				<dd>{s.description}</dd>
			{/each}
		</dl>
	{/each}
</dialog>

<style>
	.help {
		width: min(560px, calc(100vw - 32px));
		padding: 16px 20px 20px;
		border: 1px solid var(--border);
		border-radius: 12px;
		background: var(--bg-elevated);
		color: var(--fg);
		box-shadow: var(--shadow);
	}
	.help::backdrop {
		background: rgb(2 6 23 / 0.45);
	}
	header {
		display: flex;
		justify-content: space-between;
		align-items: center;
	}
	h2 {
		margin: 0;
		font-size: 18px;
	}
	h3 {
		margin: 16px 0 6px;
		font-size: 12px;
		text-transform: uppercase;
		letter-spacing: 0.06em;
		color: var(--fg-muted);
	}
	dl {
		display: grid;
		grid-template-columns: max-content 1fr;
		gap: 6px 16px;
		margin: 0;
	}
	dd {
		margin: 0;
	}
</style>
