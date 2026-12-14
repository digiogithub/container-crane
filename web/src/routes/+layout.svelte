<script lang="ts">
	import '../app.css';
	import { onMount, type Snippet } from 'svelte';
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import Sidebar from '#lib/components/Sidebar.svelte';
	import TopBar from '#lib/components/TopBar.svelte';
	import CommandPalette, { type Command } from '#lib/components/CommandPalette.svelte';
	import ShortcutHelp from '#lib/components/ShortcutHelp.svelte';
	import UpdatePrompt from '#lib/components/UpdatePrompt.svelte';
	import { demoNav, mainNav } from '#lib/commands/navigation.ts';
	import { shortcuts } from '#lib/commands/shortcuts.ts';
	import { theme } from '#lib/stores/theme.svelte.ts';
	import { THEME_PREFERENCES } from '#lib/stores/theme.ts';

	let { children }: { children: Snippet } = $props();

	let paletteOpen = $state(false);
	let helpOpen = $state(false);
	let navOpen = $state(false);
	let online = $state(true);

	const commands: Command[] = [
		...[...mainNav, ...demoNav].map((item) => ({
			id: `nav:${item.id}`,
			label: item.label,
			group: 'Go to',
			keys: item.keys,
			run: () => void goto(item.href)
		})),
		...THEME_PREFERENCES.map((pref) => ({
			id: `theme:${pref}`,
			label: `Use ${pref} theme`,
			group: 'Theme',
			run: () => theme.set(pref)
		})),
		{ id: 'help', label: 'Show keyboard shortcuts', group: 'Help', keys: '?', run: () => (helpOpen = true) }
	];

	onMount(() => {
		theme.init();
		online = navigator.onLine;
		const setOnline = () => (online = navigator.onLine);
		window.addEventListener('online', setOnline);
		window.addEventListener('offline', setOnline);

		const offs = [
			shortcuts.register({ id: 'palette', keys: 'mod+k', description: 'Open the command palette', allowInInput: true, handler: () => (paletteOpen = !paletteOpen) }),
			shortcuts.register({ id: 'help', keys: '?', description: 'Show keyboard shortcuts', handler: () => (helpOpen = true) }),
			shortcuts.register({
				id: 'filter',
				keys: '/',
				description: 'Focus the filter of the current list',
				handler: () => document.querySelector<HTMLInputElement>('[data-filter-input]')?.focus()
			}),
			...mainNav
				.filter((item) => item.keys)
				.map((item) =>
					shortcuts.register({ id: `nav:${item.id}`, keys: item.keys!, description: `Go to ${item.label}`, group: 'Navigation', handler: () => void goto(item.href) })
				)
		];
		const onkeydown = (e: KeyboardEvent) => {
			if (e.defaultPrevented || e.isComposing) return;
			// Dialogs handle their own keys (Esc, arrows) while open.
			if ((paletteOpen || helpOpen) && !(e.key.toLowerCase() === 'k' && (e.ctrlKey || e.metaKey))) return;
			shortcuts.handle(e);
		};
		window.addEventListener('keydown', onkeydown);
		return () => {
			offs.forEach((off) => off());
			window.removeEventListener('keydown', onkeydown);
			window.removeEventListener('online', setOnline);
			window.removeEventListener('offline', setOnline);
		};
	});

	// Close the mobile navigation after navigating.
	$effect(() => {
		void page.url.pathname;
		navOpen = false;
	});
</script>

<a class="skip" href="#main">Skip to content</a>
<div class="shell" class:nav-open={navOpen}>
	<aside class="nav">
		<Sidebar />
	</aside>
	<div class="content">
		<TopBar {online} onpalette={() => (paletteOpen = true)} onhelp={() => (helpOpen = true)} onmenu={() => (navOpen = !navOpen)} />
		<main id="main" tabindex="-1">
			{@render children()}
		</main>
	</div>
</div>

<CommandPalette bind:open={paletteOpen} {commands} />
<ShortcutHelp bind:open={helpOpen} />
<UpdatePrompt />

<style>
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
