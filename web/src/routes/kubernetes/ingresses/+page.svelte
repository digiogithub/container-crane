<script lang="ts">
	import ResourceList from '#lib/components/ResourceList.svelte';
	import type { Column } from '#lib/components/table.ts';
	import { age, kube, yamlHref, type Ingress } from '#lib/api/kube.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { kubeNs } from '#lib/stores/kube-namespace.svelte.ts';

	const api = kube(envs.selectedId!);
	const ns = kubeNs.current;
	const hosts = (i: Ingress) => [...new Set((i.spec?.rules ?? []).map((r) => r.host ?? '*'))].join(', ');
	const backends = (i: Ingress) =>
		(i.spec?.rules ?? [])
			.flatMap((r) => (r.http?.paths ?? []).map((p) => `${p.path ?? '/'} → ${p.backend?.service?.name ?? '?'}:${p.backend?.service?.port?.number ?? p.backend?.service?.port?.name ?? ''}`))
			.join(', ');
	const address = (i: Ingress) => (i.status?.loadBalancer?.ingress ?? []).map((a) => a.ip ?? a.hostname).join(', ');

	const columns: Column<Ingress>[] = [
		{ id: 'name', header: 'Name', value: (i) => i.metadata.name, width: 'minmax(160px, 1.5fr)' },
		{ id: 'namespace', header: 'Namespace', value: (i) => i.metadata.namespace ?? '', width: 'minmax(100px, 1fr)' },
		{ id: 'class', header: 'Class', value: (i) => i.spec?.ingressClassName ?? '', width: '100px' },
		{ id: 'hosts', header: 'Hosts', value: hosts, width: 'minmax(160px, 1.5fr)' },
		{ id: 'paths', header: 'Paths', value: backends, width: 'minmax(200px, 2fr)' },
		{ id: 'address', header: 'Address', value: address, width: '130px' },
		{ id: 'tls', header: 'TLS', value: (i) => (i.spec?.tls?.length ? 'yes' : ''), width: '50px' },
		{ id: 'age', header: 'Age', value: (i) => i.metadata.creationTimestamp ?? '', format: (i) => age(i.metadata.creationTimestamp), width: '70px', align: 'end' }
	];
</script>

<ResourceList title="Ingresses" load={() => api.ingresses(ns)} {columns} key={(i) => i.metadata.uid}>
	{#snippet cell(i, column)}
		{#if column.id === 'name'}<a href={yamlHref('ingresses', i.metadata)}>{i.metadata.name}</a>{:else}{column.format ? column.format(i) : String(column.value(i) ?? '')}{/if}
	{/snippet}
</ResourceList>
