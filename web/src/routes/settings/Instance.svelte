<script lang="ts">
	import { onMount } from 'svelte';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import type { ApiError } from '#lib/api/client.ts';
	import { instanceSettings, mcpGrants, teams as teamsApi } from '#lib/api/crane.ts';
	import type { McpGrantKind, McpWriteGrants, Team } from '#lib/api/types.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';

	let error = $state<ApiError | null>(null);
	let loaded = $state(false);
	let templatesUrl = $state('');
	let helmUrl = $state('');
	let mcpEnabled = $state(true);
	let mcpWrite = $state(true);
	let mcpBusy = $state(false);
	let grants = $state<McpWriteGrants>({ global: true, roles: [], teams: [], users: [] });
	let teamList = $state<Team[]>([]);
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
		const [g, t] = await Promise.all([mcpGrants.list(), teamsApi.list()]);
		if (g.ok && g.data) grants = g.data;
		if (t.ok) teamList = (t.data ?? []).slice().sort((a, b) => a.Name.localeCompare(b.Name));
	}

	const granted = (kind: 'roles' | 'teams', id: number) => grants[kind].includes(id);

	/** Grants or revokes management tools for a role or a team; reloads on failure. */
	async function setGrant(kind: McpGrantKind, id: number, enabled: boolean) {
		mcpBusy = true;
		const r = await mcpGrants.set(kind, id, enabled);
		mcpBusy = false;
		if (!r.ok) return void load();
		const key = kind === 'role' ? 'roles' : 'teams';
		grants[key] = enabled ? [...grants[key], id] : grants[key].filter((x) => x !== id);
		toasts.success('MCP access saved.');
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
				redeploy...) at all</label
			>
			<p class="hint">
				Upper limit for everyone. Off: agents can only read (lists, status, logs). On: only the roles, teams and users granted below
				(or in Users) get them, and each change still needs the user's own permissions. Every change an agent makes is in the activity log.
			</p>
			<fieldset class="grants" disabled={mcpBusy || !mcpEnabled || !mcpWrite}>
				<legend>Management tools are granted to</legend>
				<label class="inline"><input type="checkbox" checked={granted('roles', 1)} onchange={(e) => setGrant('role', 1, e.currentTarget.checked)} /> All administrators</label>
				<label class="inline"><input type="checkbox" checked={granted('roles', 2)} onchange={(e) => setGrant('role', 2, e.currentTarget.checked)} /> All standard users</label>
				{#each teamList as t (t.Id)}
					<label class="inline"
						><input type="checkbox" checked={granted('teams', t.Id)} onchange={(e) => setGrant('team', t.Id, e.currentTarget.checked)} /> Team {t.Name}</label
					>
				{:else}
					<p class="muted">No teams yet.</p>
				{/each}
				<p class="hint">Nothing is granted by default. Individual users: Settings → Users.</p>
			</fieldset>
		</div>
	</section>
{/if}

<style>
	.hint {
		margin: -4px 0 4px 24px;
	}
	.grants {
		border: 1px solid var(--border, currentColor);
		border-radius: 6px;
		padding: 8px 12px;
		margin-left: 24px;
		display: grid;
		gap: 4px;
	}
	.grants .hint {
		margin: 4px 0 0;
	}
</style>
