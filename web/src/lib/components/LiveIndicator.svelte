<script lang="ts">
	import type { LiveState } from '#lib/stores/docker-events.ts';

	let { state }: { state: LiveState } = $props();
	const text: Record<LiveState, string> = { connecting: 'Connecting…', live: 'Live', reconnecting: 'Reconnecting…', failed: 'Live updates unavailable' };
</script>

<span class="live {state}" role="status" title="Updates from the event stream">{text[state]}</span>

<style>
	.live {
		display: inline-flex;
		align-items: center;
		gap: 6px;
		font-size: 12px;
		color: var(--fg-muted);
	}
	.live::before {
		content: '';
		width: 8px;
		height: 8px;
		border-radius: 50%;
		background: var(--fg-muted);
	}
	.live.live::before {
		background: var(--ok);
	}
	.reconnecting::before,
	.connecting::before {
		background: var(--warn);
	}
	.failed::before {
		background: var(--danger);
	}
</style>
