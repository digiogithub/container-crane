<script lang="ts">
	import { onMount } from 'svelte';
	import { page } from '$app/state';
	import { auth } from '#lib/api/crane.ts';
	import type { ApiError } from '#lib/api/client.ts';
	import type { AuthProvider } from '#lib/api/types.ts';
	import { session } from '#lib/stores/session.svelte.ts';
	import { ssoErrorMessage } from '#lib/stores/guard.ts';

	const MIN_ADMIN_PASSWORD = 12;
	const PROVIDER_LABELS: Record<string, string> = { github: 'GitHub', google: 'Google' };

	let providers = $state<AuthProvider[]>([]);
	/** `null` while checking; `false` shows the first-administrator form. */
	let adminExists = $state<boolean | null>(null);
	let checkError = $state<string | null>(null);

	let username = $state('');
	let password = $state('');
	let busy = $state(false);
	let error = $state<string | null>(null);

	let setupUser = $state('admin');
	let setupPassword = $state('');
	let setupConfirm = $state('');
	let setupToken = $state('');

	const ssoError = $derived(ssoErrorMessage(page.url.searchParams.get('error')));

	function loginMessage(e: ApiError): string {
		switch (e.kind) {
			case 'invalid':
			case 'unauthorized':
				return 'Invalid username or password.';
			case 'rate_limited':
				return 'Too many attempts. Wait a minute and try again.';
			case 'offline':
			case 'timeout':
				return 'The server is unreachable. Check your connection and try again.';
			default:
				return e.text;
		}
	}

	async function check() {
		checkError = null;
		const [admin, prov] = await Promise.all([auth.adminExists(), auth.providers()]);
		if (admin.ok) adminExists = admin.data;
		else {
			adminExists = true;
			checkError = loginMessage(admin.error);
		}
		if (prov.ok) providers = prov.data?.providers ?? [];
	}

	onMount(() => {
		void check();
	});

	async function login(e: SubmitEvent) {
		e.preventDefault();
		busy = true;
		error = null;
		const failure = await session.login(username, password);
		busy = false;
		// On success the root layout's guard leaves /login for `?next=` (or /).
		if (failure) error = loginMessage(failure);
		else password = '';
	}

	async function createAdmin(e: SubmitEvent) {
		e.preventDefault();
		error = null;
		if (setupPassword.length < MIN_ADMIN_PASSWORD) return void (error = `The password needs at least ${MIN_ADMIN_PASSWORD} characters.`);
		if (setupPassword !== setupConfirm) return void (error = 'The passwords do not match.');
		busy = true;
		const r = await auth.initAdmin(setupUser.trim(), setupPassword, setupToken.trim());
		if (!r.ok) {
			busy = false;
			if (r.error.status === 403) error = 'The setup token is missing or wrong, or the setup window has closed. Copy the token from the server log.';
			else if (r.error.status === 409) {
				error = 'An administrator already exists. Sign in instead.';
				adminExists = true;
			} else error = r.error.text;
			return;
		}
		const failure = await session.login(setupUser.trim(), setupPassword);
		busy = false;
		if (failure) {
			adminExists = true;
			error = `Administrator created, but signing in failed: ${loginMessage(failure)}`;
		}
	}
</script>

<svelte:head><title>Sign in · container-crane</title></svelte:head>

<div class="login">
	<div class="card box">
		<div class="brand">
			<img src="/favicon.svg" alt="" width="36" height="36" />
			<h1>container-crane</h1>
		</div>

		{#if ssoError}
			<p class="banner" role="alert">{ssoError}</p>
		{/if}
		{#if checkError}
			<p class="banner" role="alert">{checkError}</p>
		{/if}

		{#if adminExists === null}
			<p class="muted">Checking the server…</p>
		{:else if adminExists === false}
			<h2>Create the first administrator</h2>
			<p class="muted">
				This instance has no users yet. The server printed a one-time setup token to its log; paste it below. The token expires a few minutes after the
				server starts.
			</p>
			<form class="form" onsubmit={createAdmin}>
				<label>Username <input class="input" autocomplete="username" required bind:value={setupUser} /></label>
				<label
					>Password <span class="hint">At least {MIN_ADMIN_PASSWORD} characters.</span>
					<input class="input" type="password" autocomplete="new-password" required minlength={MIN_ADMIN_PASSWORD} bind:value={setupPassword} />
				</label>
				<label>Confirm password <input class="input" type="password" autocomplete="new-password" required bind:value={setupConfirm} /></label>
				<label>Setup token <input class="input mono" autocomplete="off" spellcheck="false" required bind:value={setupToken} /></label>
				{#if error}<p class="form-error" role="alert">{error}</p>{/if}
				<button class="btn primary" type="submit" disabled={busy}>{busy ? 'Creating…' : 'Create administrator'}</button>
			</form>
		{:else}
			<form class="form" onsubmit={login}>
				<label>Username <input class="input" autocomplete="username" required bind:value={username} /></label>
				<label>Password <input class="input" type="password" autocomplete="current-password" required bind:value={password} /></label>
				{#if error}<p class="form-error" role="alert">{error}</p>{/if}
				<button class="btn primary" type="submit" disabled={busy}>{busy ? 'Signing in…' : 'Sign in'}</button>
			</form>
			{#if providers.length}
				<div class="sep"><span>or</span></div>
				<div class="sso">
					{#each providers as p (p.id)}
						<a class="btn" href={p.login_url} data-sveltekit-reload>Continue with {PROVIDER_LABELS[p.id] ?? p.id}</a>
					{/each}
				</div>
			{/if}
		{/if}
	</div>
</div>

<style>
	.login {
		display: grid;
		place-items: center;
		min-height: 100vh;
		min-height: 100dvh;
		padding: 16px;
	}
	.box {
		width: min(400px, 100%);
		padding: 24px;
	}
	.brand {
		display: flex;
		align-items: center;
		gap: 10px;
		margin-bottom: 18px;
	}
	h1 {
		margin: 0;
		font-size: 20px;
	}
	h2 {
		margin: 0 0 6px;
		font-size: 16px;
	}
	.banner {
		margin: 0 0 14px;
		padding: 8px 10px;
		border: 1px solid var(--danger);
		border-radius: var(--radius);
		color: var(--danger);
	}
	.btn.primary {
		justify-content: center;
	}
	.sep {
		display: flex;
		align-items: center;
		gap: 10px;
		margin: 16px 0;
		color: var(--fg-muted);
		font-size: 12px;
	}
	.sep::before,
	.sep::after {
		content: '';
		flex: 1;
		border-top: 1px solid var(--border);
	}
	.sso {
		display: grid;
		gap: 8px;
	}
	.sso .btn {
		justify-content: center;
		text-decoration: none;
		color: var(--fg);
	}
</style>
