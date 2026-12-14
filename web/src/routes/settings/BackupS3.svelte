<script lang="ts">
	import { onMount } from 'svelte';
	import { backup } from '#lib/api/crane.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';
	import { confirmer } from '#lib/stores/confirm.svelte.ts';
	import { BACKUP_WARNING } from '#lib/backup.ts';
	import { bytes } from '#lib/format.ts';
	import { endpointProblem, formFrom, payloadFrom, statusLine, type S3Archive, type S3BackupSettings, type S3BackupStatus, type S3Form } from '#lib/backup-s3.ts';

	let settings = $state<S3BackupSettings | null>(null);
	let form = $state<S3Form | null>(null);
	let status = $state<S3BackupStatus | null>(null);
	let archives = $state<S3Archive[] | null>(null);
	let loadError = $state<string | null>(null);
	let error = $state<string | null>(null);
	let saving = $state(false);
	let running = $state(false);
	let restoreKey = $state('');
	let restorePassword = $state('');
	let restoring = $state(false);
	let restoreError = $state<string | null>(null);

	const endpointError = $derived(form ? endpointProblem(form.endpoint) : null);
	const configured = $derived(!!settings && settings.secretAccessKeySet && !!settings.bucketName && !!settings.accessKeyID);

	async function load() {
		const r = await backup.s3.settings();
		if (!r.ok) return void (loadError = r.error.text);
		settings = r.data;
		form = formFrom(r.data);
		await Promise.all([refreshStatus(), refreshArchives()]);
	}

	async function refreshStatus() {
		const r = await backup.s3.status();
		if (r.ok) status = r.data;
	}

	async function refreshArchives() {
		if (!configured) return void (archives = null);
		const r = await backup.s3.list();
		archives = r.ok ? r.data : null;
	}

	onMount(() => void load());

	async function save(e: SubmitEvent) {
		e.preventDefault();
		if (!form) return;
		error = null;
		if (endpointError) return void (error = endpointError);
		saving = true;
		const r = await backup.s3.update(payloadFrom(form));
		saving = false;
		if (!r.ok) return void (error = r.error.text);
		settings = r.data;
		form = formFrom(r.data);
		toasts.success('S3 backup settings saved.');
		await refreshArchives();
	}

	async function runNow() {
		running = true;
		const r = await backup.s3.execute();
		running = false;
		await refreshStatus();
		if (r.ok) {
			toasts.success(`Uploaded ${r.data.key}.`);
			await refreshArchives();
		}
	}

	async function restore(e: SubmitEvent) {
		e.preventDefault();
		restoreError = null;
		const key = restoreKey.trim();
		if (!key) return void (restoreError = 'Choose or type the object key of a backup.');
		const ok = await confirmer.confirm({
			title: 'Restore from S3?',
			message: `Every user, environment, stack and setting of this instance is replaced by ${key}. The server restarts; the current files are kept aside in the data directory.`,
			confirmLabel: 'Restore and restart',
			danger: true
		});
		if (!ok) return;
		restoring = true;
		const r = await backup.s3.restore(key, restorePassword);
		restoring = false;
		if (!r.ok) return void (restoreError = r.error.text);
		restorePassword = '';
		toasts.success('Backup accepted: the server is restarting. Sign in again once it is back.');
	}

	function when(unix: number | null): string {
		return unix ? new Date(unix * 1000).toLocaleString() : '';
	}
</script>

