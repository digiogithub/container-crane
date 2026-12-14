<script lang="ts">
	import type { ApiError } from '#lib/api/client.ts';

	let { error, onretry }: { error: ApiError; onretry?: () => void } = $props();

	const title = $derived(
		{
			forbidden: 'You do not have permission to see this.',
			not_found: 'Not found.',
			offline: 'Server unreachable.',
			timeout: 'The server took too long to answer.',
			server: 'The server reported an error.'
		}[error.kind as string] ?? 'Request failed.'
	);
</script>

<div class="card error-state" role="alert">
	<strong>{title}</strong>
	<span class="muted">{error.text}</span>
	{#if onretry}<button class="btn" type="button" onclick={onretry}>Retry</button>{/if}
</div>

<style>
	.error-state {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 8px 12px;
		margin-bottom: 12px;
		border-color: var(--danger);
	}
	.error-state span {
		flex: 1;
		overflow-wrap: anywhere;
	}
</style>
