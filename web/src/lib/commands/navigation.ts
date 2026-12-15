/** A navigation target shown in the sidebar and the command palette. */
export interface NavItem {
	id: string;
	label: string;
	href: string;
	/** Inline SVG path data (24x24 viewBox, stroked). */
	icon: string;
	/** Sequence shortcut, e.g. `g d`. */
	keys?: string;
	/** Sub-pages shown under the item in the sidebar. */
	children?: NavItem[];
	/** Only shown when the selected Docker environment is a Swarm manager. */
	swarm?: boolean;
}

const DOT = 'M12 11.5h.01';

export const dockerNav: NavItem[] = [
	{ id: 'containers', label: 'Containers', href: '/docker/containers', keys: 'g c', icon: DOT },
	{ id: 'images', label: 'Images', href: '/docker/images', keys: 'g i', icon: DOT },
	{ id: 'volumes', label: 'Volumes', href: '/docker/volumes', keys: 'g v', icon: DOT },
	{ id: 'networks', label: 'Networks', href: '/docker/networks', keys: 'g n', icon: DOT },
	{ id: 'swarm', label: 'Swarm', href: '/docker/swarm', icon: DOT, swarm: true },
	{ id: 'services', label: 'Services', href: '/docker/services', keys: 'g w', icon: DOT, swarm: true },
	{ id: 'configs', label: 'Configs', href: '/docker/configs', icon: DOT, swarm: true },
	{ id: 'secrets', label: 'Secrets', href: '/docker/secrets', icon: DOT, swarm: true }
];

/** Docker creation pages, offered in the command palette when a Docker environment is selected. */
export const dockerActions: NavItem[] = [
	{ id: 'container-new', label: 'Add container', href: '/docker/containers/new', icon: DOT },
	{ id: 'image-build', label: 'Build image', href: '/docker/images/build', icon: DOT },
	{ id: 'service-new', label: 'Create Swarm service', href: '/docker/services/new', icon: DOT, swarm: true }
];

/** Whether a navigation item applies (Swarm items need a Swarm manager). */
export const navVisible = (item: NavItem, swarmManager: boolean): boolean => !item.swarm || swarmManager;

export const kubeNav: NavItem[] = [
	{ id: 'pods', label: 'Pods', href: '/kubernetes/pods', keys: 'g p', icon: DOT },
	{ id: 'deployments', label: 'Deployments', href: '/kubernetes/deployments', keys: 'g d', icon: DOT },
	{ id: 'statefulsets', label: 'StatefulSets', href: '/kubernetes/statefulsets', icon: DOT },
	{ id: 'cronjobs', label: 'CronJobs', href: '/kubernetes/cronjobs', icon: DOT },
	{ id: 'jobs', label: 'Jobs', href: '/kubernetes/jobs', icon: DOT },
	{ id: 'services', label: 'Services', href: '/kubernetes/services', icon: DOT },
	{ id: 'ingresses', label: 'Ingresses', href: '/kubernetes/ingresses', icon: DOT },
	{ id: 'configmaps', label: 'ConfigMaps', href: '/kubernetes/configmaps', icon: DOT },
	{ id: 'secrets', label: 'Secrets', href: '/kubernetes/secrets', icon: DOT },
	{ id: 'pvcs', label: 'Volume claims', href: '/kubernetes/pvcs', icon: DOT },
	{ id: 'namespaces', label: 'Namespaces', href: '/kubernetes/namespaces', icon: DOT },
	{ id: 'nodes', label: 'Nodes', href: '/kubernetes/nodes', icon: DOT },
	{ id: 'kube-metrics', label: 'Metrics', href: '/kubernetes/metrics', icon: DOT },
	{ id: 'kube-events', label: 'Events', href: '/kubernetes/events', icon: DOT },
	{ id: 'helm', label: 'Helm', href: '/kubernetes/helm', icon: DOT },
	{ id: 'kube-cluster', label: 'Cluster settings', href: '/kubernetes/cluster', icon: DOT }
];

/** Kubernetes actions, offered in the command palette when a Kubernetes environment is selected. */
export const kubeActions: NavItem[] = [
	{ id: 'helm-install', label: 'Install a Helm chart', href: '/kubernetes/helm/new', icon: DOT },
	{ id: 'kube-app-new', label: 'Create a Kubernetes application', href: '/kubernetes/apps/new', icon: DOT }
];

