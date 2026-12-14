// Pure helpers for stacks deployed from a git repository.
import type { AutoUpdatePayload, Stack, StackCreateRepository, StackEnvVar, StackGitUpdate } from '#lib/api/types.ts';

export const DEFAULT_REFERENCE = 'refs/heads/main';
export const DEFAULT_COMPOSE_PATH = 'docker-compose.yml';

/** Form state of the repository source and of the git settings form. */
export interface GitForm {
	url: string;
	reference: string;
	/** Compose file or manifest path inside the repository. */
	path: string;
	auth: boolean;
	username: string;
	/** Empty on settings updates keeps the stored password. */
	password: string;
	skipTls: boolean;
	/** Poll the remote every `interval` when on. */
	polling: boolean;
	interval: string;
	/** Webhook UUID; empty when the webhook is off. */
	webhook: string;
	forcePull: boolean;
}

export function emptyGitForm(): GitForm {
	return {
		url: '',
		reference: DEFAULT_REFERENCE,
		path: DEFAULT_COMPOSE_PATH,
		auth: false,
		username: '',
		password: '',
		skipTls: false,
		polling: false,
		interval: '5m',
		webhook: '',
		forcePull: false
	};
}

/** The form for an existing git stack (password blank: keep the stored one). */
export function gitFormFromStack(s: Pick<Stack, 'GitConfig' | 'AutoUpdate' | 'Webhook'>): GitForm {
	const g = s.GitConfig;
	const au = s.AutoUpdate;
	return {
		url: g?.URL ?? '',
		reference: g?.ReferenceName ?? '',
		path: g?.ConfigFilePath ?? '',
		auth: !!g?.Authentication,
		username: g?.Authentication?.Username ?? '',
		password: '',
		skipTls: g?.TLSSkipVerify ?? false,
		polling: !!au?.Interval,
		interval: au?.Interval || '5m',
		webhook: au?.Webhook || s.Webhook || '',
		forcePull: au?.ForcePullImage ?? false
	};
}

/** Seconds of a Go-style interval (`1h30m`, `5m`, `90s`); null when invalid. */
export function parseInterval(text: string): number | null {
	const t = text.trim();
	if (!/^(\d+[hms])+$/.test(t)) return null;
	let total = 0;
	for (const [, n, unit] of t.matchAll(/(\d+)([hms])/g)) total += Number(n) * (unit === 'h' ? 3600 : unit === 'm' ? 60 : 1);
	return total;
}

/** Same rule as the server: units h, m, s and at least one minute. */
export function intervalProblem(text: string): string | null {
	const s = parseInterval(text);
	if (s == null) return 'Use an interval such as 5m, 1h or 1h30m.';
	if (s < 60) return 'The interval must be at least 1m.';
	return null;
}

/** The server only clones over HTTP(S). */
export function repoUrlProblem(url: string): string | null {
	const u = url.trim();
	if (!u) return 'Enter the repository URL.';
	if (!/^https?:\/\/\S+$/i.test(u)) return 'Use an http:// or https:// repository URL.';
	return null;
}

/** A path relative to the repository root: no leading `/`, no `..`, `.` or `.git` segments. */
export function repoPathProblem(path: string): string | null {
	const p = path.trim();
	if (!p) return 'Enter the path of the file in the repository.';
	if (p.startsWith('/') || p.includes('\\') || p.split('/').some((s) => !s || s === '.' || s === '..' || s === '.git')) return 'Use a path relative to the repository root, e.g. deploy/compose.yml.';
	return null;
}

/** First problem of a git form, or null. `creating` requires the password when auth is on. */
export function gitFormProblem(f: GitForm, creating: boolean): string | null {
	if (creating) {
		const u = repoUrlProblem(f.url);
		if (u) return u;
		const p = repoPathProblem(f.path);
		if (p) return p;
	}
	if (f.auth && creating && !f.password) return 'Enter the password or token for the repository.';
	if (f.polling) return intervalProblem(f.interval);
	return null;
}

export function autoUpdatePayload(f: GitForm): AutoUpdatePayload {
	return {
		Interval: f.polling ? f.interval.trim() : '',
		Webhook: f.webhook.trim(),
		ForcePullImage: f.forcePull
	};
}

const hasAutoUpdate = (f: GitForm) => f.polling || !!f.webhook.trim();

/** Body of `POST /api/stacks/create/{standalone,swarm,kubernetes}/repository` (`swarmId`: Swarm stacks). */
export function repositoryPayload(
	family: 'docker' | 'kubernetes',
	f: GitForm,
	name: string,
	options: { namespace?: string; env?: StackEnvVar[]; swarmId?: string } = {}
): StackCreateRepository {
	const body: StackCreateRepository = {
		RepositoryURL: f.url.trim(),
		RepositoryReferenceName: f.reference.trim(),
		RepositoryAuthentication: f.auth,
		TLSSkipVerify: f.skipTls,
		AutoUpdate: hasAutoUpdate(f) ? autoUpdatePayload(f) : null
	};
	if (f.auth) {
		body.RepositoryUsername = f.username;
		body.RepositoryPassword = f.password;
	}
	if (family === 'kubernetes') {
		body.StackName = name;
		body.Namespace = options.namespace?.trim() || 'default';
		body.ManifestFile = f.path.trim();
	} else {
		body.Name = name;
		body.ComposeFile = f.path.trim();
		body.Env = options.env ?? [];
		if (options.swarmId) body.SwarmID = options.swarmId;
	}
	return body;
}

/** Body of `POST /api/stacks/{id}/git` (settings only, no redeploy). Auto-update is always sent. */
export function gitSettingsPayload(f: GitForm): StackGitUpdate {
	const body: StackGitUpdate = {
		RepositoryReferenceName: f.reference.trim(),
		RepositoryAuthentication: f.auth,
		TLSSkipVerify: f.skipTls,
		AutoUpdate: autoUpdatePayload(f)
	};
	if (f.auth) {
		body.RepositoryUsername = f.username;
		if (f.password) body.RepositoryPassword = f.password;
	}
	return body;
}

/** URL a git host calls to trigger a redeploy (`origin` e.g. `https://crane.example.com`). */
export function webhookUrl(origin: string, webhook: string): string {
	return `${origin.replace(/\/+$/, '')}/api/stacks/webhooks/${webhook}`;
}

/** New random webhook id (UUID v4). */
export function newWebhookId(random: () => string = () => crypto.randomUUID()): string {
	return random();
}

/** Abbreviated commit hash for display. */
export function shortCommit(hash: string | null | undefined): string {
	return hash ? hash.slice(0, 7) : '';
}

/** Whether a stack is deployed from git. */
export const isGitStack = (s: Pick<Stack, 'GitConfig'> | null | undefined): boolean => !!s?.GitConfig;
