<script lang="ts">
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import ThemeSelect from '#lib/components/ThemeSelect.svelte';
	import { settings } from '#lib/stores/settings.svelte.ts';
	import { session } from '#lib/stores/session.svelte.ts';
	import ApiKeys from './ApiKeys.svelte';
	import Users from './Users.svelte';
	import SsoAllowList from './SsoAllowList.svelte';
	import SsoRules from './SsoRules.svelte';
	import Ldap from './Ldap.svelte';
	import { ssoPending } from './sso-pending.svelte.ts';
	import { pendingBadge } from './sso.ts';
	import Access from './Access.svelte';
	import Teams from './Teams.svelte';
	import GroupsTags from './GroupsTags.svelte';
	import NamespaceAccess from './NamespaceAccess.svelte';
	import Projects from './Projects.svelte';
	import ProjectAlerts from './ProjectAlerts.svelte';
	import { managedProjects } from '#lib/api/notifications.ts';
	import Activity from './Activity.svelte';
	import NotificationChannels from './NotificationChannels.svelte';
	import SignIns from './SignIns.svelte';
	import Registries from './Registries.svelte';
	import HelmRepositories from './HelmRepositories.svelte';
	import Instance from './Instance.svelte';
	import Backup from './Backup.svelte';
	import BackupS3 from './BackupS3.svelte';
	import { downloadKubeconfig } from '#lib/kubeconfig-download.ts';

	const TABS = [
		{ id: 'general', label: 'General', admin: false },
		{ id: 'keys', label: 'API keys', admin: false },
		{ id: 'helm', label: 'Helm repositories', admin: false },
		{ id: 'instance', label: 'Instance', admin: true },
		{ id: 'users', label: 'Users', admin: true },
		{ id: 'teams', label: 'Teams', admin: true },
		{ id: 'sso', label: 'Authentication', admin: true },
		{ id: 'access', label: 'Access control', admin: true },
		{ id: 'namespaces', label: 'Namespace access', admin: true },
		{ id: 'projects', label: 'Projects', admin: true },
		{ id: 'groups', label: 'Groups & tags', admin: true },
		{ id: 'registries', label: 'Registries', admin: true },
		{ id: 'backup', label: 'Backup', admin: true },
		{ id: 'notifications', label: 'Notifications', admin: true },
		{ id: 'alerts', label: 'Project alerts', admin: false },
		{ id: 'activity', label: 'Activity log', admin: true },
		{ id: 'signins', label: 'Sign-ins', admin: true }
	] as const;
	type Tab = (typeof TABS)[number]['id'];

	/** Non-administrators see "Project alerts" only when they lead a team with access to a project. */
	let leads = $state(false);
	$effect(() => {
		if (session.user && !session.isAdmin) void managedProjects({ quiet: true }).then((r) => (leads = r.ok && (r.data?.length ?? 0) > 0));
	});
	const visible = $derived(TABS.filter((t) => (t.id === 'alerts' ? session.isAdmin || leads : !t.admin || session.isAdmin)));
	const tab = $derived<Tab>((visible.find((t) => t.id === page.url.searchParams.get('tab'))?.id ?? 'general') as Tab);

	$effect(() => {
		if (session.isAdmin) void ssoPending.refresh();
	});

	function selectTab(t: Tab) {
		const url = new URL(page.url.href);
		if (t === 'general') url.searchParams.delete('tab');
		else url.searchParams.set('tab', t);
		void goto(url, { replace: true, reset: false });
	}
</script>

<svelte:head><title>Settings · container-crane</title></svelte:head>

<div class="page-header"><h1>Settings</h1></div>

<div class="tabs" role="tablist" aria-label="Settings">
	{#each visible as t (t.id)}
		<button type="button" role="tab" aria-selected={tab === t.id} onclick={() => selectTab(t.id)}
			>{t.label}{#if t.id === 'sso' && pendingBadge(ssoPending.count)}<span class="tab-count" title="Sign-in requests waiting for approval">{pendingBadge(ssoPending.count)}</span>{/if}</button
		>
	{/each}
</div>

<div class="panel" role="tabpanel">
	{#if tab === 'general'}
		<section class="card">
			<h2>Appearance</h2>
			<div class="field">
				<label for="settings-theme">Theme</label>
				<ThemeSelect id="settings-theme" />
			</div>
		</section>

		<section class="card">
			<h2>Terminal</h2>
			<div class="field">
				<input
					id="ghostty"
					type="checkbox"
					checked={settings.terminalEngine === 'ghostty'}
					onchange={(e) => (settings.terminalEngine = e.currentTarget.checked ? 'ghostty' : 'xterm')}
				/>
				<label for="ghostty">Experimental terminal engine (ghostty-web)</label>
			</div>
			<p class="muted">
				The default engine is xterm.js. ghostty-web is pre-1.0: some keyboard shortcuts and copy/paste may misbehave, and in-terminal search is unavailable.
			</p>
		</section>

		{#if session.user}
			<section class="card">
				<h2>Account</h2>
				<dl class="props">
					<dt>Username</dt>
					<dd>{session.user.Username}</dd>
					<dt>Role</dt>
					<dd>{session.isAdmin ? 'Administrator' : 'User'}</dd>
					<dt>User ID</dt>
					<dd>{session.user.Id}</dd>
				</dl>
			</section>

			<section class="card">
				<h2>kubectl access</h2>
				<p class="muted">
					A kubeconfig for every Kubernetes environment you can reach. kubectl talks to the clusters through this server, with your permissions and namespace access. It needs this page to be served over HTTPS.
				</p>
				<button class="btn" type="button" onclick={() => downloadKubeconfig()}>Download kubeconfig</button>
			</section>
		{/if}
	{:else if tab === 'keys'}
		<ApiKeys />
	{:else if tab === 'users'}
		<Users />
	{:else if tab === 'teams'}
		<Teams />
	{:else if tab === 'sso'}
		<Ldap />
		<SsoRules />
		<SsoAllowList />
	{:else if tab === 'access'}
		<Access />
	{:else if tab === 'namespaces'}
		<NamespaceAccess />
	{:else if tab === 'projects'}
		<Projects />
	{:else if tab === 'alerts'}
		<ProjectAlerts />
	{:else if tab === 'groups'}
		<GroupsTags />
	{:else if tab === 'registries'}
		<Registries />
	{:else if tab === 'helm'}
		<HelmRepositories />
	{:else if tab === 'instance'}
		<Instance />
	{:else if tab === 'backup'}
		<Backup />
		<BackupS3 />
	{:else if tab === 'notifications'}
		<NotificationChannels />
	{:else if tab === 'signins'}
		<SignIns />
	{:else}
		<Activity />
	{/if}
</div>

<style>
	.panel :global(section) {
		margin-bottom: 16px;
		max-width: 860px;
	}
	.panel :global(h2) {
		margin: 0 0 12px;
		font-size: 15px;
	}
	.tab-count {
		margin-left: 6px;
		padding: 0 6px;
		border-radius: 999px;
		background: var(--danger);
		color: #fff;
		font-size: 11px;
		font-weight: 700;
		line-height: 16px;
	}
	.field {
		display: flex;
		align-items: center;
		gap: 10px;
	}
</style>
