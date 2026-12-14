<script lang="ts">
	import ResourceList from '#lib/components/ResourceList.svelte';
	import Badge from '#lib/components/Badge.svelte';
	import Icon from '#lib/components/Icon.svelte';
	import { ICONS } from '#lib/components/icons.ts';
	import type { Column } from '#lib/components/table.ts';
	import { age, kube, podReady, podRestarts, podStatus, type Pod } from '#lib/api/kube.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { kubeNs } from '#lib/stores/kube-namespace.svelte.ts';
	import { confirmer } from '#lib/stores/confirm.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';

	const api = kube(envs.selectedId!);
	const ns = kubeNs.current;
	let list = $state<ResourceList<Pod> | null>(null);

	const href = (p: Pod) => `/kubernetes/pods/${encodeURIComponent(p.metadata.namespace ?? '')}/${encodeURIComponent(p.metadata.name)}`;
	function tone(p: Pod): 'ok' | 'warn' | 'danger' | 'muted' {
		const s = podStatus(p);
		if (s === 'Running') return 'ok';
		if (s === 'Succeeded' || s === 'Completed') return 'muted';
		if (s === 'Pending' || s === 'ContainerCreating' || s === 'PodInitializing') return 'warn';
		return 'danger';
	}

	const columns: Column<Pod>[] = [
		{ id: 'name', header: 'Name', value: (p) => p.metadata.name, width: 'minmax(200px, 2fr)' },
		{ id: 'namespace', header: 'Namespace', value: (p) => p.metadata.namespace ?? '', width: 'minmax(100px, 1fr)' },
		{ id: 'ready', header: 'Ready', value: podReady, width: '70px' },
		{ id: 'status', header: 'Status', value: podStatus, width: '150px' },
		{ id: 'restarts', header: 'Restarts', value: podRestarts, width: '80px', align: 'end' },
		{ id: 'node', header: 'Node', value: (p) => p.spec?.nodeName ?? '', width: 'minmax(100px, 1fr)' },
		{ id: 'ip', header: 'IP', value: (p) => p.status?.podIP ?? '', width: '120px' },
		{ id: 'age', header: 'Age', value: (p) => p.metadata.creationTimestamp ?? '', format: (p) => age(p.metadata.creationTimestamp), width: '70px', align: 'end' },
		{ id: 'actions', header: '', value: () => '', sortable: false, filterable: false, width: '80px' }
	];

	async function remove(p: Pod) {
		const ok = await confirmer.confirm({
			title: 'Delete pod',
			message: `Delete pod ${p.metadata.namespace}/${p.metadata.name}? A controller (Deployment, StatefulSet…) will recreate it.`,
			confirmLabel: 'Delete',
			danger: true
		});
		if (!ok) return;
		const r = await api.deletePod(p.metadata.namespace ?? 'default', p.metadata.name);
		if (r.ok) toasts.success(`Pod ${p.metadata.name} deleted.`);
		void list?.reload();
	}
</script>

<ResourceList bind:this={list} title="Pods" load={() => api.pods(ns)} {columns} key={(p) => p.metadata.uid} interval={5000}>
	{#snippet cell(p, column)}
		{#if column.id === 'name'}
			<a href={href(p)}>{p.metadata.name}</a>
		{:else if column.id === 'status'}
			<Badge tone={tone(p)}>{podStatus(p)}</Badge>
		{:else if column.id === 'actions'}
			<span class="row-actions">
				<a class="icon-btn" href="{href(p)}?tab=logs" title="Logs" aria-label="Logs of {p.metadata.name}"><Icon path={ICONS.logs} size={15} /></a>
				<button class="icon-btn danger" type="button" title="Delete" aria-label="Delete {p.metadata.name}" onclick={() => remove(p)}><Icon path={ICONS.trash} size={15} /></button>
			</span>
		{:else}
			{column.format ? column.format(p) : String(column.value(p) ?? '')}
		{/if}
	{/snippet}
</ResourceList>
