<script lang="ts">
	import ResourceList from '#lib/components/ResourceList.svelte';
	import type { Column } from '#lib/components/table.ts';
	import { age, kube, yamlHref, type Service } from '#lib/api/kube.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { kubeNs } from '#lib/stores/kube-namespace.svelte.ts';

	const api = kube(envs.selectedId!);
	const ns = kubeNs.current;
	const ports = (s: Service) =>
		(s.spec?.ports ?? []).map((p) => `${p.port}${p.nodePort ? `:${p.nodePort}` : ''}${p.targetPort != null && p.targetPort !== p.port ? `→${p.targetPort}` : ''}/${p.protocol ?? 'TCP'}`).join(', ');

	const columns: Column<Service>[] = [
		{ id: 'name', header: 'Name', value: (s) => s.metadata.name, width: 'minmax(180px, 2fr)' },
		{ id: 'namespace', header: 'Namespace', value: (s) => s.metadata.namespace ?? '', width: 'minmax(100px, 1fr)' },
		{ id: 'type', header: 'Type', value: (s) => s.spec?.type ?? '', width: '110px' },
		{ id: 'ip', header: 'Cluster IP', value: (s) => s.spec?.clusterIP ?? '', width: '130px' },
		{ id: 'ports', header: 'Ports', value: ports, width: 'minmax(140px, 1.5fr)' },
		{ id: 'age', header: 'Age', value: (s) => s.metadata.creationTimestamp ?? '', format: (s) => age(s.metadata.creationTimestamp), width: '70px', align: 'end' }
	];
</script>

<ResourceList title="Services" load={() => api.services(ns)} {columns} key={(s) => s.metadata.uid}>
	{#snippet cell(s, column)}
		{#if column.id === 'name'}<a href={yamlHref('services', s.metadata)}>{s.metadata.name}</a>{:else}{column.format ? column.format(s) : String(column.value(s) ?? '')}{/if}
	{/snippet}
</ResourceList>
