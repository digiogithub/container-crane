<script lang="ts">
	import type { KubeMetrics } from '#lib/stores/kube-metrics.svelte.ts';

	// Why there are no usage metrics, when there are none: metrics-server missing,
	// not answering, refused or failing. Renders nothing while loading or ready.
	let { metrics }: { metrics: KubeMetrics } = $props();
</script>

{#if metrics.state === 'missing'}
	<div class="card empty" role="status">
		<strong>metrics-server is not installed in this cluster.</strong>
		<span class="muted">CPU and memory charts need the Kubernetes metrics API (<code>metrics.k8s.io</code>). Install metrics-server, for example from its Helm chart, and this page starts showing usage within a minute.</span>
	</div>
{:else if metrics.state === 'unavailable'}
	<div class="card empty" role="status">
		<strong>metrics-server is installed but not answering.</strong>
		<span class="muted">It may still be starting, or its pod may be failing. Retrying every few seconds. {metrics.detail}</span>
	</div>
{:else if metrics.state === 'forbidden'}
	<div class="card empty" role="status">
		<strong>You do not have permission to read usage metrics here.</strong>
		<span class="muted">{metrics.detail}</span>
	</div>
{:else if metrics.state === 'error'}
	<div class="card empty" role="status">
		<strong>Usage metrics could not be loaded.</strong>
		<span class="muted">{metrics.detail} Retrying every few seconds.</span>
	</div>
{/if}

<style>
	.empty {
		display: flex;
		flex-direction: column;
		gap: 4px;
		margin-bottom: 16px;
	}
</style>
