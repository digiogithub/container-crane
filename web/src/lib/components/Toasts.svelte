<script lang="ts">
	import { toasts } from '#lib/stores/toast.svelte.ts';
</script>

<div class="toasts" aria-live="polite" aria-relevant="additions">
	{#each toasts.items as toast (toast.id)}
		<div class="toast {toast.kind}" role={toast.kind === 'error' ? 'alert' : 'status'}>
			<span>{toast.text}</span>
			<button type="button" class="close" aria-label="Dismiss" onclick={() => toasts.dismiss(toast.id)}>×</button>
		</div>
	{/each}
</div>

<style>
	.toasts {
		position: fixed;
		right: 16px;
		bottom: 16px;
		z-index: 90;
		display: flex;
		flex-direction: column;
		gap: 8px;
		max-width: min(440px, calc(100vw - 32px));
	}
	.toast {
		display: flex;
		align-items: flex-start;
		gap: 10px;
		padding: 10px 12px;
		border: 1px solid var(--border);
		border-left: 4px solid var(--info);
		border-radius: var(--radius);
		background: var(--bg-elevated);
		box-shadow: var(--shadow);
		overflow-wrap: anywhere;
	}
	.toast span {
		flex: 1;
	}
	.success {
		border-left-color: var(--ok);
	}
	.warn {
		border-left-color: var(--warn);
	}
	.error {
		border-left-color: var(--danger);
	}
	.close {
		border: 0;
		background: none;
		cursor: pointer;
		font-size: 16px;
		line-height: 1;
		color: var(--fg-muted);
	}
</style>
