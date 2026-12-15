<script lang="ts">
	import { page } from '$app/state';
	import { demoNav, mainNav, navVisible, type NavItem } from '#lib/commands/navigation.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { swarmStore } from '#lib/stores/swarm.svelte.ts';
	import { formatKeys } from '#lib/commands/shortcuts.ts';
	import { projectStore } from '#lib/stores/projects.svelte.ts';
	import { session } from '#lib/stores/session.svelte.ts';
	import { sidebar } from '#lib/stores/sidebar.svelte.ts';
	import { childId, projectId } from '#lib/sidebar.ts';
	import Icon from './Icon.svelte';

	function active(item: NavItem): boolean {
		const path = page.url.pathname;
		return item.href === '/' ? path === '/' : path === item.href || path.startsWith(item.href + '/');
	}

	const manager = $derived(swarmStore.isManager(envs.selectedId));
	const PROJECT_ICON = 'M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z';
	const CHEVRON = 'M9 6l6 6-6 6';
	const EYE = 'M2 12s4-7 10-7 10 7 10 7-4 7-10 7S2 12 2 12zM12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6z';
	const EYE_OFF = 'M3 3l18 18M10.6 5.1A10 10 0 0 1 12 5c6 0 10 7 10 7a17 17 0 0 1-3.2 3.9M6.1 6.1C3.6 7.8 2 12 2 12s4 7 10 7a9.6 9.6 0 0 0 4.4-1.1M9.9 9.9a3 3 0 0 0 4.2 4.2';
	/** Entries that cannot be hidden: the way back to every setting. */
	const PINNED = new Set(['settings']);

	$effect(() => {
		const user = session.user?.Id ?? null;
		sidebar.use(user);
		void projectStore.load(user);
	});

	/** Shown unless hidden; the current page always stays visible. */
	const shown = (id: string, isActive: boolean) => sidebar.editing || isActive || !sidebar.isHidden(id);
	/** Entries of a collapsed section are folded away, except the current page. */
	const unfolded = (section: string, isActive: boolean) => sidebar.editing || isActive || !sidebar.isCollapsed(section);
</script>

{#snippet visibility(id: string, label: string)}
	{#if sidebar.editing && !PINNED.has(id)}
		<button
			class="vis"
			type="button"
			aria-pressed={!sidebar.isHidden(id)}
			title={sidebar.isHidden(id) ? `Show ${label}` : `Hide ${label}`}
			aria-label={sidebar.isHidden(id) ? `Show ${label}` : `Hide ${label}`}
			onclick={() => sidebar.toggleHidden(id)}><Icon path={sidebar.isHidden(id) ? EYE_OFF : EYE} size={14} /></button
		>
	{/if}
{/snippet}

{#snippet fold(id: string, label: string)}
	{#if !sidebar.editing}
		<button
			class="fold"
			class:open={!sidebar.isCollapsed(id)}
			type="button"
			aria-expanded={!sidebar.isCollapsed(id)}
			title={sidebar.isCollapsed(id) ? `Expand ${label}` : `Collapse ${label}`}
			aria-label={sidebar.isCollapsed(id) ? `Expand ${label}` : `Collapse ${label}`}
			onclick={() => sidebar.toggleCollapsed(id)}><Icon path={CHEVRON} size={14} /></button
		>
	{/if}
{/snippet}

<nav class="sidebar" aria-label="Main">
	<a class="brand" href="/">
		<img src="/favicon.svg" alt="" width="28" height="28" />
		<span>container-crane</span>
	</a>
	<ul>
		{#each mainNav as item (item.id)}
			{@const children = (item.children ?? []).filter((c) => navVisible(c, manager))}
			{#if shown(item.id, active(item))}
				<li class:hidden-entry={sidebar.isHidden(item.id)}>
					<div class="entry">
						<a href={item.href} aria-current={active(item) ? 'page' : undefined} title={item.keys ? `${item.label} (${formatKeys(item.keys)})` : item.label}>
							<Icon path={item.icon} />
							<span>{item.label}</span>
						</a>
						{#if children.length}{@render fold(item.id, item.label)}{/if}
						{@render visibility(item.id, item.label)}
					</div>
					{#if children.length}
						<ul class="sub">
							{#each children as child (child.id)}
								{@const cid = childId(item.id, child.id)}
								{#if unfolded(item.id, active(child)) && shown(cid, active(child))}
									<li class:hidden-entry={sidebar.isHidden(cid)}>
										<div class="entry">
											<a href={child.href} aria-current={active(child) ? 'page' : undefined} title={child.keys ? `${child.label} (${formatKeys(child.keys)})` : child.label}>
												<span>{child.label}</span>
											</a>
											{@render visibility(cid, child.label)}
										</div>
									</li>
								{/if}
							{/each}
						</ul>
					{/if}
				</li>
			{/if}
		{/each}
	</ul>
	{#if projectStore.list.length}
		<div class="group">
			<span>Projects</span>
			{@render fold('projects', 'projects')}
		</div>
		<ul>
			{#each projectStore.list as p (p.id)}
				{@const pid = projectId(p.id)}
				{@const isActive = page.url.pathname === `/projects/${p.id}`}
				{#if unfolded('projects', isActive) && shown(pid, isActive)}
					<li class:hidden-entry={sidebar.isHidden(pid)}>
						<div class="entry">
							<a href="/projects/{p.id}" aria-current={isActive ? 'page' : undefined} title={p.description || p.name}>
								<Icon path={PROJECT_ICON} />
								<span>{p.name}</span>
							</a>
							{@render visibility(pid, p.name)}
						</div>
					</li>
				{/if}
			{/each}
		</ul>
	{/if}
	{#if demoNav.length}
		<div class="group">
			<span>Demos</span>
			{@render fold('demos', 'demos')}
		</div>
		<ul>
			{#each demoNav as item (item.id)}
				{#if unfolded('demos', active(item))}
					<li>
						<a href={item.href} aria-current={active(item) ? 'page' : undefined}>
							<Icon path={item.icon} />
							<span>{item.label}</span>
						</a>
					</li>
				{/if}
			{/each}
		</ul>
	{/if}
	<div class="customize">
		{#if sidebar.editing}
			<button class="btn small" type="button" onclick={() => sidebar.reset()} title="Show every entry and expand every section">Reset</button>
			<button class="btn small primary" type="button" onclick={() => (sidebar.editing = false)}>Done</button>
		{:else}
			<button class="btn small" type="button" onclick={() => (sidebar.editing = true)} title="Choose the entries shown in this menu (saved in this browser)"
				>Customize menu</button
			>
		{/if}
	</div>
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
	.entry {
		display: flex;
		align-items: center;
		gap: 2px;
	}
	.entry > a {
		flex: 1;
		min-width: 0;
	}
	.fold,
	.vis {
		display: inline-flex;
		align-items: center;
		justify-content: center;
		width: 24px;
		height: 24px;
		flex: none;
		padding: 0;
		border: 0;
		border-radius: var(--radius);
		background: transparent;
		color: var(--fg-muted);
		cursor: pointer;
	}
	.fold:hover,
	.vis:hover {
		background: var(--bg-hover);
		color: var(--fg);
	}
	.fold.open :global(svg) {
		transform: rotate(90deg);
	}
	.hidden-entry > .entry > a {
		opacity: 0.45;
		text-decoration: line-through;
	}
	.group {
		display: flex;
		align-items: center;
		justify-content: space-between;
	}
	.customize {
		display: flex;
		gap: 6px;
		margin-top: auto;
		padding: 12px 6px 0;
	}
</style>
