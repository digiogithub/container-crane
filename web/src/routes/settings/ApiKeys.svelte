<script lang="ts">
	import { onMount } from 'svelte';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import { users } from '#lib/api/crane.ts';
	import type { ApiError } from '#lib/api/client.ts';
	import type { ApiKey } from '#lib/api/types.ts';
	import { session } from '#lib/stores/session.svelte.ts';
	import { confirmer } from '#lib/stores/confirm.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';
	import { dateTime } from '#lib/format.ts';
	import { instanceSettings } from '#lib/api/crane.ts';
	import { mcpCommand, mcpUrl } from '#lib/mcp.ts';

	const me = session.user!.Id;
	let keys = $state<ApiKey[]>([]);
	let error = $state<ApiError | null>(null);
	let description = $state('');
	let password = $state('');
	let formError = $state<string | null>(null);
	let created = $state<string | null>(null);
	let busy = $state(false);

	async function load() {
		const r = await users.tokens(me);
		if (r.ok) {
			keys = r.data ?? [];
			error = null;
		} else error = r.error;
	}

	/** Administrators know whether MCP is on; for others the card is always shown. */
	let mcpEnabled = $state(true);

	onMount(() => {
		void load();
		if (session.isAdmin)
			void instanceSettings.get().then((r) => {
				if (r.ok) mcpEnabled = r.data?.McpEnabled ?? true;
			});
	});

	async function copyText(text: string, what: string) {
		try {
			await navigator.clipboard.writeText(text);
			toasts.success(`${what} copied.`);
		} catch {
			toasts.warn('Copy failed: select the text and copy it manually.');
		}
	}

	async function create(e: SubmitEvent) {
		e.preventDefault();
		formError = null;
		created = null;
		busy = true;
		const r = await users.createToken(me, description.trim(), password);
		busy = false;
		if (!r.ok) {
			formError = r.error.kind === 'invalid' || r.error.kind === 'forbidden' || r.error.kind === 'unauthorized' ? `Could not create the key: ${r.error.text}` : r.error.text;
			return;
		}
		created = r.data?.rawAPIKey ?? null;
		description = '';
		password = '';
		void load();
	}

	async function remove(k: ApiKey) {
		if (!(await confirmer.confirm({ title: 'Revoke API key', message: `Revoke “${k.description}” (${k.prefix}…)? Clients using it stop working.`, confirmLabel: 'Revoke', danger: true }))) return;
		const r = await users.removeToken(me, k.id);
		if (r.ok) toasts.success('API key revoked.');
		void load();
	}

	async function copy() {
		if (!created) return;
		try {
			await navigator.clipboard.writeText(created);
			toasts.success('Copied to the clipboard.');
		} catch {
			toasts.warn('Copy failed: select the key and copy it manually.');
		}
	}
</script>

<section class="card">
	<h2>Your API keys</h2>
	<p class="muted">Send a key in the <code>X-API-Key</code> header to use the API from scripts. A key acts with your permissions.</p>
	{#if error}<ErrorState {error} onretry={load} />{/if}
	{#if keys.length}
		<table class="simple">
			<thead><tr><th>Description</th><th>Prefix</th><th>Created</th><th>Last used</th><th></th></tr></thead>
			<tbody>
				{#each keys as k (k.id)}
					<tr>
						<td>{k.description}</td>
						<td class="mono">{k.prefix}…</td>
						<td>{dateTime(k.dateCreated)}</td>
						<td>{dateTime(k.lastUsed) || 'never'}</td>
						<td><button class="btn small" type="button" onclick={() => remove(k)}>Revoke</button></td>
					</tr>
				{/each}
			</tbody>
		</table>
	{:else if !error}
		<p class="muted">No API keys yet.</p>
	{/if}
</section>

<section class="card">
	<h2>Create an API key</h2>
	{#if created}
		<div class="created" role="status">
			<p><strong>Copy the key now: it is not shown again.</strong></p>
			<div class="btn-row">
				<input class="input mono key" readonly value={created} onfocus={(e) => e.currentTarget.select()} aria-label="New API key" />
				<button class="btn" type="button" onclick={copy}>Copy</button>
				<button class="btn" type="button" onclick={() => (created = null)}>Done</button>
			</div>
		</div>
	{/if}
	<form class="form" onsubmit={create}>
		<label>Description <input class="input" required bind:value={description} placeholder="ci pipeline" /></label>
		<label
			>Your password <span class="hint">Confirms it is you. Users who only sign in with single sign-on may leave it empty.</span>
			<input class="input" type="password" autocomplete="current-password" bind:value={password} />
		</label>
		{#if formError}<p class="form-error" role="alert">{formError}</p>{/if}
		<div><button class="btn primary" type="submit" disabled={busy}>Create key</button></div>
	</form>
</section>

{#if mcpEnabled}
	<section class="card">
		<h2>Connect an AI agent</h2>
		<p class="muted">
			AI agents (Claude Code and other MCP clients) can use this server through the Model Context Protocol, with an API key from this page. The agent acts with your
			own rights: it sees and changes only what you can.
		</p>
		<div class="btn-row">
			<input class="input mono key" readonly value={mcpUrl(location.origin)} onfocus={(e) => e.currentTarget.select()} aria-label="MCP URL" />
			<button class="btn" type="button" onclick={() => copyText(mcpUrl(location.origin), 'MCP URL')}>Copy URL</button>
		</div>
		<p class="label">Claude Code {#if created}<span class="hint">(with the key you just created)</span>{/if}</p>
		<div class="btn-row">
			<input class="input mono key" readonly value={mcpCommand(location.origin, created)} onfocus={(e) => e.currentTarget.select()} aria-label="Command to add the MCP server" />
			<button class="btn" type="button" onclick={() => copyText(mcpCommand(location.origin, created), 'Command')}>Copy command</button>
		</div>
	</section>
{/if}

<style>
	.label {
		margin: 12px 0 6px;
		font-weight: 600;
		font-size: 13px;
	}
	.created {
		margin-bottom: 14px;
		padding: 10px 12px;
		border: 1px solid var(--warn);
		border-radius: var(--radius);
	}
	.created p {
		margin: 0 0 8px;
	}
	.key {
		flex: 1;
		min-width: 280px;
	}
</style>
