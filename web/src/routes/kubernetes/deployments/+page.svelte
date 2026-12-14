<script lang="ts">
	import ResourceList from '#lib/components/ResourceList.svelte';
	import Badge from '#lib/components/Badge.svelte';
	import Modal from '#lib/components/Modal.svelte';
	import Icon from '#lib/components/Icon.svelte';
	import { ICONS } from '#lib/components/icons.ts';
	import type { Column } from '#lib/components/table.ts';
	import { age, kube, yamlHref, type Deployment } from '#lib/api/kube.ts';
	import { editAppHref } from '#lib/kube-app.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { kubeNs } from '#lib/stores/kube-namespace.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';

	const api = kube(envs.selectedId!);
	const ns = kubeNs.current;
	let list = $state<ResourceList<Deployment> | null>(null);
	let target = $state<Deployment | null>(null);
	let replicas = $state(1);
	let scaleOpen = $state(false);
	let saving = $state(false);

	const desired = (d: Deployment) => d.spec?.replicas ?? 0;
	const ready = (d: Deployment) => d.status?.readyReplicas ?? 0;

	const columns: Column<Deployment>[] = [
		{ id: 'name', header: 'Name', value: (d) => d.metadata.name, width: 'minmax(180px, 2fr)' },
		{ id: 'namespace', header: 'Namespace', value: (d) => d.metadata.namespace ?? '', width: 'minmax(100px, 1fr)' },
		{ id: 'ready', header: 'Ready', value: (d) => `${ready(d)}/${desired(d)}`, width: '90px' },
		{ id: 'updated', header: 'Up-to-date', value: (d) => d.status?.updatedReplicas ?? 0, width: '100px', align: 'end' },
		{ id: 'available', header: 'Available', value: (d) => d.status?.availableReplicas ?? 0, width: '90px', align: 'end' },
		{ id: 'age', header: 'Age', value: (d) => d.metadata.creationTimestamp ?? '', format: (d) => age(d.metadata.creationTimestamp), width: '70px', align: 'end' },
		{ id: 'actions', header: '', value: () => '', sortable: false, filterable: false, width: '80px' }
	];

	function openScale(d: Deployment) {
		target = d;
		replicas = desired(d);
		scaleOpen = true;
	}

	async function scale(e: SubmitEvent) {
		e.preventDefault();
		if (!target?.metadata.namespace) return;
		saving = true;
		const r = await api.scale(target.metadata.namespace, target.metadata.name, Math.max(0, Math.floor(replicas)));
		saving = false;
		if (!r.ok) return;
		toasts.success(`${target.metadata.name} scaled to ${replicas}.`);
		scaleOpen = false;
		void list?.reload();
	}
</script>

<ResourceList bind:this={list} title="Deployments" load={() => api.deployments(ns)} {columns} key={(d) => d.metadata.uid} interval={5000}>
	{#snippet actions()}
		<a class="btn primary" href="/kubernetes/apps/new">Create application</a>
	{/snippet}
	{#snippet cell(d, column)}
		{#if column.id === 'name'}
			<a href={yamlHref('deployments', d.metadata)}>{d.metadata.name}</a>
		{:else if column.id === 'ready'}
			<Badge tone={ready(d) >= desired(d) ? (desired(d) === 0 ? 'muted' : 'ok') : 'warn'}>{ready(d)}/{desired(d)}</Badge>
		{:else if column.id === 'actions'}
			<a class="icon-btn" href={editAppHref('Deployment', d.metadata.namespace ?? 'default', d.metadata.name)} title="Edit" aria-label="Edit {d.metadata.name}"
				><Icon path={ICONS.edit} size={15} /></a
			>
			<button class="icon-btn" type="button" title="Scale" aria-label="Scale {d.metadata.name}" onclick={() => openScale(d)}><Icon path={ICONS.scale} size={15} /></button>
		{:else}
			{column.format ? column.format(d) : String(column.value(d) ?? '')}
		{/if}
	{/snippet}
</ResourceList>

<Modal bind:open={scaleOpen} title="Scale {target?.metadata.name ?? ''}">
	<form id="scale-form" class="form" onsubmit={scale}>
		<label>Replicas <input class="input" type="number" min="0" max="1000" required bind:value={replicas} /></label>
	</form>
	{#snippet actions()}
		<button class="btn" type="button" onclick={() => (scaleOpen = false)}>Cancel</button>
		<button class="btn primary" type="submit" form="scale-form" disabled={saving}>{saving ? 'Scaling…' : 'Scale'}</button>
	{/snippet}
</Modal>