<section class="card">
	<h2>Scheduled backups to S3</h2>
	<p class="muted">Uploads an archive to any S3-compatible storage (AWS S3, MinIO, RustFS, Ceph, R2...) on a schedule or on demand.</p>
	{#if loadError}
		<p class="form-error" role="alert">{loadError}</p>
	{:else if !form || !settings}
		<p class="muted">Loading…</p>
	{:else}
		<p class="status" class:failed={status?.Failed} role="status">
			{status?.running || running ? 'A backup is running…' : statusLine(status)}
		</p>
		<form class="form" onsubmit={save}>
			<label class="inline"><input type="checkbox" bind:checked={form.enabled} /> Back up on a schedule</label>
			<label
				>Schedule (cron, UTC) <span class="hint">minute hour day month weekday, e.g. <code class="mono">0 3 * * *</code> every day at 03:00. @daily, @weekly also work.</span>
				<input class="input mono" bind:value={form.cronRule} required={form.enabled} />
			</label>
			{#if settings.enabled && settings.nextRun}<p class="hint">Next run: {when(settings.nextRun)}</p>{/if}
			<label
				>Endpoint <span class="hint">Empty: AWS S3. Otherwise the server URL, e.g. <code class="mono">https://minio.example:9000</code> (http only on loopback).</span>
				<input class="input" bind:value={form.endpoint} placeholder="https://s3.amazonaws.com" aria-invalid={!!endpointError} />
			</label>
			{#if endpointError}<p class="form-error">{endpointError}</p>{/if}
			<div class="row">
				<label>Region <input class="input" bind:value={form.region} placeholder="us-east-1" /></label>
				<label>Bucket <input class="input" bind:value={form.bucket} required={form.enabled} /></label>
				<label>Key prefix <input class="input" bind:value={form.prefix} placeholder="crane/" /></label>
			</div>
			<label class="inline"><input type="checkbox" bind:checked={form.pathStyle} /> Path-style addressing (most self-hosted servers need it)</label>
			<div class="row">
				<label>Access key id <input class="input mono" autocomplete="off" bind:value={form.accessKeyId} required={form.enabled} /></label>
				<label
					>Secret access key
					<input
						class="input"
						type="password"
						autocomplete="new-password"
						bind:value={form.secretAccessKey}
						placeholder={settings.secretAccessKeySet ? 'Stored (leave empty to keep)' : ''}
						required={form.enabled && !settings.secretAccessKeySet}
					/>
				</label>
			</div>
			<label
				>Archive password <span class="hint">Encrypts each archive; you need it to restore.</span>
				<input
					class="input"
					type="password"
					autocomplete="new-password"
					bind:value={form.password}
					placeholder={settings.passwordSet ? 'Stored (leave empty to keep)' : ''}
					disabled={form.removePassword}
				/>
			</label>
			{#if settings.passwordSet}
				<label class="inline"><input type="checkbox" bind:checked={form.removePassword} disabled={!!form.password} /> Stop encrypting archives</label>
			{/if}
			{#if (!settings.passwordSet && !form.password) || form.removePassword}
				<p class="warning" role="note"><strong>Without a password:</strong> {BACKUP_WARNING}</p>
			{/if}
			<label
				>Keep the newest <span class="hint">Older archives under the prefix are deleted after each upload. 0 keeps them all.</span>
				<input class="input narrow" type="number" min="0" step="1" bind:value={form.keepLast} />
			</label>
			{#if error}<p class="form-error" role="alert">{error}</p>{/if}
			<div class="btn-row">
				<button class="btn primary" type="submit" disabled={saving}>{saving ? 'Saving…' : 'Save'}</button>
				<button class="btn" type="button" onclick={runNow} disabled={running || !configured}>{running ? 'Backing up…' : 'Back up now'}</button>
			</div>
		</form>
	{/if}
</section>

{#if settings && configured}
	<section class="card">
		<h2>Restore from S3</h2>
		<p class="muted">Replaces all data of this instance with an archive from the bucket, then restarts the server.</p>
		<form class="form" onsubmit={restore}>
			<label
				>Backup <span class="hint">Archives under the prefix, newest first; or type any object key.</span>
				<input class="input mono" list="s3-archives" bind:value={restoreKey} placeholder={settings.prefix + 'crane-backup-…'} />
				<datalist id="s3-archives">
					{#each archives ?? [] as a (a.key)}
						<option value={a.key}>{bytes(a.size)}</option>
					{/each}
				</datalist>
			</label>
			<label
				>Archive password <span class="hint">Empty: the stored one.</span>
				<input class="input" type="password" autocomplete="off" bind:value={restorePassword} />
			</label>
			{#if restoreError}<p class="form-error" role="alert">{restoreError}</p>{/if}
			<div class="btn-row">
				<button class="btn danger" type="submit" disabled={restoring}>{restoring ? 'Restoring…' : 'Restore'}</button>
			</div>
		</form>
	</section>
{/if}

<style>
	.status {
		margin: 0 0 8px;
	}
	.status.failed {
		color: var(--danger, var(--warn));
	}
	.row {
		display: grid;
		grid-template-columns: repeat(auto-fit, minmax(180px, 1fr));
		gap: 8px 12px;
	}
	.narrow {
		max-width: 8em;
	}
	.warning {
		margin: 0;
		padding: 8px 10px;
		border: 1px solid var(--warn);
		border-radius: var(--radius);
	}
</style>
