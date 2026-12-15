<script lang="ts">
	import ResourceList from '#lib/components/ResourceList.svelte';
	import Badge from '#lib/components/Badge.svelte';
	import Modal from '#lib/components/Modal.svelte';
	import Icon from '#lib/components/Icon.svelte';
	import WorkloadPods from '#lib/components/WorkloadPods.svelte';
	import { ICONS } from '#lib/components/icons.ts';
	import type { Column } from '#lib/components/table.ts';
	import { age, kube, yamlHref, type StatefulSet } from '#lib/api/kube.ts';
	import { selectorOf } from '#lib/kube-workloads.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { kubeNs } from '#lib/stores/kube-namespace.svelte.ts';
	import { confirmer } from '#lib/stores/confirm.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';

	const env = envs.selectedId!;
	const api = kube(env);
	const ns = kubeNs.current;
	let list = $state<ResourceList<StatefulSet> | null>(null);
	let target = $state<StatefulSet | null>(null);
	let replicas = $state(1);
	let scaleOpen = $state(false);
	let podsOpen = $state(false);
	let saving = $state(false);

	const desired = (s: StatefulSet) => s.spec?.replicas ?? 1;
	const ready = (s: StatefulSet) => s.status?.readyReplicas ?? 0;
	const images = (s: StatefulSet) => [...new Set((s.spec?.template?.spec?.containers ?? []).map((c) => c.image))].join(', ');

	const columns: Column<StatefulSet>[] = [
		{ id: 'name', header: 'Name', value: (s) => s.metadata.name, width: 'minmax(180px, 2fr)' },
		{ id: 'namespace', header: 'Namespace', value: (s) => s.metadata.namespace ?? '', width: 'minmax(100px, 1fr)' },
		{ id: 'ready', header: 'Ready', value: (s) => `${ready(s)}/${desired(s)}`, width: '90px' },
		{ id: 'updated', header: 'Up-to-date', value: (s) => s.status?.updatedReplicas ?? 0, width: '100px', align: 'end' },
		{ id: 'image', header: 'Image', value: images, width: 'minmax(180px, 2fr)' },
		{ id: 'age', header: 'Age', value: (s) => s.metadata.creationTimestamp ?? '', format: (s) => age(s.metadata.creationTimestamp), width: '70px', align: 'end' },
		{ id: 'actions', header: '', value: () => '', sortable: false, filterable: false, width: '110px' }
	];

	function openScale(s: StatefulSet) {
		target = s;
		replicas = desired(s);
		scaleOpen = true;
	}

	function openPods(s: StatefulSet) {
		target = s;
		podsOpen = true;
	}

	async function scale(e: SubmitEvent) {
		e.preventDefault();
		if (!target?.metadata.namespace) return;
		saving = true;
		const n = Math.max(0, Math.floor(replicas));
		const r = await api.scale(target.metadata.namespace, target.metadata.name, n, 'statefulsets');
		saving = false;
		if (!r.ok) return;
		toasts.success(`${target.metadata.name} scaled to ${n}.`);
		scaleOpen = false;
		void list?.reload();
	}

	async function restart(s: StatefulSet) {
		const ok = await confirmer.confirm({
			title: 'Rolling restart',
			message: `Restart ${s.metadata.namespace}/${s.metadata.name}? Its pods are replaced one by one, highest ordinal first.`,
			confirmLabel: 'Restart'
		});
		if (!ok) return;
		const r = await api.restart('statefulsets', s.metadata.namespace ?? 'default', s.metadata.name);
		if (r.ok) toasts.success(`${s.metadata.name} is restarting.`);
		void list?.reload();
	}
</script>

<ResourceList bind:this={list} title="StatefulSets" load={() => api.statefulSets(ns)} {columns} key={(s) => s.metadata.uid} interval={5000}>
	{#snippet cell(s, column)}
		{#if column.id === 'name'}
			<a href={yamlHref('statefulsets', s.metadata)}>{s.metadata.name}</a>
		{:else if column.id === 'ready'}
			<Badge tone={ready(s) >= desired(s) ? (desired(s) === 0 ? 'muted' : 'ok') : 'warn'}>{ready(s)}/{desired(s)}</Badge>
		{:else if column.id === 'image'}
			<span class="mono" title={images(s)}>{images(s)}</span>
		{:else if column.id === 'actions'}
			<span class="row-actions">
				<button class="icon-btn" type="button" title="Pods" aria-label="Pods of {s.metadata.name}" onclick={() => openPods(s)}><Icon path={ICONS.logs} size={15} /></button>
				<button class="icon-btn" type="button" title="Scale" aria-label="Scale {s.metadata.name}" onclick={() => openScale(s)}><Icon path={ICONS.scale} size={15} /></button>
				<button class="icon-btn" type="button" title="Rolling restart" aria-label="Restart {s.metadata.name}" onclick={() => restart(s)}><Icon path={ICONS.restart} size={15} /></button>
			</span>
		{:else}
			{column.format ? column.format(s) : String(column.value(s) ?? '')}
		{/if}
	{/snippet}
</ResourceList>

<Modal bind:open={scaleOpen} title="Scale {target?.metadata.name ?? ''}">
	<form id="sts-scale-form" class="form" onsubmit={scale}>
		<label>Replicas <input class="input" type="number" min="0" max="1000" required bind:value={replicas} /></label>
	</form>
	{#snippet actions()}
		<button class="btn" type="button" onclick={() => (scaleOpen = false)}>Cancel</button>
		<button class="btn primary" type="submit" form="sts-scale-form" disabled={saving}>{saving ? 'Scaling…' : 'Scale'}</button>
	{/snippet}
</Modal>

{#if target}
	<WorkloadPods
		bind:open={podsOpen}
		{env}
		namespace={target.metadata.namespace ?? 'default'}
		selector={selectorOf(target.spec?.selector?.matchLabels)}
		title="Pods of {target.metadata.name}"
	/>
{/if}
