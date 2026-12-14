<script lang="ts">
	import '../app.css';
	import { onMount, untrack, type Snippet } from 'svelte';
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import Sidebar from '#lib/components/Sidebar.svelte';
	import TopBar from '#lib/components/TopBar.svelte';
	import CommandPalette, { type Command } from '#lib/components/CommandPalette.svelte';
	import ShortcutHelp from '#lib/components/ShortcutHelp.svelte';
	import UpdatePrompt from '#lib/components/UpdatePrompt.svelte';
	import Toasts from '#lib/components/Toasts.svelte';
	import NotificationsPanel from '#lib/components/NotificationsPanel.svelte';
	import { serverNotifications } from '#lib/stores/server-notifications.svelte.ts';
	import ConfirmDialog from '#lib/components/ConfirmDialog.svelte';
	import { allNav, demoNav, dockerActions, globalActions, kubeActions, navVisible } from '#lib/commands/navigation.ts';
	import { swarmStore } from '#lib/stores/swarm.svelte.ts';
	import { shortcuts } from '#lib/commands/shortcuts.ts';
	import { theme } from '#lib/stores/theme.svelte.ts';
	import { THEME_PREFERENCES } from '#lib/stores/theme.ts';
	import { session } from '#lib/stores/session.svelte.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { kindLabel } from '#lib/stores/environments.ts';
	import { guardRedirect, isPublic } from '#lib/stores/guard.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';
	import { apiHooks } from '#lib/api/client.ts';
	import { downloadKubeconfig } from '#lib/kubeconfig-download.ts';

	let { children }: { children: Snippet } = $props();

	let paletteOpen = $state(false);
	let helpOpen = $state(false);
	let notificationsOpen = $state(false);
	let navOpen = $state(false);
	let online = $state(true);

	const publicPage = $derived(isPublic(page.url.pathname));

	const swarmManager = $derived(envs.selectedFamily === 'docker' && swarmStore.isManager(envs.selectedId));

	const commands: Command[] = $derived([
		...[...allNav, ...demoNav].filter((item) => navVisible(item, swarmManager)).map((item) => ({
			id: `nav:${item.id}`,
			label: item.label,
			group: 'Go to',
			keys: item.keys,
			run: () => void goto(item.href)
		})),
		...envs.list.map((env) => ({
			id: `env:${env.id}`,
			label: `${env.name} (${kindLabel(env.kind)})${env.id === envs.selectedId ? ' · current' : ''}`,
			group: 'Environment',
			run: () => envs.select(env.id)
		})),
		{ id: 'env:refresh', label: 'Refresh environments', group: 'Environment', run: () => void envs.refresh() },
		...(envs.selectedFamily === 'docker'
			? dockerActions.filter((item) => navVisible(item, swarmManager)).map((item) => ({ id: `docker:${item.id}`, label: item.label, group: 'Docker', run: () => void goto(item.href) }))
			: []),
		...(envs.selectedFamily === 'kubernetes'
			? kubeActions.map((item) => ({ id: `kube:${item.id}`, label: item.label, group: 'Kubernetes', run: () => void goto(item.href) }))
			: []),
		...globalActions
			.filter((item) => !item.admin || session.isAdmin)
			.map((item) => ({ id: `action:${item.id}`, label: item.label, group: 'Actions', run: () => void goto(item.href) })),
		...(envs.list.some((e) => e.kind.startsWith('kubernetes'))
			? [{ id: 'kubeconfig', label: 'Download kubeconfig (all clusters)', group: 'Kubernetes', run: () => void downloadKubeconfig() }]
			: []),
		...THEME_PREFERENCES.map((pref) => ({
			id: `theme:${pref}`,
			label: `Use ${pref} theme`,
			group: 'Theme',
			run: () => theme.set(pref)
		})),
		{
			id: 'notifications',
			label: `Show notifications${toasts.unread ? ` (${toasts.unread} unread)` : ''}`,
			group: 'Help',
			run: () => (notificationsOpen = true)
		},
		{ id: 'help', label: 'Show keyboard shortcuts', group: 'Help', keys: '?', run: () => (helpOpen = true) },
		{ id: 'logout', label: 'Sign out', group: 'Session', run: () => void logout() }
	]);

	async function logout() {
		await session.logout();
		envs.reset();
		await goto('/login');
	}

	onMount(() => {
		theme.init();
		online = navigator.onLine;
		const setOnline = () => (online = navigator.onLine);
		window.addEventListener('online', setOnline);
		window.addEventListener('offline', setOnline);

		// Global API reactions: a 401 anywhere ends the session (the guard redirects to
		// /login); missing permissions and failed mutations become toasts. Failed GETs
		// are rendered inline by the pages.
		apiHooks.onUnauthorized = () => {
			if (session.state === 'authenticated') toasts.warn('Your session has ended. Sign in again.');
			session.expire();
		};
		apiHooks.onError = (error, method) => {
			if (error.kind === 'forbidden') toasts.error(`Permission denied${error.details ? `: ${error.details}` : ''}`);
			else if (method !== 'GET') toasts.error(error.text);
		};
		void session.load();

		const offs = [
			shortcuts.register({ id: 'palette', keys: 'mod+k', description: 'Open the command palette', allowInInput: true, handler: () => (paletteOpen = !paletteOpen) }),
			shortcuts.register({ id: 'help', keys: '?', description: 'Show keyboard shortcuts', handler: () => (helpOpen = true) }),
			shortcuts.register({
				id: 'filter',
				keys: '/',
				description: 'Focus the filter of the current list',
				handler: () => document.querySelector<HTMLInputElement>('[data-filter-input]')?.focus()
			}),
			...allNav
				.filter((item) => item.keys)
				.map((item) =>
					shortcuts.register({ id: `nav:${item.id}`, keys: item.keys!, description: `Go to ${item.label}`, group: 'Navigation', handler: () => void goto(item.href) })
				)
		];
		const onkeydown = (e: KeyboardEvent) => {
			if (e.defaultPrevented || e.isComposing) return;
			if (session.state !== 'authenticated') return;
			// Dialogs handle their own keys (Esc, arrows) while open.
			if ((paletteOpen || helpOpen || notificationsOpen) && !(e.key.toLowerCase() === 'k' && (e.ctrlKey || e.metaKey))) return;
			shortcuts.handle(e);
		};
		window.addEventListener('keydown', onkeydown);
		return () => {
			offs.forEach((off) => off());
			apiHooks.onUnauthorized = undefined;
			apiHooks.onError = undefined;
			window.removeEventListener('keydown', onkeydown);
			window.removeEventListener('online', setOnline);
			window.removeEventListener('offline', setOnline);
		};
	});

	// Route guard: anonymous users go to /login, signed-in users leave it.
	$effect(() => {
		const target = guardRedirect(session.state, page.url);
		if (target && target !== page.url.pathname + page.url.search) void goto(target, { replace: true }).catch(() => location.replace(target));
	});

	// Environments follow the session.
	$effect(() => {
		if (session.state === 'authenticated' && !envs.loaded && !envs.loading) void envs.refresh();
		if (session.state === 'anonymous') {
			envs.reset();
			swarmStore.reset();
		}
	});

	// The bell's server unread count is polled while signed in.
	$effect(() => {
		if (session.state !== 'authenticated') {
			untrack(() => serverNotifications.reset());
			return;
		}
		return untrack(() => serverNotifications.startPolling());
	});

	// Swarm pages and navigation follow the selected Docker environment's membership.
	$effect(() => {
		const id = envs.selectedId;
		if (envs.selectedFamily === 'docker' && id != null) untrack(() => void swarmStore.ensure(id));
	});

	// Close the mobile navigation after navigating.
	$effect(() => {
		void page.url.pathname;
		navOpen = false;
	});
