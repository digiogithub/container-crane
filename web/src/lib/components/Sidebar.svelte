<script lang="ts">
	import { page } from '$app/state';
	import { demoNav, mainNav, navVisible, type NavItem } from '#lib/commands/navigation.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { swarmStore } from '#lib/stores/swarm.svelte.ts';
	import { formatKeys } from '#lib/commands/shortcuts.ts';
	import Icon from './Icon.svelte';

	function active(item: NavItem): boolean {
		const path = page.url.pathname;
		return item.href === '/' ? path === '/' : path === item.href || path.startsWith(item.href + '/');
	}

	const manager = $derived(swarmStore.isManager(envs.selectedId));
</script>

<nav class="sidebar" aria-label="Main">
	<a class="brand" href="/">
		<img src="/favicon.svg" alt="" width="28" height="28" />
		<span>container-crane</span>
	</a>
	<ul>
		{#each mainNav as item (item.id)}
			<li>
				<a href={item.href} aria-current={active(item) ? 'page' : undefined} title={item.keys ? `${item.label} (${formatKeys(item.keys)})` : item.label}>
					<Icon path={item.icon} />
					<span>{item.label}</span>
				</a>
				{#if item.children}
					<ul class="sub">
						{#each item.children.filter((c) => navVisible(c, manager)) as child (child.id)}
							<li>
								<a href={child.href} aria-current={active(child) ? 'page' : undefined} title={child.keys ? `${child.label} (${formatKeys(child.keys)})` : child.label}>
									<span>{child.label}</span>
								</a>
							</li>
						{/each}
					</ul>
				{/if}
			</li>
		{/each}
	</ul>
	{#if demoNav.length}
		<p class="group">Demos</p>
		<ul>
			{#each demoNav as item (item.id)}
				<li>
					<a href={item.href} aria-current={active(item) ? 'page' : undefined}>
						<Icon path={item.icon} />
						<span>{item.label}</span>
					</a>
				</li>
			{/each}
		</ul>
	{/if}
</nav>

<style>
	.sidebar {
		display: flex;
		flex-direction: column;
		gap: 4px;
		height: 100%;
		padding: 12px 10px;
		background: var(--bg-elevated);
		border-right: 1px solid var(--border);
		overflow-y: auto;
	}
	.brand {
		display: flex;
		align-items: center;
		gap: 10px;
		padding: 6px 8px 14px;
		font-weight: 650;
		color: var(--fg);
		text-decoration: none;
	}
	ul {
		list-style: none;
		margin: 0;
		padding: 0;
		display: grid;
		gap: 2px;
	}
	li a {
		display: flex;
		align-items: center;
		gap: 10px;
		padding: 7px 10px;
		border-radius: var(--radius);
		color: var(--fg-muted);
		text-decoration: none;
	}
	li a:hover {
		background: var(--bg-hover);
		color: var(--fg);
	}
	li a[aria-current='page'] {
		background: var(--accent-soft);
		color: var(--fg);
		font-weight: 600;
	}
	.sub {
		margin: 2px 0 4px;
	}
	.sub a {
		padding: 4px 10px 4px 38px;
		font-size: 13px;
	}
	.group {
		margin: 16px 10px 4px;
		font-size: 11px;
		text-transform: uppercase;
		letter-spacing: 0.06em;
		color: var(--fg-muted);
	}
</style>
