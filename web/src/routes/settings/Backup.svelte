<script lang="ts">
	import { backup } from '#lib/api/crane.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';
	import { BACKUP_WARNING, filenameFromDisposition } from '#lib/backup.ts';

	let password = $state('');
	let confirm = $state('');
	let error = $state<string | null>(null);
	let busy = $state(false);

	async function download(e: SubmitEvent) {
		e.preventDefault();
		error = null;
		if (password !== confirm) return void (error = 'The passwords do not match.');
		busy = true;
		const r = await backup.download(password);
		if (!r.ok) {
			busy = false;
			return void (error = r.error.text);
		}
		let blob: Blob;
		try {
			blob = await r.data.blob();
		} catch (err) {
			busy = false;
			return void (error = `Download interrupted (${String(err)}).`);
		}
		busy = false;
		const name = filenameFromDisposition(r.data.headers.get('Content-Disposition'), password ? 'crane-backup.tar.gz.enc' : 'crane-backup.tar.gz');
		const href = URL.createObjectURL(blob);
		const a = document.createElement('a');
		a.href = href;
		a.download = name;
		document.body.append(a);
		a.click();
		a.remove();
		setTimeout(() => URL.revokeObjectURL(href), 1000);
		toasts.success(`Saved ${name}.`);
		password = confirm = '';
	}
</script>

<section class="card">
	<h2>Download a backup</h2>
	<p class="muted">
		An archive of the data directory: database, stack and template files, and the instance key. Restore it on a fresh instance from the first-run screen (before
		creating an administrator).
	</p>
	<form class="form" onsubmit={download}>
		<label
			>Password <span class="hint">Encrypts the archive. You need it to restore.</span>
			<input class="input" type="password" autocomplete="new-password" bind:value={password} />
		</label>
		{#if password}
			<label>Confirm password <input class="input" type="password" autocomplete="new-password" bind:value={confirm} /></label>
		{:else}
			<p class="warning" role="note"><strong>Without a password:</strong> {BACKUP_WARNING}</p>
		{/if}
		{#if error}<p class="form-error" role="alert">{error}</p>{/if}
		<div class="btn-row">
			<button class="btn primary" type="submit" disabled={busy}>{busy ? 'Preparing…' : password ? 'Download encrypted backup' : 'Download unencrypted backup'}</button>
		</div>
	</form>
</section>

<style>
	.warning {
		margin: 0;
		padding: 8px 10px;
		border: 1px solid var(--warn);
		border-radius: var(--radius);
	}
</style>
