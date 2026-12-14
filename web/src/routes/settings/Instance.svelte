<script lang="ts">
	import { onMount } from 'svelte';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import type { ApiError } from '#lib/api/client.ts';
	import { instanceSettings } from '#lib/api/crane.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';

	let error = $state<ApiError | null>(null);
	let loaded = $state(false);
	let templatesUrl = $state('');
	let helmUrl = $state('');
	let mcpEnabled = $state(true);
	let mcpWrite = $state(true);
	let mcpBusy = $state(false);
	let formError = $state<string | null>(null);
	let busy = $state(false);

	async function load() {
		const r = await instanceSettings.get();
		if (!r.ok) return void (error = r.error);
		error = null;
		templatesUrl = r.data?.TemplatesURL ?? '';
		helmUrl = r.data?.HelmRepositoryURL ?? '';
		mcpEnabled = r.data?.McpEnabled ?? true;
		mcpWrite = r.data?.McpWriteTools ?? true;
		loaded = true;
	}

	onMount(() => void load());

	const urlOk = (u: string) => !u.trim() || /^https?:\/\/\S+$/.test(u.trim());

	async function save(e: SubmitEvent) {
		e.preventDefault();
		formError = null;
		if (!urlOk(templatesUrl)) return void (formError = 'The templates URL must be an http:// or https:// URL (or empty).');
		if (!urlOk(helmUrl)) return void (formError = 'The Helm repository must be an http:// or https:// URL (or empty).');
		busy = true;
		const r = await instanceSettings.update({ TemplatesURL: templatesUrl.trim(), HelmRepositoryURL: helmUrl.trim() });
		busy = false;
		if (!r.ok) return void (formError = r.error.text);
		templatesUrl = r.data?.TemplatesURL ?? templatesUrl.trim();
		helmUrl = r.data?.HelmRepositoryURL ?? helmUrl.trim();
		toasts.success('Settings saved.');
	}

	/** Saves one MCP toggle right away; reverts the switch on failure. */
	async function saveMcp(patch: { McpEnabled?: boolean; McpWriteTools?: boolean }) {
		mcpBusy = true;
		const r = await instanceSettings.update(patch);
		mcpBusy = false;
		if (!r.ok) return void load();
		mcpEnabled = r.data?.McpEnabled ?? mcpEnabled;
		mcpWrite = r.data?.McpWriteTools ?? mcpWrite;
		toasts.success('MCP settings saved.');
	}
</script>

{#if error}<ErrorState {error} onretry={load} />{/if}

{#if loaded}
	<section class="card">
		<h2>Templates and Helm</h2>
		<form class="form" onsubmit={save}>
			<label
				>App templates URL
				<span class="hint">A JSON document of app templates (the version 2 or 3 format used by Portainer-compatible tools). Empty: no app templates.</span>
				<input class="input mono" bind:value={templatesUrl} placeholder="https://example.com/templates.json" />
			</label>
			<label
				>Global Helm repository
				<span class="hint">Offered to every user when installing charts. Empty: users install only from their own repositories.</span>
				<input class="input mono" bind:value={helmUrl} placeholder="https://charts.example.com" />
			</label>
			{#if formError}<p class="form-error" role="alert">{formError}</p>{/if}
			<div class="btn-row"><button class="btn primary" type="submit" disabled={busy}>{busy ? 'Saving…' : 'Save'}</button></div>
		</form>
	</section>

	<section class="card">
		<h2>AI agents (MCP)</h2>
		<div class="form">
			<label class="inline"
				><input type="checkbox" bind:checked={mcpEnabled} disabled={mcpBusy} onchange={() => saveMcp({ McpEnabled: mcpEnabled })} /> MCP server for AI agents</label
			>
			<p class="hint">Serves <code class="mono">/mcp</code>: users connect agents with an API key, and the agent acts with that user's rights.</p>
			<label class="inline"
				><input type="checkbox" bind:checked={mcpWrite} disabled={mcpBusy || !mcpEnabled} onchange={() => saveMcp({ McpWriteTools: mcpWrite })} /> Allow management tools (start/stop, scale,
				redeploy...)</label
			>
			<p class="hint">Off: agents can only read (lists, status, logs). Every change an agent makes is in the activity log.</p>
		</div>
	</section>
{/if}

<style>
	.hint {
		margin: -4px 0 4px 24px;
	}
</style>
