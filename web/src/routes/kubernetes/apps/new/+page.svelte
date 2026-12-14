<script lang="ts">
	import AppEditor from '../AppEditor.svelte';
	import { newApp } from '#lib/kube-app.ts';
	import { kubeNs } from '#lib/stores/kube-namespace.svelte.ts';

	const initial = newApp(kubeNs.current || 'default');
</script>

<svelte:head><title>Create an application · Kubernetes · container-crane</title></svelte:head>

<div class="page-header">
	<h1><a class="crumb" href="/kubernetes/deployments">Deployments</a> / Create an application</h1>
</div>

<AppEditor {initial} />

<style>
	.crumb {
		color: var(--fg-muted);
		text-decoration: none;
		font-weight: normal;
	}
</style>
