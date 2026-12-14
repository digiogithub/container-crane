<script lang="ts">
	import ResourceList from '#lib/components/ResourceList.svelte';
	import Badge from '#lib/components/Badge.svelte';
	import type { Column } from '#lib/components/table.ts';
	import type { ApiResult } from '#lib/api/client.ts';
	import { helm, type HelmReleaseSummary } from '#lib/api/helm.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { kubeNs } from '#lib/stores/kube-namespace.svelte.ts';
	import { parseHelmTime, releaseStatusTone } from '#lib/helm.ts';
	import { age, dateTime } from '#lib/format.ts';

	const api = helm(envs.selectedId!);
	const ns = kubeNs.current;

	async function load(): Promise<ApiResult<{ items: HelmReleaseSummary[] }>> {
		const r = await api.list(ns);
		return r.ok ? { ok: true, data: { items: r.data ?? [] } } : r;
	}

	const href = (r: HelmReleaseSummary) => `/kubernetes/helm/${encodeURIComponent(r.namespace)}/${encodeURIComponent(r.name)}`;
	/** Unix seconds (the format helpers take seconds). */
	const updated = (r: HelmReleaseSummary) => parseHelmTime(r.updated) / 1000;

	const columns: Column<HelmReleaseSummary>[] = [
		{ id: 'name', header: 'Name', value: (r) => r.name, width: 'minmax(160px, 2fr)' },
		{ id: 'namespace', header: 'Namespace', value: (r) => r.namespace, width: 'minmax(100px, 1fr)' },
		{ id: 'chart', header: 'Chart', value: (r) => r.chart, width: 'minmax(160px, 2fr)' },
		{ id: 'app', header: 'App version', value: (r) => r.app_version, width: '110px' },
		{ id: 'revision', header: 'Revision', value: (r) => Number(r.revision), width: '80px', align: 'end' },
		{ id: 'status', header: 'Status', value: (r) => r.status, width: '130px' },
		{ id: 'updated', header: 'Updated', value: updated, format: (r) => age(updated(r)), width: '90px', align: 'end' }
	];
</script>

<ResourceList title="Helm releases" {load} {columns} key={(r) => `${r.namespace}/${r.name}`} interval={15_000}>
	{#snippet actions()}
		<a class="btn primary" href="/kubernetes/helm/new">Install a chart</a>
	{/snippet}
	{#snippet cell(r, column)}
		{#if column.id === 'name'}
			<a href={href(r)}>{r.name}</a>
		{:else if column.id === 'status'}
			<Badge tone={releaseStatusTone(r.status)}>{r.status}</Badge>
		{:else if column.id === 'updated'}
			<span title={dateTime(updated(r))}>{age(updated(r))}</span>
		{:else}{String(column.value(r) ?? '')}{/if}
	{/snippet}
</ResourceList>

<style>
	a.btn {
		text-decoration: none;
	}
</style>
