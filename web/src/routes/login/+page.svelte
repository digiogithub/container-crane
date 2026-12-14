<script lang="ts">
	import { onMount } from 'svelte';
	import { page } from '$app/state';
	import { auth, backup } from '#lib/api/crane.ts';
	import { observeRestart, type RestartWatch } from '#lib/backup.ts';
	import type { ApiError } from '#lib/api/client.ts';
	import type { AuthProvider } from '#lib/api/types.ts';
	import { session } from '#lib/stores/session.svelte.ts';
	import { ssoErrorMessage } from '#lib/stores/guard.ts';

	const MIN_ADMIN_PASSWORD = 12;
	const PROVIDER_LABELS: Record<string, string> = { github: 'GitHub', google: 'Google' };

	let providers = $state<AuthProvider[]>([]);
	/** Directory (LDAP) accounts sign in with the username/password form. */
	let directory = $state(false);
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

	/** First run: create an administrator or restore a backup. */
	let setupMode = $state<'admin' | 'restore'>('admin');
	let restoreFile = $state<FileList | null>(null);
	let restorePassword = $state('');
	/** Where the backup to restore comes from. */
	let restoreSource = $state<'file' | 's3'>('file');
	let s3 = $state({ s3CompatibleHost: '', region: 'us-east-1', bucketName: '', accessKeyID: '', secretAccessKey: '', pathStyle: true, key: '' });
	/** `restarting` while waiting for the server to come back after a restore. */
	let restorePhase = $state<'idle' | 'restarting' | 'done'>('idle');
	let restoreSlow = $state(false);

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
				return e.status === 503 ? 'The sign-in directory is unreachable. Try again later.' : e.text;
		}
	}

	async function check() {
		checkError = null;
		const [admin, prov, pub] = await Promise.all([auth.adminExists(), auth.providers(), auth.publicSettings()]);
		directory = pub.ok && pub.data?.AuthenticationMethod === 2;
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

	function setupTokenError(status: number | undefined, fallback: string): string {
		if (status === 403) return 'The setup token is missing or wrong, or the setup window has closed. Copy the token from the server log.';
		if (status === 409) return 'An administrator already exists. Sign in instead.';
		return fallback;
	}

	async function restore(e: SubmitEvent) {
		e.preventDefault();
		error = null;
		const file = restoreFile?.[0];
		if (restoreSource === 'file' && !file) return void (error = 'Choose the backup file.');
		if (restoreSource === 's3' && (!s3.bucketName.trim() || !s3.key.trim())) return void (error = 'The bucket and the backup key are required.');
		busy = true;
		const before = await backup.status();
		const r =
			restoreSource === 's3'
				? await backup.s3.restoreFresh(
						{ ...s3, s3CompatibleHost: s3.s3CompatibleHost.trim(), bucketName: s3.bucketName.trim(), key: s3.key.trim(), password: restorePassword },
						setupToken.trim()
					)
				: await backup.restore(file as File, restorePassword, setupToken.trim());
		busy = false;
		if (!r.ok) {
			error = setupTokenError(r.error.status, r.error.text);
			if (r.error.status === 409) adminExists = true;
			return;
		}
		restorePhase = 'restarting';
		await waitForRestart({ before: before.ok ? (before.data?.InstanceID ?? null) : null, sawDown: false });
	}

	/** Polls the status endpoint until the restarted server answers. */
	async function waitForRestart(initial: RestartWatch) {
		let watch = initial;
		const started = Date.now();
		for (;;) {
			await new Promise((resolve) => setTimeout(resolve, 1500));
			const r = await backup.status();
			const step = observeRestart(watch, r.ok ? { ok: true, instanceId: r.data?.InstanceID ?? '' } : { ok: false });
			watch = step.watch;
			if (step.back) break;
			restoreSlow = Date.now() - started > 30_000;
		}
		restorePhase = 'done';
		restorePassword = '';
		setupToken = '';
		s3.secretAccessKey = '';
		await check();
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
			error = setupTokenError(r.error.status, r.error.text);
			if (r.error.status === 409) adminExists = true;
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

		{#if restorePhase === 'restarting'}
			<h2>Restoring the backup</h2>
			<p role="status" aria-live="polite">The backup was accepted and the server is restarting to apply it. This page continues by itself when it is back.</p>
			{#if restoreSlow}
				<p class="muted">
					Still waiting. If nothing supervises the server process (Docker restart policy, Kubernetes, systemd), start it again by hand: it exits to apply the
					backup.
				</p>
			{/if}
		{:else if adminExists === null}
			<p class="muted">Checking the server…</p>
		{:else if adminExists === false}
			<div class="tabs" role="tablist" aria-label="First run">
				<button type="button" role="tab" aria-selected={setupMode === 'admin'} onclick={() => ((setupMode = 'admin'), (error = null))}>New instance</button>
				<button type="button" role="tab" aria-selected={setupMode === 'restore'} onclick={() => ((setupMode = 'restore'), (error = null))}>Restore from backup</button>
			</div>
			{#if setupMode === 'restore'}
				<h2>Restore from a backup</h2>
				<p class="muted">
					Replaces this fresh instance with a backup downloaded from Settings › Backup, or one stored in S3-compatible storage. Paste the one-time setup token the server printed to its log. The server
					restarts once the backup is accepted.
				</p>
				<form class="form" onsubmit={restore}>
					<fieldset class="source">
						<legend>Backup source</legend>
						<label class="inline"><input type="radio" name="restore-source" value="file" bind:group={restoreSource} /> File</label>
						<label class="inline"><input type="radio" name="restore-source" value="s3" bind:group={restoreSource} /> S3-compatible storage</label>
					</fieldset>
					{#if restoreSource === 'file'}
						<label>Backup file <input class="input" type="file" required accept=".gz,.enc,.tgz,application/gzip,application/octet-stream" bind:files={restoreFile} /></label>
					{:else}
						<label
							>Endpoint <span class="hint">Empty for AWS; https, or http on this machine only.</span>
							<input class="input mono" autocomplete="off" spellcheck="false" placeholder="https://s3.example.com" bind:value={s3.s3CompatibleHost} />
						</label>
						<label>Region <input class="input" autocomplete="off" bind:value={s3.region} /></label>
						<label>Bucket <input class="input" autocomplete="off" required bind:value={s3.bucketName} /></label>
						<label>Access key ID <input class="input mono" autocomplete="off" spellcheck="false" bind:value={s3.accessKeyID} /></label>
						<label>Secret access key <input class="input" type="password" autocomplete="off" bind:value={s3.secretAccessKey} /></label>
						<label class="inline"><input type="checkbox" bind:checked={s3.pathStyle} /> Path-style addressing</label>
						<label
							>Backup key <span class="hint">Object key, e.g. <code class="mono">crane/crane-backup-….tar.gz</code>.</span>
							<input class="input mono" autocomplete="off" spellcheck="false" required bind:value={s3.key} />
						</label>
					{/if}
					<label
						>Backup password <span class="hint">Leave empty for an unencrypted backup.</span>
						<input class="input" type="password" autocomplete="off" bind:value={restorePassword} />
					</label>
					<label>Setup token <input class="input mono" autocomplete="off" spellcheck="false" required bind:value={setupToken} /></label>
					{#if error}<p class="form-error" role="alert">{error}</p>{/if}
					<button class="btn primary" type="submit" disabled={busy}>{busy ? 'Uploading…' : 'Restore'}</button>
				</form>
			{:else}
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
			{/if}
		{:else}
			{#if restorePhase === 'done'}<p class="notice" role="status">Backup restored. Sign in with an account from the backup.</p>{/if}
			<form class="form" onsubmit={login}>
				{#if directory}<p class="muted">Sign in with your directory (LDAP) account.</p>{/if}
				<label>Username <input class="input" autocomplete="username" required bind:value={username} /></label>
				<label>Password <input class="input" type="password" autocomplete="current-password" required bind:value={password} /></label>
				{#if error}<p class="form-error" role="alert">{error}</p>{/if}
				<button class="btn primary" type="submit" disabled={busy}>{busy ? 'Signing in…' : 'Sign in'}</button>
			</form>
			{#if providers.length}
				<div class="sep"><span>or</span></div>
				<div class="sso">
					{#each providers as p (p.id)}
						<a class="btn" href={p.login_url} data-sveltekit-reload>Continue with {p.name || PROVIDER_LABELS[p.id] || p.id}</a>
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
	.tabs {
		margin-bottom: 14px;
	}
	.notice {
		margin: 0 0 14px;
		padding: 8px 10px;
		border: 1px solid var(--ok);
		border-radius: var(--radius);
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
	.source {
		border: 0;
		padding: 0;
		margin: 0;
		display: flex;
		gap: 16px;
	}
	.source legend {
		padding: 0;
		margin-bottom: 4px;
	}
</style>
