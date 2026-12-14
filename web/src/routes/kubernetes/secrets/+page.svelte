<script lang="ts">
	import ResourceList from '#lib/components/ResourceList.svelte';
	import Modal from '#lib/components/Modal.svelte';
	import type { Column } from '#lib/components/table.ts';
	import { age, decodeSecretValue, kube, yamlHref, type Secret } from '#lib/api/kube.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { kubeNs } from '#lib/stores/kube-namespace.svelte.ts';

	const api = kube(envs.selectedId!);
	const ns = kubeNs.current;
	let selected = $state<Secret | null>(null);
	let open = $state(false);
	let revealed = $state<Record<string, boolean>>({});

	const keys = (s: Secret) => Object.keys(s.data ?? {});
	const columns: Column<Secret>[] = [
		{ id: 'name', header: 'Name', value: (s) => s.metadata.name, width: 'minmax(180px, 2fr)' },
		{ id: 'namespace', header: 'Namespace', value: (s) => s.metadata.namespace ?? '', width: 'minmax(100px, 1fr)' },
		{ id: 'type', header: 'Type', value: (s) => s.type ?? '', width: 'minmax(160px, 1.5fr)' },
		{ id: 'keys', header: 'Keys', value: (s) => keys(s).length, format: (s) => keys(s).join(', '), width: 'minmax(160px, 1.5fr)' },
		{ id: 'age', header: 'Age', value: (s) => s.metadata.creationTimestamp ?? '', format: (s) => age(s.metadata.creationTimestamp), width: '70px', align: 'end' }
	];

	function show(s: Secret) {
		selected = s;
		revealed = {};
		open = true;
	}
</script>

<ResourceList title="Secrets" load={() => api.secrets(ns)} {columns} key={(s) => s.metadata.uid}>
	{#snippet cell(s, column)}
		{#if column.id === 'name'}
			<button type="button" class="link" onclick={() => show(s)}>{s.metadata.name}</button>
		{:else}{column.format ? column.format(s) : String(column.value(s) ?? '')}{/if}
	{/snippet}
</ResourceList>

<Modal bind:open title="{selected?.metadata.namespace}/{selected?.metadata.name}" wide>
	{#if selected}
		<p class="muted">Type {selected.type}. Values are hidden until you reveal them.</p>
		<table class="simple">
			<tbody>
				{#each Object.entries(selected.data ?? {}) as [k, v] (k)}
					{@const decoded = decodeSecretValue(v)}
					<tr>
						<td class="mono key">{k}</td>
						<td class="mono value">{#if revealed[k]}<pre>{decoded.text}</pre>{:else}••••••••{/if}</td>
						<td><button class="btn small" type="button" aria-label="{revealed[k] ? 'Hide' : 'Reveal'} {k}" onclick={() => (revealed = { ...revealed, [k]: !revealed[k] })}>{revealed[k] ? 'Hide' : 'Reveal'}</button></td>
					</tr>
				{:else}
					<tr><td class="muted">No data.</td></tr>
				{/each}
			</tbody>
		</table>
		<p><a href={yamlHref('secrets', selected.metadata)}>View YAML (masked)</a></p>
	{/if}
</Modal>

<style>
	.link {
		padding: 0;
		border: 0;
		background: none;
		color: var(--accent);
		cursor: pointer;
	}
	.key {
		width: 30%;
	}
	.value pre {
		margin: 0;
		white-space: pre-wrap;
		max-height: 200px;
		overflow: auto;
	}
</style>
