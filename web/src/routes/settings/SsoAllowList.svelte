<script lang="ts">
	import { onMount } from 'svelte';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import { sso, users } from '#lib/api/crane.ts';
	import type { ApiError } from '#lib/api/client.ts';
	import type { SsoIdentity, SsoProvider, User } from '#lib/api/types.ts';
	import { confirmer } from '#lib/stores/confirm.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';
	import { providerLabel } from './sso.ts';

	let list = $state<SsoIdentity[]>([]);
	let people = $state<User[]>([]);
	let error = $state<ApiError | null>(null);
	let email = $state('');
	let provider = $state<SsoProvider | ''>('');
	let userId = $state<number | null>(null);
	let formError = $state<string | null>(null);

	const username = (id: number) => people.find((u) => u.Id === id)?.Username ?? `#${id}`;

	async function load() {
		const [r, u] = await Promise.all([sso.list(), users.list()]);
		if (r.ok) {
			list = r.data ?? [];
			error = null;
		} else error = r.error;
		if (u.ok) people = u.data ?? [];
	}

	onMount(() => void load());

	async function add(e: SubmitEvent) {
		e.preventDefault();
		formError = null;
		if (userId == null) return void (formError = 'Choose the user this email signs in as.');
		const r = await sso.add(email.trim(), provider || null, userId);
		if (!r.ok) return void (formError = r.error.text);
		toasts.success(`${email.trim()} can now sign in as ${username(userId)}.`);
		email = '';
		void load();
	}

	async function remove(i: SsoIdentity) {
		if (!(await confirmer.confirm({ title: 'Remove from allow-list', message: `${i.email} will no longer be able to sign in with single sign-on.`, confirmLabel: 'Remove', danger: true }))) return;
		const r = await sso.remove(i.id);
		if (r.ok) toasts.success(`${i.email} removed.`);
		void load();
	}
</script>

<section class="card">
	<h2>Single sign-on allow-list</h2>
	<p class="muted">Only these verified emails can sign in with single sign-on (GitHub, Google or OpenID Connect). Each email maps to one user; a pinned entry is bound to the first provider account that used it.</p>
	{#if error}<ErrorState {error} onretry={load} />{/if}
	{#if list.length}
		<table class="simple">
			<thead><tr><th>Email</th><th>Provider</th><th>User</th><th>Pinned</th><th></th></tr></thead>
			<tbody>
				{#each list as i (i.id)}
					<tr>
						<td>{i.email}</td>
						<td>{providerLabel(i.provider)}</td>
						<td>{username(i.user_id)}</td>
						<td>{i.pinned ? 'yes' : 'no'}</td>
						<td><button class="btn small" type="button" onclick={() => remove(i)}>Remove</button></td>
					</tr>
				{/each}
			</tbody>
		</table>
	{:else if !error}
		<p class="muted">Nobody is allowed yet.</p>
	{/if}
</section>

<section class="card">
	<h2>Allow an email</h2>
	<form class="form" onsubmit={add}>
		<label>Email <input class="input" type="email" required bind:value={email} placeholder="someone@example.com" /></label>
		<label
			>Provider
			<select class="input" bind:value={provider}>
				<option value="">Any</option>
				<option value="github">GitHub</option>
				<option value="google">Google</option>
				<option value="oidc">OpenID Connect</option>
			</select>
		</label>
		<label
			>Signs in as
			<select class="input" bind:value={userId} required>
				<option value={null} disabled>Choose a user…</option>
				{#each people as u (u.Id)}<option value={u.Id}>{u.Username}</option>{/each}
			</select>
		</label>
		{#if formError}<p class="form-error" role="alert">{formError}</p>{/if}
		<div><button class="btn primary" type="submit">Allow</button></div>
	</form>
</section>
