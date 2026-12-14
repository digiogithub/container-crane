<script lang="ts">
	import { onMount } from 'svelte';

	let needRefresh = $state(false);
	let offlineReady = $state(false);
	let update: ((reload?: boolean) => Promise<void>) | null = null;

	onMount(() => {
		// The service worker only exists in production builds.
		if (import.meta.env.DEV || !('serviceWorker' in navigator)) return;
		let unsubscribe: Array<() => void> = [];
		void import('virtual:pwa-register/svelte').then(({ useRegisterSW }) => {
			const sw = useRegisterSW({
				immediate: true,
				onRegisterError: (error) => console.warn('service worker registration failed', error)
			});
			update = sw.updateServiceWorker;
			unsubscribe = [sw.needRefresh.subscribe((v) => (needRefresh = v)), sw.offlineReady.subscribe((v) => (offlineReady = v))];
		});
		return () => unsubscribe.forEach((u) => u());
	});

	function dismiss() {
		needRefresh = false;
		offlineReady = false;
	}
</script>

{#if needRefresh || offlineReady}
	<div class="toast" role="status" aria-live="polite">
		{#if needRefresh}
			<span>A new version of container-crane is available.</span>
			<button class="btn primary" type="button" onclick={() => update?.(true)}>Reload</button>
		{:else}
			<span>Ready to work offline.</span>
		{/if}
		<button class="btn" type="button" onclick={dismiss}>Dismiss</button>
	</div>
{/if}

<style>
	.toast {
		position: fixed;
		right: 16px;
		bottom: 16px;
		z-index: 50;
		display: flex;
		align-items: center;
		gap: 10px;
		padding: 12px 14px;
		border: 1px solid var(--border);
		border-radius: var(--radius);
		background: var(--bg-elevated);
		box-shadow: var(--shadow);
	}
</style>
