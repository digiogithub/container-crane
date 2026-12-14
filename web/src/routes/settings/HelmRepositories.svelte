<script lang="ts">
	import { onMount } from 'svelte';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import type { ApiError } from '#lib/api/client.ts';
	import { helmRepositories, type HelmRepositories, type UserHelmRepository } from '#lib/api/helm.ts';
	import { session } from '#lib/stores/session.svelte.ts';
	import { confirmer } from '#lib/stores/confirm.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';

	let data = $state<HelmRepositories | null>(null);
	let error = $state<ApiError | null>(null);
	let url = $state('');
	let formError = $state<string | null>(null);
	let busy = $state(false);

	const user = $derived(session.user?.Id ?? 0);

	async function load() {
		const r = await helmRepositories.list(user);
		if (r.ok) {
			data = r.data;
			error = null;
		} else error = r.error;
	}

	onMount(() => void load());

	async function add(e: SubmitEvent) {
		e.preventDefault();
		formError = null;
		const u = url.trim();
		if (!/^https?:\/\/\S+$/.test(u)) return void (formError = 'Give an http:// or https:// URL.');
		busy = true;
		const r = await helmRepositories.add(user, u);
		busy = false;
		if (!r.ok) return void (formError = r.error.text);
		toasts.success(`Repository ${r.data?.URL ?? u} added.`);
		url = '';
		void load();
	}

	async function remove(r: UserHelmRepository) {
		if (!(await confirmer.confirm({ title: 'Remove repository', message: `Remove ${r.URL} from your Helm repositories? Installed releases are not affected.`, confirmLabel: 'Remove', danger: true }))) return;
		const res = await helmRepositories.remove(user, r.Id);
		if (res.ok) toasts.success(`Repository ${r.URL} removed.`);
		void load();
	}
</script>

{#if error}<ErrorState {error} onretry={load} />{/if}

<section class="card">
	<h2>Helm repositories</h2>
	<p class="muted">Chart repositories you can install from, besides the global one. Only you see them.</p>
	{#if data}
		<dl class="props">
			<dt>Global repository</dt>
			<dd class="mono">{data.GlobalRepository || 'none (an administrator can set it under Settings › Instance)'}</dd>
		</dl>
		{#if data.UserRepositories?.length}
			<table class="simple">
				<thead><tr><th>URL</th><th></th></tr></thead>
				<tbody>
					{#each data.UserRepositories as r (r.Id)}
						<tr>
							<td class="mono">{r.URL}</td>
							<td class="btn-row"><button class="btn small" type="button" onclick={() => remove(r)}>Remove</button></td>
						</tr>
					{/each}
				</tbody>
			</table>
		{:else}
			<p class="muted">You have not added any repository.</p>
		{/if}
	{/if}
</section>

<section class="card">
	<h2>Add a repository</h2>
	<form class="form" onsubmit={add}>
		<label
			>Repository URL <span class="hint">The server checks that it serves an index.yaml.</span>
			<input class="input mono" required bind:value={url} placeholder="https://charts.example.com" />
		</label>
		{#if formError}<p class="form-error" role="alert">{formError}</p>{/if}
		<div class="btn-row"><button class="btn primary" type="submit" disabled={busy}>{busy ? 'Checking…' : 'Add repository'}</button></div>
	</form>
</section>
