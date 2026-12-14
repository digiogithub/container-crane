<script lang="ts">
	import { confirmer } from '#lib/stores/confirm.svelte.ts';

	let dialog: HTMLDialogElement;
	let option = $state(false);
	const req = $derived(confirmer.pending);

	$effect(() => {
		if (req && !dialog.open) {
			option = false;
			dialog.showModal();
		} else if (!req && dialog.open) dialog.close();
	});
</script>

<dialog bind:this={dialog} class="confirm" aria-labelledby="confirm-title" aria-describedby="confirm-message" onclose={() => confirmer.pending && confirmer.settle(false)}>
	{#if req}
		<form
			method="dialog"
			onsubmit={(e) => {
				e.preventDefault();
				confirmer.settle(true, option);
			}}
		>
			<h2 id="confirm-title">{req.title}</h2>
			<p id="confirm-message">{req.message}</p>
			{#if req.option}
				<label class="option"><input type="checkbox" bind:checked={option} /> {req.option}</label>
			{/if}
			<div class="actions">
				<button class="btn" type="button" onclick={() => confirmer.settle(false)}>Cancel</button>
				<!-- svelte-ignore a11y_autofocus -->
				<button class="btn" class:danger={req.danger} class:primary={!req.danger} type="submit" autofocus>{req.confirmLabel ?? 'Confirm'}</button>
			</div>
		</form>
	{/if}
</dialog>

<style>
	.confirm {
		width: min(440px, calc(100vw - 32px));
		padding: 18px 20px;
		border: 1px solid var(--border);
		border-radius: 12px;
		background: var(--bg-elevated);
		color: var(--fg);
		box-shadow: var(--shadow);
	}
	.confirm::backdrop {
		background: rgb(2 6 23 / 0.45);
	}
	h2 {
		margin: 0 0 8px;
		font-size: 16px;
	}
	p {
		margin: 0 0 12px;
		overflow-wrap: anywhere;
	}
	.option {
		display: flex;
		gap: 8px;
		margin-bottom: 12px;
	}
	.actions {
		display: flex;
		justify-content: flex-end;
		gap: 8px;
	}
</style>
