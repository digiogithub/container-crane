<script lang="ts">
	import type { Snippet } from 'svelte';
	import { page } from '$app/state';
	import EnvGate from '#lib/components/EnvGate.svelte';
	import { kubeNav } from '#lib/commands/navigation.ts';
	import { kubeNs } from '#lib/stores/kube-namespace.svelte.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { downloadKubeconfig } from '#lib/kubeconfig-download.ts';

	let { children: content }: { children: Snippet } = $props();

	$effect(() => {
		const id = envs.selectedId;
		if (id != null && envs.selectedFamily === 'kubernetes') void kubeNs.load(id);
	});

	const clusterScoped = $derived(['/kubernetes/nodes', '/kubernetes/namespaces', '/kubernetes/cluster'].some((p) => page.url.pathname.startsWith(p)));
	const detail = $derived(/^\/kubernetes\/(pods\/[^/]+\/[^/]+|nodes\/[^/]+|yaml|shell|helm\/[^/]+|apps\/|cluster)/.test(page.url.pathname));
</script>

<nav class="tabs" aria-label="Kubernetes">
	{#each kubeNav as item (item.id)}
		<a href={item.href} aria-current={page.url.pathname.startsWith(item.href) ? 'page' : undefined}>{item.label}</a>
	{/each}
</nav>

<EnvGate family="kubernetes">
	{#snippet children()}
		{#if !detail}
			<div class="toolbar">
				{#if !clusterScoped}
					<div class="ns">
						<label for="k8s-ns" class="muted">Namespace</label>
						<select id="k8s-ns" class="input" value={kubeNs.current} onchange={(e) => kubeNs.set(e.currentTarget.value)}>
							<option value="">All namespaces</option>
							{#each kubeNs.names as ns (ns)}<option value={ns}>{ns}</option>{/each}
							{#if kubeNs.current && !kubeNs.names.includes(kubeNs.current)}<option value={kubeNs.current}>{kubeNs.current}</option>{/if}
						</select>
					</div>
				{/if}
				<a class="btn small kubeconfig" href="/kubernetes/shell" title="kubectl in a pod with your permissions">kubectl shell</a>
				<button
					class="btn small"
					type="button"
					title="kubeconfig for this cluster through this server, with your permissions"
					onclick={() => envs.selectedId != null && downloadKubeconfig([envs.selectedId])}>Download kubeconfig</button
				>
			</div>
		{/if}
		{#key kubeNs.current}
			{@render content()}
		{/key}
	{/snippet}
</EnvGate>

<style>
	.toolbar {
		display: flex;
		align-items: center;
		flex-wrap: wrap;
		gap: 8px;
		margin-bottom: 12px;
	}
	.ns {
		display: flex;
		align-items: center;
		gap: 8px;
	}
	.kubeconfig {
		margin-left: auto;
	}
</style>
