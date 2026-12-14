<script lang="ts">
	import type { Snippet } from 'svelte';

	interface Props {
		open: boolean;
		title: string;
		children: Snippet;
		/** Buttons row; when omitted only a Close button is shown. */
		actions?: Snippet;
		wide?: boolean;
		onclose?: () => void;
	}
	let { open = $bindable(), title, children, actions, wide = false, onclose }: Props = $props();

	const uid = $props.id();
	let dialog: HTMLDialogElement;

	$effect(() => {
		if (open && !dialog.open) dialog.showModal();
		else if (!open && dialog.open) dialog.close();
	});
</script>

<dialog
	bind:this={dialog}
	class="modal"
	class:wide
	aria-labelledby="{uid}-title"
	onclose={() => {
		open = false;
		onclose?.();
	}}
>
	{#if open}
		<h2 id="{uid}-title">{title}</h2>
		<div class="body">{@render children()}</div>
		<div class="actions">
			{#if actions}{@render actions()}{:else}<button class="btn" type="button" onclick={() => (open = false)}>Close</button>{/if}
		</div>
	{/if}
</dialog>

<style>
	.modal {
		width: min(520px, calc(100vw - 32px));
		padding: 18px 20px;
		border: 1px solid var(--border);
		border-radius: 12px;
		background: var(--bg-elevated);
		color: var(--fg);
		box-shadow: var(--shadow);
	}
	.modal.wide {
		width: min(820px, calc(100vw - 32px));
	}
	.modal::backdrop {
		background: rgb(2 6 23 / 0.45);
	}
	h2 {
		margin: 0 0 14px;
		font-size: 16px;
	}
	.actions {
		display: flex;
		justify-content: flex-end;
		gap: 8px;
		margin-top: 16px;
	}
	.actions:empty {
		display: none;
	}
</style>