</script>

{#if publicPage}
	{@render children()}
{:else if session.state === 'authenticated'}
	<a class="skip" href="#main">Skip to content</a>
	<div class="shell" class:nav-open={navOpen}>
		<aside class="nav">
			<Sidebar />
		</aside>
		<div class="content">
			<TopBar {online} onpalette={() => (paletteOpen = true)} onhelp={() => (helpOpen = true)} onnotifications={() => (notificationsOpen = !notificationsOpen)} onmenu={() => (navOpen = !navOpen)} onlogout={logout} />
			<main id="main" tabindex="-1">
				{@render children()}
			</main>
		</div>
	</div>
	<CommandPalette bind:open={paletteOpen} {commands} />
	<ShortcutHelp bind:open={helpOpen} />
	<NotificationsPanel bind:open={notificationsOpen} />
{:else}
	<div class="splash" role="status" aria-live="polite">
		<img src="/favicon.svg" alt="" width="40" height="40" />
		<span class="muted">Loading…</span>
	</div>
{/if}

<Toasts />
<ConfirmDialog />
<UpdatePrompt />

<style>
	.splash {
		display: grid;
		place-content: center;
		justify-items: center;
		gap: 12px;
		height: 100vh;
		height: 100dvh;
	}
	.shell {
		display: grid;
		grid-template-columns: var(--sidebar-width) minmax(0, 1fr);
		height: 100vh;
		height: 100dvh;
	}
	.nav {
		min-height: 0;
	}
	.content {
		display: flex;
		flex-direction: column;
		min-width: 0;
		min-height: 0;
	}
	main {
		flex: 1;
		min-height: 0;
		overflow: auto;
		padding: 20px 24px;
		display: flex;
		flex-direction: column;
	}
	main:focus {
		outline: none;
	}
	.skip {
		position: absolute;
		left: 8px;
		top: -40px;
		z-index: 100;
		padding: 6px 10px;
		background: var(--bg-elevated);
		border-radius: var(--radius);
	}
	.skip:focus {
		top: 8px;
	}
	@media (max-width: 800px) {
		.shell {
			grid-template-columns: minmax(0, 1fr);
		}
		.nav {
			position: fixed;
			inset: 0 auto 0 0;
			width: var(--sidebar-width);
			z-index: 40;
			transform: translateX(-100%);
			transition: transform 0.15s ease;
		}
		.nav-open .nav {
			transform: none;
			box-shadow: var(--shadow);
		}
	}
</style>
