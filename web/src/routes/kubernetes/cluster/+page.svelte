<script lang="ts">
	import { onMount } from 'svelte';
	import Badge from '#lib/components/Badge.svelte';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import type { ApiError } from '#lib/api/client.ts';
	import { describeError, helper, isDefaultStorageClass, type IngressController, type StorageClass } from '#lib/api/kube-apply.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';

	// Cluster settings the server supports: which ingress classes applications may use,
	// and the default storage class. Changes need the environment management permission;
	// the server enforces it and the page reports its answer.
	const h = helper(envs.selectedId!);

	let classes = $state<IngressController[]>([]);
	let allowed = $state<Record<string, boolean>>({});
	let classesError = $state<ApiError | null>(null);
	let storage = $state<StorageClass[]>([]);
	let storageError = $state<ApiError | null>(null);
	let saveError = $state<string | null>(null);
	let busy = $state<string | null>(null);

	async function loadClasses() {
		const r = await h.ingressControllers();
		if (!r.ok) return void (classesError = r.error);
		classesError = null;
		classes = r.data ?? [];
		allowed = Object.fromEntries(classes.map((c) => [c.ClassName, !c.Blocked]));
	}

	async function loadStorage() {
		const r = await h.storageClasses();
		if (!r.ok) return void (storageError = r.error);
		storageError = null;
		storage = r.data?.items ?? [];
	}

	onMount(() => {
		void loadClasses();
		void loadStorage();
	});

	const dirty = $derived(classes.some((c) => allowed[c.ClassName] !== !c.Blocked));

	function refusal(e: ApiError): string {
		return e.kind === 'forbidden' ? `Only users who manage this environment can change cluster settings. ${describeError(e)}` : describeError(e);
	}

	async function saveClasses() {
		busy = 'classes';
		saveError = null;
		const r = await h.updateIngressControllers(classes.map((c) => ({ Name: c.Name, ClassName: c.ClassName, Type: c.Type, Availability: allowed[c.ClassName] ?? true })));
		busy = null;
		if (!r.ok) return void (saveError = refusal(r.error));
		toasts.success('Ingress class policy saved.');
		void loadClasses();
	}

	async function makeDefault(name: string) {
		busy = `sc:${name}`;
		saveError = null;
		const r = await h.setDefaultStorageClass(name);
		busy = null;
		if (!r.ok) return void (saveError = refusal(r.error));
		toasts.success(`${name} is now the default storage class.`);
		void loadStorage();
	}
</script>

<svelte:head><title>Cluster settings · Kubernetes · container-crane</title></svelte:head>

<div class="page-header">
	<h1>Cluster settings</h1>
</div>

<p class="muted">Changes here need the environment management permission (environment administrators).</p>
{#if saveError}<p class="form-error" role="alert">{saveError}</p>{/if}

<section class="card">
	<h2>Ingress classes</h2>
	<p class="muted small">Classes that are not allowed cannot be used by users without environment management when they create or edit ingresses.</p>
	{#if classesError}
		<ErrorState error={classesError} onretry={loadClasses} />
	{:else if !classes.length}
		<p class="muted">No ingress class in this cluster.</p>
	{:else}
		<table class="table">
			<thead><tr><th>Class</th><th>Controller</th><th>Type</th><th>In use</th><th>Allowed</th></tr></thead>
			<tbody>
				{#each classes as c (c.ClassName)}
					<tr>
						<td class="mono">{c.ClassName}</td>
						<td class="mono small">{c.Name}</td>
						<td>{c.Type}</td>
						<td>{#if c.Used}<Badge tone="info">used</Badge>{/if}</td>
						<td><input type="checkbox" aria-label="Allow {c.ClassName}" bind:checked={allowed[c.ClassName]} /></td>
					</tr>
				{/each}
			</tbody>
		</table>
		<div class="btn-row">
			<button class="btn primary" type="button" disabled={!dirty || busy === 'classes'} onclick={saveClasses}>{busy === 'classes' ? 'Saving…' : 'Save'}</button>
		</div>
	{/if}
</section>

<section class="card">
	<h2>Storage classes</h2>
	{#if storageError}
		<ErrorState error={storageError} onretry={loadStorage} />
	{:else if !storage.length}
		<p class="muted">No storage class in this cluster.</p>
	{:else}
		<table class="table">
			<thead><tr><th>Name</th><th>Provisioner</th><th>Reclaim</th><th>Binding</th><th>Expansion</th><th></th></tr></thead>
			<tbody>
				{#each storage as sc (sc.metadata.name)}
					<tr>
						<td class="mono">{sc.metadata.name}</td>
						<td class="mono small">{sc.provisioner ?? ''}</td>
						<td>{sc.reclaimPolicy ?? 'Delete'}</td>
						<td>{sc.volumeBindingMode ?? 'Immediate'}</td>
						<td>{sc.allowVolumeExpansion ? 'yes' : 'no'}</td>
						<td>
							{#if isDefaultStorageClass(sc)}
								<Badge tone="ok">default</Badge>
							{:else}
								<button class="btn small" type="button" disabled={!!busy} onclick={() => makeDefault(sc.metadata.name)}>{busy === `sc:${sc.metadata.name}` ? 'Setting…' : 'Make default'}</button>
							{/if}
						</td>
					</tr>
				{/each}
			</tbody>
		</table>
	{/if}
</section>

<style>
	section {
		margin-bottom: 12px;
	}
	h2 {
		margin: 0 0 8px;
		font-size: 15px;
	}
	table {
		width: 100%;
		border-collapse: collapse;
	}
	th,
	td {
		text-align: left;
		padding: 6px 8px;
		border-bottom: 1px solid var(--border);
	}
</style>
