<script lang="ts">
	import type { Snippet } from 'svelte';

	/** `ok` green, `warn` amber, `danger` red, `muted` grey, `info` blue. */
	let { tone = 'muted', children }: { tone?: 'ok' | 'warn' | 'danger' | 'muted' | 'info'; children: Snippet } = $props();
</script>

<span class="badge {tone}">{@render children()}</span>

<style>
	.badge {
		display: inline-flex;
		align-items: center;
		gap: 4px;
		padding: 1px 8px;
		border-radius: 999px;
		font-size: 12px;
		font-weight: 600;
		background: var(--bg-muted);
		color: var(--fg-muted);
		white-space: nowrap;
	}
	.badge::before {
		content: '';
		width: 6px;
		height: 6px;
		border-radius: 50%;
		background: currentColor;
	}
	.ok {
		color: var(--ok);
	}
	.warn {
		color: var(--warn);
	}
	.danger {
		color: var(--danger);
	}
	.info {
		color: var(--info);
	}
</style>
