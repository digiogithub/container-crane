// Pure helpers for container registries.
import type { Registry, RegistryPayload, RegistryType } from '#lib/api/types.ts';

export interface RegistryTypeInfo {
	type: RegistryType;
	label: string;
	/** Address the server uses when the URL is left empty. */
	defaultUrl?: string;
	/** Example address shown as a hint. */
	example?: string;
	/** Labels of the credential fields when they are not a username and password. */
	userLabel?: string;
	secretLabel?: string;
}

export const REGISTRY_TYPES: RegistryTypeInfo[] = [
	{ type: 3, label: 'Custom registry' },
	{ type: 6, label: 'Docker Hub', defaultUrl: 'docker.io' },
	{ type: 8, label: 'GitHub (ghcr.io)', defaultUrl: 'ghcr.io' },
	{ type: 4, label: 'GitLab' },
	{ type: 1, label: 'Quay.io', defaultUrl: 'quay.io' },
	{ type: 2, label: 'Azure' },
	{
		type: 7,
		label: 'AWS ECR',
		example: '123456789012.dkr.ecr.eu-west-1.amazonaws.com',
		userLabel: 'Access key ID',
		secretLabel: 'Secret access key'
	},
	{ type: 5, label: 'ProGet' }
];

export function registryTypeLabel(type: number): string {
	return REGISTRY_TYPES.find((t) => t.type === type)?.label ?? `type ${type}`;
}

export interface RegistryForm {
	name: string;
	type: RegistryType;
	url: string;
	auth: boolean;
	username: string;
	/** Empty on edit keeps the stored password. */
	password: string;
}

export function registryForm(r?: Registry | null): RegistryForm {
	return {
		name: r?.Name ?? '',
		type: r?.Type ?? 3,
		url: r?.URL ?? '',
		auth: r?.Authentication ?? false,
		username: r?.Username ?? '',
		password: ''
	};
}

/** First problem of the form, or null. Creating with authentication needs a password. */
export function registryProblem(f: RegistryForm, creating: boolean, hadPassword = false): string | null {
	if (!f.name.trim()) return 'Give the registry a name.';
	const url = f.url.trim();
	const info = REGISTRY_TYPES.find((t) => t.type === f.type);
	if (!url && !info?.defaultUrl) return 'Enter the registry address, e.g. registry.example.com:5000.';
	if (/\s/.test(url)) return 'The address cannot contain spaces.';
	if (f.type === 7 && !/\.dkr\.ecr\.[a-z0-9-]+\.amazonaws\.com(\.cn)?(:\d+)?\/?$/i.test(url.replace(/^https?:\/\//i, ''))) return 'An ECR address looks like 123456789012.dkr.ecr.eu-west-1.amazonaws.com.';
	if (f.type === 7 && !f.auth) return 'ECR needs an access key: turn on authentication.';
	if (f.auth && !f.username.trim()) return f.type === 7 ? 'Enter the access key ID.' : 'Enter the username.';
	if (f.auth && !f.password && (creating || !hadPassword)) return 'Enter the password or access token.';
	return null;
}

/** Body for create/update. An empty password is omitted (the server keeps the stored one). */
export function registryPayload(f: RegistryForm): RegistryPayload {
	const body: RegistryPayload = {
		Name: f.name.trim(),
		Type: f.type,
		URL: f.url.trim(),
		Authentication: f.auth
	};
	if (f.auth) {
		body.Username = f.username.trim();
		if (f.password) body.Password = f.password;
	}
	return body;
}

/**
 * Tags newest-looking first: `latest` on top, then versions in descending natural order
 * (`v1.10` after `v1.9`), then the rest alphabetically.
 */
export function sortTags(tags: string[]): string[] {
	const collator = new Intl.Collator('en', { numeric: true, sensitivity: 'base' });
	const versionish = (t: string) => /^v?\d/.test(t);
	return [...tags].sort((a, b) => {
		if (a === 'latest' || b === 'latest') return a === 'latest' ? (b === 'latest' ? 0 : -1) : 1;
		const va = versionish(a);
		const vb = versionish(b);
		if (va !== vb) return va ? -1 : 1;
		return va ? collator.compare(b, a) : collator.compare(a, b);
	});
}

/** Image reference to pull `repository:tag` from a registry address (`docker.io` drops the host). */
export function imageReference(registryUrl: string, repository: string, tag: string): string {
	const host = registryUrl.trim().replace(/^[a-z]+:\/\//i, '').replace(/\/+$/, '').split('/')[0] ?? '';
	const prefix = host === '' || host === 'docker.io' || host === 'index.docker.io' ? '' : `${host}/`;
	const repo = prefix === '' ? repository.replace(/^library\//, '') : repository;
	return tag.startsWith('sha256:') ? `${prefix}${repo}@${tag}` : `${prefix}${repo}:${tag}`;
}
