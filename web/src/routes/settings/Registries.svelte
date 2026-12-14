<script lang="ts">
	import { onMount } from 'svelte';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import { registries as registryApi } from '#lib/api/crane.ts';
	import type { ApiError } from '#lib/api/client.ts';
	import type { Registry } from '#lib/api/types.ts';
	import { confirmer } from '#lib/stores/confirm.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';
	import { REGISTRY_TYPES, registryForm, registryPayload, registryProblem, registryTypeLabel, type RegistryForm } from '#lib/registries.ts';

	let list = $state<Registry[]>([]);
	let error = $state<ApiError | null>(null);
	let editing = $state<Registry | null>(null);
	let form = $state<RegistryForm>(registryForm());
	let formError = $state<string | null>(null);
	let busy = $state(false);

	const typeInfo = $derived(REGISTRY_TYPES.find((t) => t.type === form.type));

	async function load() {
		const r = await registryApi.list();
		if (r.ok) {
			list = (r.data ?? []).sort((a, b) => a.Name.localeCompare(b.Name));
			error = null;
		} else error = r.error;
	}

	onMount(() => void load());

	function edit(r: Registry | null) {
		editing = r;
		form = registryForm(r);
		formError = null;
	}

	async function save(e: SubmitEvent) {
		e.preventDefault();
		formError = registryProblem(form, !editing, editing?.Authentication ?? false);
		if (formError) return;
		busy = true;
		const body = registryPayload(form);
		const r = editing ? await registryApi.update(editing.Id, body) : await registryApi.create(body);
		busy = false;
		if (!r.ok) return void (formError = r.error.text);
		toasts.success(`Registry ${body.Name} ${editing ? 'updated' : 'added'}.`);
		edit(null);
		void load();
	}

	async function remove(r: Registry) {
		if (!(await confirmer.confirm({ title: 'Delete registry', message: `Delete registry ${r.Name} (${r.URL})? Its stored credentials are deleted; pulls from it become anonymous.`, confirmLabel: 'Delete', danger: true }))) return;
		const res = await registryApi.remove(r.Id);
		if (res.ok) toasts.success(`Registry ${r.Name} deleted.`);
		if (editing?.Id === r.Id) edit(null);
		void load();
	}
</script>

{#if error}<ErrorState {error} onretry={load} />{/if}

<section class="card">
	<h2>Registries</h2>
	<p class="muted">Credentials for private registries. Image pulls (containers, stacks) whose image lives on a registry listed here authenticate with it automatically.</p>
	{#if list.length}
		<table class="simple">
			<thead><tr><th>Name</th><th>Type</th><th>Address</th><th>Authentication</th><th></th></tr></thead>
			<tbody>
				{#each list as r (r.Id)}
					<tr>
						<td>{r.Name}</td>
						<td>{registryTypeLabel(r.Type)}</td>
						<td class="mono">{r.URL}</td>
						<td>{r.Authentication ? r.Username || 'yes' : 'anonymous'}</td>
						<td class="btn-row">
							<a class="btn small" href={`/registries/browse?id=${r.Id}`}>Browse</a>
							<button class="btn small" type="button" onclick={() => edit(r)}>Edit</button>
							<button class="btn small" type="button" onclick={() => remove(r)}>Delete</button>
						</td>
					</tr>
				{/each}
			</tbody>
		</table>
	{:else if !error}
		<p class="muted">No registries yet.</p>
	{/if}
</section>

<section class="card">
	<h2>{editing ? `Edit registry ${editing.Name}` : 'Add a registry'}</h2>
	<form class="form" onsubmit={save}>
		<label>Name <input class="input" required bind:value={form.name} placeholder="company registry" /></label>
		<label
			>Type
			<select class="input" bind:value={form.type}>
				{#each REGISTRY_TYPES as t (t.type)}<option value={t.type}>{t.label}</option>{/each}
			</select>
		</label>
		<label
			>Address <span class="hint"
				>{typeInfo?.defaultUrl ? `Leave empty for ${typeInfo.defaultUrl}.` : typeInfo?.example ? `e.g. ${typeInfo.example}` : 'Host and optional port, e.g. registry.example.com:5000.'}</span
			>
			<input class="input mono" bind:value={form.url} placeholder={typeInfo?.defaultUrl ?? typeInfo?.example ?? 'registry.example.com'} />
		</label>
		<label class="inline"><input type="checkbox" bind:checked={form.auth} /> Authentication</label>
		{#if form.auth}
			<label>{typeInfo?.userLabel ?? 'Username'} <input class="input" autocomplete="off" bind:value={form.username} /></label>
			<label
				>{typeInfo?.secretLabel ?? 'Password or access token'}
				{#if editing?.Authentication}<span class="hint">Leave empty to keep the stored password.</span>{/if}
				<input class="input" type="password" autocomplete="new-password" bind:value={form.password} />
			</label>
			{#if form.type === 7}<p class="hint">The server exchanges the key for a 12-hour registry token and renews it; the key needs <code>ecr:GetAuthorizationToken</code> and pull rights.</p>{/if}
		{/if}
		{#if formError}<p class="form-error" role="alert">{formError}</p>{/if}
		<div class="btn-row">
			<button class="btn primary" type="submit" disabled={busy}>{editing ? 'Save' : 'Add registry'}</button>
			{#if editing}<button class="btn" type="button" onclick={() => edit(null)}>Cancel</button>{/if}
		</div>
	</form>
</section>