export const templatesNav: NavItem[] = [
	{ id: 'app-templates', label: 'App templates', href: '/templates/app', keys: 'g t', icon: DOT },
	{ id: 'custom-templates', label: 'Custom templates', href: '/templates/custom', icon: DOT }
];

/** Actions available everywhere (the target page checks permissions). */
export const globalActions: (NavItem & { admin?: boolean })[] = [
	{ id: 'custom-template-new', label: 'Create a custom template', href: '/templates/custom/new', icon: DOT },
	{ id: 'helm-repositories', label: 'Manage my Helm repositories', href: '/settings?tab=helm', icon: DOT },
	{ id: 'instance-settings', label: 'Instance settings (templates URL, Helm repository)', href: '/settings?tab=instance', icon: DOT, admin: true },
	{ id: 'backup', label: 'Download a backup', href: '/settings?tab=backup', icon: DOT, admin: true },
	{ id: 'sso-requests', label: 'Single sign-on: pending requests and domain rules', href: '/settings?tab=sso', icon: DOT, admin: true },
	{ id: 'activity-log', label: 'Activity log', href: '/settings?tab=activity', icon: DOT, admin: true },
	{ id: 'sign-in-log', label: 'Sign-in log', href: '/settings?tab=signins', icon: DOT, admin: true }
];

export const mainNav: NavItem[] = [
	{ id: 'dashboard', label: 'Dashboard', href: '/', keys: 'g h', icon: 'M3 12l9-8 9 8M5 10v10h5v-6h4v6h5V10' },
	{ id: 'environments', label: 'Environments', href: '/environments', keys: 'g e', icon: 'M4 6h16v5H4zM4 13h16v5H4zM7 8.5h.01M7 15.5h.01' },
	{
		id: 'docker',
		label: 'Docker',
		href: '/docker',
		icon: 'M3 13h18c0 4-3.5 7-9 7s-9-3-9-7zM6 9h3v3H6zM10 9h3v3h-3zM14 9h3v3h-3zM10 5h3v3h-3z',
		children: dockerNav
	},
	{
		id: 'kubernetes',
		label: 'Kubernetes',
		href: '/kubernetes',
		keys: 'g k',
		icon: 'M12 3l8 4v10l-8 4-8-4V7zM12 8v8M8.5 10l7 4M15.5 10l-7 4',
		children: kubeNav
	},
	{ id: 'stacks', label: 'Stacks', href: '/stacks', keys: 'g s', icon: 'M12 3l9 5-9 5-9-5zM3 13l9 5 9-5' },
	{
		id: 'templates',
		label: 'Templates',
		href: '/templates',
		icon: 'M4 4h7v7H4zM13 4h7v7h-7zM4 13h7v7H4zM13 16.5h7M16.5 13v7',
		children: templatesNav
	},
	{ id: 'settings', label: 'Settings', href: '/settings', keys: 'g ,', icon: 'M12 9a3 3 0 100 6 3 3 0 000-6zM19 12l2-1-1-3-2 .3-1.3-1.3.3-2-3-1-1 2h-2l-1-2-3 1 .3 2L6 7.3 4 7 3 10l2 1v2l-2 1 1 3 2-.3 1.3 1.3-.3 2 3 1 1-2h2l1 2 3-1-.3-2 1.3-1.3 2 .3 1-3-2-1z' }
];

/** Every item including sub-pages (for the command palette and shortcuts). */
export const allNav: NavItem[] = mainNav.flatMap((item) => [item, ...(item.children ?? [])]);

/** Component demos: listed only in development builds (`pnpm dev`). */
export const demoNav: NavItem[] = !import.meta.env.DEV ? [] : [
	{ id: 'demo-table', label: 'Table demo (100k rows)', href: '/demo/table', icon: 'M4 5h16v14H4zM4 10h16M4 15h16M10 5v14' },
	{ id: 'demo-logs', label: 'Log viewer demo', href: '/demo/logs', icon: 'M5 4h14v16H5zM8 8h8M8 12h8M8 16h5' },
	{ id: 'demo-terminal', label: 'Terminal demo', href: '/demo/terminal', icon: 'M4 5h16v14H4zM7 10l3 2-3 2M12 15h5' }
];
