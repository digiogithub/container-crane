<script lang="ts">
	import { onMount } from 'svelte';
	import { namespaceAccess, teams as teamApi, users } from '#lib/api/crane.ts';
	import { kube } from '#lib/api/kube.ts';
	import type { Team, User } from '#lib/api/types.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { envFamily } from '#lib/stores/environments.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';

	const kubeEnvs = $derived(envs.list.filter((e) => envFamily(e.kind) === 'kubernetes'));
	let envId = $state<number | null>(null);
	let namespaces = $state<string[]>([]);
	let ns = $state('');
	let people = $state<User[]>([]);
	let teamList = $state<Team[]>([]);
	let selUsers = $state<number[]>([]);
	let selTeams = $state<number[]>([]);
	let loadedFor = $state('');
	let error = $state<string | null>(null);
	let saving = $state(false);

	onMount(async () => {
		const [u, t] = await Promise.all([users.list(), teamApi.list()]);
		if (u.ok) people = (u.data ?? []).filter((x) => x.Role !== 1);
		if (t.ok) teamList = t.data ?? [];
	});

	$effect(() => {
		if (envId == null && kubeEnvs.length) envId = kubeEnvs[0]!.id;
	});

	$effect(() => {
		const id = envId;
		if (id == null) return;
		void kube(id)
			.namespaces({ quiet: true })
			.then((r) => {
				if (id !== envId) return;
				namespaces = r.ok ? (r.data?.items ?? []).map((n) => n.metadata.name).sort() : [];
				error = r.ok ? null : `Could not list namespaces: ${r.error.text}`;
				if (!namespaces.includes(ns)) ns = namespaces.find((n) => n !== 'default') ?? namespaces[0] ?? '';
			});
	});

	$effect(() => {
		const id = envId;
		const name = ns;
		if (id == null || !name) return;
		void namespaceAccess.get(id, name).then((r) => {
			if (id !== envId || name !== ns) return;
			selUsers = r.ok ? [...(r.data?.users ?? [])] : [];
			selTeams = r.ok ? [...(r.data?.teams ?? [])] : [];
			loadedFor = `${id}/${name}`;
		});
	});

	async function save() {
		if (envId == null || !ns) return;
		saving = true;
		const r = await namespaceAccess.put(envId, ns, { users: selUsers, teams: selTeams });
		saving = false;
		if (r.ok) toasts.success(`Access to ${ns} saved.`);
	}
</script>

<section class="card">
	<h2>Namespace access</h2>
	<p class="muted">
		Standard users with a role on a Kubernetes environment only see the namespaces listed here for them (or their teams). <code>default</code> is always open.
		Administrators and environment administrators see every namespace.
	</p>
	{#if kubeEnvs.length === 0}
		<p class="muted">No Kubernetes environments.</p>
	{:else}
		<div class="pick btn-row">
			<label for="nsa-env" class="muted">Environment</label>
			<select id="nsa-env" class="input" bind:value={envId}>
				{#each kubeEnvs as e (e.id)}<option value={e.id}>{e.name}</option>{/each}
			</select>
			<label for="nsa-ns" class="muted">Namespace</label>
			<select id="nsa-ns" class="input" bind:value={ns}>
				{#each namespaces as n (n)}<option value={n}>{n}</option>{/each}
			</select>
		</div>
		{#if error}<p class="form-error">{error}</p>{/if}
		{#if ns === 'default'}
			<p class="muted">The default namespace is open to everyone with access to the environment.</p>
		{:else if loadedFor === `${envId}/${ns}`}
			<div class="cols">
				<fieldset class="checks">
					<legend>Users</legend>
					{#each people as u (u.Id)}<label class="inline"><input type="checkbox" value={u.Id} bind:group={selUsers} /> {u.Username}</label>{:else}<span class="muted">No standard users.</span>{/each}
				</fieldset>
				<fieldset class="checks">
					<legend>Teams</legend>
					{#each teamList as t (t.Id)}<label class="inline"><input type="checkbox" value={t.Id} bind:group={selTeams} /> {t.Name}</label>{:else}<span class="muted">No teams.</span>{/each}
				</fieldset>
			</div>
			<button class="btn primary" type="button" disabled={saving} onclick={save}>Save access</button>
		{/if}
	{/if}
</section>

<style>
	.pick {
		margin-bottom: 12px;
	}
	.cols {
		display: grid;
		grid-template-columns: 1fr 1fr;
		gap: 12px;
		margin-bottom: 12px;
	}
	.checks {
		display: flex;
		flex-direction: column;
		gap: 6px;
		margin: 0;
		padding: 8px 10px;
		border: 1px solid var(--border);
		border-radius: var(--radius);
	}
	.inline {
		display: flex;
		gap: 6px;
		align-items: center;
	}
</style>
