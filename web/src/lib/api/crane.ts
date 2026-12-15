// Session, users, environments and access control endpoints.
import { http, request, send, type RequestOptions } from './client';
import type {
	ActivityEntry,
	RegistryCatalog,
	RegistryManifest,
	RegistryTags,
	S3FreshRestore,
	McpGrantKind,
	McpWriteAccess,
	McpWriteGrants,
	AuthLogEntry,
	DrainReport,
	EndpointGroup,
	EndpointUpdate,
	NamespaceAccess,
	Project,
	ProjectInput,
	InstanceSettings,
	LdapSettingsInput,
	Registry,
	RegistryPayload,
	ResourceControl,
	ResourceControlCreate,
	ResourceControlUpdate,
	Status,
	Stack,
	StackCreateRepository,
	StackGitUpdate,
	StackEnvVar,
	Tag,
	Team,
	TeamMembership,
	ApiKey,
	ApiKeyCreated,
	AuthProvider,
	Endpoint,
	Environment,
	EnvironmentCreate,
	RoleBinding,
	SsoApproval,
	SsoDomainRule,
	SsoIdentity,
	SsoPendingRequest,
	SsoProvider,
	User,
	UserRole
} from './types';

import type { S3Archive, S3BackupSettings, S3BackupSettingsUpdate, S3BackupStatus } from '#lib/backup-s3.ts';

const quiet: RequestOptions = { quiet: true };

export const auth = {
	login: (Username: string, Password: string) => http.post<{ jwt: string }>('/api/auth', { Username, Password }, quiet),
	logout: () => http.post<null>('/api/auth/logout', undefined, quiet),
	me: (options?: RequestOptions) => http.get<User>('/api/users/me', { ...quiet, ...options }),
	providers: () => http.get<{ providers: AuthProvider[] }>('/api/crane/auth/providers', quiet),
	/** Public settings; `AuthenticationMethod` 2 means directory (LDAP) accounts sign in. */
	publicSettings: () => http.get<{ AuthenticationMethod: number }>('/api/settings/public', quiet),
	/** `true` when an administrator exists (204), `false` when none does (404). */
	adminExists: async () => {
		const r = await request<null>('GET', '/api/users/admin/check', quiet);
		if (r.ok) return { ok: true as const, data: true };
		if (r.error.status === 404) return { ok: true as const, data: false };
		return r;
	},
	initAdmin: (Username: string, Password: string, setupToken: string) =>
		http.post<User>('/api/users/admin/init', { Username, Password }, { ...quiet, headers: { 'X-Setup-Token': setupToken } })
};

export const users = {
	list: () => http.get<User[]>('/api/users'),
	create: (Username: string, Password: string, Role: UserRole) => http.post<User>('/api/users', { Username, Password, Role }),
	remove: (id: number) => http.delete(`/api/users/${id}`),
	tokens: (id: number) => http.get<ApiKey[]>(`/api/users/${id}/tokens`),
	createToken: (id: number, description: string, password: string) =>
		http.post<ApiKeyCreated>(`/api/users/${id}/tokens`, { description, password }, quiet),
	removeToken: (id: number, keyId: number) => http.delete(`/api/users/${id}/tokens/${keyId}`)
};

export const sso = {
	list: () => http.get<SsoIdentity[]>('/api/crane/sso/identities'),
	add: (email: string, provider: SsoProvider | null, user_id: number) => http.post<SsoIdentity>('/api/crane/sso/identities', { email, provider, user_id }),
	remove: (id: number) => http.delete(`/api/crane/sso/identities/${id}`),
	rules: () => http.get<SsoDomainRule[]>('/api/crane/sso/domain-rules'),
	createRule: (rule: Omit<SsoDomainRule, 'id'>) => http.post<SsoDomainRule>('/api/crane/sso/domain-rules', rule),
	updateRule: (id: number, rule: Omit<SsoDomainRule, 'id'>) => http.put<SsoDomainRule>(`/api/crane/sso/domain-rules/${id}`, rule),
	removeRule: (id: number) => http.delete(`/api/crane/sso/domain-rules/${id}`),
	pending: (opts?: RequestOptions) => http.get<SsoPendingRequest[]>('/api/crane/sso/pending', opts),
	approve: (id: number, username: string | null) => http.post<SsoApproval>(`/api/crane/sso/pending/${id}/approve`, username ? { username } : {}),
	reject: (id: number) => http.delete(`/api/crane/sso/pending/${id}`)
};

export const teams = {
	list: () => http.get<Team[]>('/api/teams'),
	create: (Name: string, TeamLeaders: number[]) => http.post<Team>('/api/teams', { Name, TeamLeaders }),
	rename: (id: number, Name: string) => http.put<Team>(`/api/teams/${id}`, { Name }),
	remove: (id: number) => http.delete(`/api/teams/${id}`),
	memberships: (id: number) => http.get<TeamMembership[]>(`/api/teams/${id}/memberships`),
	addMember: (TeamID: number, UserID: number, Role: 1 | 2) => http.post<TeamMembership>('/api/team_memberships', { UserID, TeamID, Role }),
	setRole: (membershipId: number, m: Pick<TeamMembership, 'UserID' | 'TeamID' | 'Role'>) => http.put<TeamMembership>(`/api/team_memberships/${membershipId}`, m),
	removeMember: (membershipId: number) => http.delete(`/api/team_memberships/${membershipId}`)
};

export const groups = {
	list: () => http.get<EndpointGroup[]>('/api/endpoint_groups'),
	create: (Name: string, Description: string, TagIDs: number[] = []) => http.post<EndpointGroup>('/api/endpoint_groups', { Name, Description, TagIDs }),
	update: (id: number, g: { Name?: string; Description?: string; TagIDs?: number[] }) => http.put<EndpointGroup>(`/api/endpoint_groups/${id}`, g),
	remove: (id: number) => http.delete(`/api/endpoint_groups/${id}`)
};

export const tags = {
	list: () => http.get<Tag[]>('/api/tags'),
	create: (Name: string) => http.post<Tag>('/api/tags', { Name }),
	remove: (id: number) => http.delete(`/api/tags/${id}`)
};

/** Server-side filters of the activity and sign-in logs (see `logQuery` in `routes/settings/activity.ts`). */
export type LogQuery = Record<string, string | number | undefined>;

const csv: RequestOptions = { headers: { Accept: 'text/csv' }, timeout: 120_000 };

export const activity = {
	list: (query: LogQuery = {}, before?: number, limit = 100) => http.get<ActivityEntry[]>('/api/crane/activity', { query: { ...query, before, limit } }),
	/** CSV of every matching entry (raw response: the caller saves the blob). */
	export: (query: LogQuery = {}) => send('GET', '/api/crane/activity/export', { ...csv, query })
};

export const authLog = {
	list: (query: LogQuery = {}, before?: number, limit = 100) => http.get<AuthLogEntry[]>('/api/crane/auth-log', { query: { ...query, before, limit } }),
	export: (query: LogQuery = {}) => send('GET', '/api/crane/auth-log/export', { ...csv, query })
};

export const namespaceAccess = {
	get: (env: number, ns: string) => http.get<NamespaceAccess>(`/api/crane/environments/${env}/namespaces/${encodeURIComponent(ns)}/access`),
	put: (env: number, ns: string, access: NamespaceAccess) =>
		http.put<NamespaceAccess>(`/api/crane/environments/${env}/namespaces/${encodeURIComponent(ns)}/access`, access)
};

export const projects = {
	list: (o?: RequestOptions) => http.get<Project[]>('/api/crane/projects', o),
	get: (id: number) => http.get<Project>(`/api/crane/projects/${id}`),
	create: (p: ProjectInput) => http.post<Project>('/api/crane/projects', p),
	update: (id: number, p: ProjectInput) => http.put<Project>(`/api/crane/projects/${id}`, p),
	remove: (id: number) => http.delete<unknown>(`/api/crane/projects/${id}`)
};

export type NodeAction = 'cordon' | 'uncordon' | 'drain';

export const nodes = {
	action: (env: number, node: string, action: NodeAction) =>
		http.post<DrainReport>(`/api/crane/environments/${env}/nodes/${encodeURIComponent(node)}/${action}`, undefined, { timeout: action === 'drain' ? 180_000 : 30_000 })
};

export interface StackUpdate {
	StackFileContent: string;
	Env: StackEnvVar[];
	Prune: boolean;
	PullImage: boolean;
	/** Stacks not deployed from git: a UUID sets the webhook, `''` removes it, absent keeps it. */
	Webhook?: string;
}

export const stacks = {
	list: (options?: RequestOptions) => http.get<Stack[]>('/api/stacks', options),
	get: (id: number, options?: RequestOptions) => http.get<Stack>(`/api/stacks/${id}`, options),
	file: (id: number) => http.get<{ StackFileContent: string }>(`/api/stacks/${id}/file`),
	createCompose: (env: number, Name: string, StackFileContent: string, Env: StackEnvVar[]) =>
		http.post<Stack>('/api/stacks/create/standalone/string', { Name, StackFileContent, Env }, { query: { endpointId: env }, timeout: 60_000 }),
	createSwarm: (env: number, Name: string, SwarmID: string, StackFileContent: string, Env: StackEnvVar[]) =>
		http.post<Stack>('/api/stacks/create/swarm/string', { Name, SwarmID, StackFileContent, Env }, { query: { endpointId: env }, timeout: 120_000 }),
	/** Multipart upload of a compose file (`Name`, `Env` as JSON, `file`; `SwarmID` for Swarm stacks). */
	createFromFile: (env: number, kind: 'standalone' | 'swarm', Name: string, Env: StackEnvVar[], file: Blob, SwarmID?: string) => {
		const body = new FormData();
		body.set('Name', Name);
		if (SwarmID) body.set('SwarmID', SwarmID);
		body.set('Env', JSON.stringify(Env));
		body.set('file', file);
		return request<Stack>('POST', `/api/stacks/create/${kind}/file`, { body, query: { endpointId: env }, timeout: 120_000 });
	},
	createKube: (env: number, StackName: string, Namespace: string, StackFileContent: string) =>
		http.post<Stack>('/api/stacks/create/kubernetes/string', { StackName, Namespace, StackFileContent }, { query: { endpointId: env }, timeout: 120_000 }),
	update: (id: number, env: number, body: StackUpdate) => http.put<Stack>(`/api/stacks/${id}`, body, { query: { endpointId: env }, timeout: 120_000 }),
	start: (id: number, env: number) => http.post<Stack>(`/api/stacks/${id}/start`, undefined, { query: { endpointId: env }, timeout: 120_000 }),
	stop: (id: number, env: number) => http.post<Stack>(`/api/stacks/${id}/stop`, undefined, { query: { endpointId: env }, timeout: 120_000 }),
	remove: (id: number, env: number) => http.delete(`/api/stacks/${id}`, { query: { endpointId: env }, timeout: 120_000 }),
	/** Clones the repository and deploys (compose: in the background; Kubernetes: applied before returning). */
	createRepository: (env: number, kind: 'compose' | 'swarm' | 'kubernetes', body: StackCreateRepository) =>
		http.post<Stack>(`/api/stacks/create/${kind === 'compose' ? 'standalone' : kind}/repository`, body, { query: { endpointId: env }, timeout: 330_000 }),
	/** Pulls the repository and redeploys, optionally with a new reference and variables. */
	gitRedeploy: (id: number, env: number, body: StackGitUpdate) => http.put<Stack>(`/api/stacks/${id}/git/redeploy`, body, { query: { endpointId: env }, timeout: 330_000 }),
	/** Changes git settings (reference, credentials, auto-update) without redeploying. */
	gitUpdate: (id: number, env: number, body: StackGitUpdate) => http.post<Stack>(`/api/stacks/${id}/git`, body, { query: { endpointId: env } })
};

export const registries = {
	list: (options?: RequestOptions) => http.get<Registry[]>('/api/registries', options),
	get: (id: number) => http.get<Registry>(`/api/registries/${id}`),
	create: (body: RegistryPayload) => http.post<Registry>('/api/registries', body),
	update: (id: number, body: Partial<RegistryPayload>) => http.put<Registry>(`/api/registries/${id}`, body),
	remove: (id: number) => http.delete(`/api/registries/${id}`),
	/** Browsing (administrators). */
	catalog: (id: number, last?: string) =>
		http.get<RegistryCatalog>(`/api/crane/registries/${id}/catalog`, { query: last ? { n: 100, last } : { n: 100 }, quiet: true }),
	tags: (id: number, repository: string) => http.get<RegistryTags>(`/api/crane/registries/${id}/tags`, { query: { repository }, quiet: true }),
	manifest: (id: number, repository: string, reference: string) =>
		http.get<RegistryManifest>(`/api/crane/registries/${id}/manifest`, { query: { repository, reference }, quiet: true }),
	deleteManifest: (id: number, repository: string, reference: string) =>
		http.delete(`/api/crane/registries/${id}/manifest`, { query: { repository, reference } })
};

export const roleBindings = {
	list: () => http.get<RoleBinding[]>('/api/crane/role-bindings'),
	put: (binding: RoleBinding) => http.post<RoleBinding>('/api/crane/role-bindings', binding),
	remove: (id: number) => http.delete(`/api/crane/role-bindings/${id}`)
};

export const environments = {
	list: (options?: RequestOptions) => http.get<Environment[]>('/api/crane/environments', options),
	create: (env: EnvironmentCreate) => http.post<Environment>('/api/crane/environments', env),
	remove: (id: number) => http.delete(`/api/crane/environments/${id}`),
	endpoints: (options?: RequestOptions) => http.get<Endpoint[]>('/api/endpoints', options),
	update: (id: number, update: EndpointUpdate) => http.put<Endpoint>(`/api/endpoints/${id}`, update),
	snapshot: (id: number) => http.post<null>(`/api/endpoints/${id}/snapshot`, undefined, { timeout: 30_000 }),
	/** Edge environments (administrators): rotates the edge ID, so the current agent is refused. */
	disassociate: (id: number) => http.put<null>(`/api/endpoints/${id}/association`, undefined)
};

/** Who may use the MCP management tools (ADR 0014): off unless granted. */
export const mcpGrants = {
	list: () => http.get<McpWriteGrants>('/api/crane/mcp/write-grants'),
	set: (kind: McpGrantKind, id: number, enabled: boolean) => http.put<null>(`/api/crane/mcp/write-grants/${kind}/${id}`, { enabled }),
	access: (userId?: number) => http.get<McpWriteAccess>(`/api/crane/mcp/write-access${userId ? `?user_id=${userId}` : ''}`)
};

/** LDAP sign-in (settings themselves go through `instanceSettings`). */
export const ldap = {
	/** Binds with the reader account of `settings` merged over the stored ones (204 on success). */
	check: (settings: Partial<LdapSettingsInput>) => http.post<null>('/api/ldap/check', { LDAPSettings: settings }, quiet)
};

export const instanceSettings = {
	get: () => http.get<InstanceSettings>('/api/settings'),
	update: (patch: Partial<Omit<InstanceSettings, 'LDAPSettings'>> & { LDAPSettings?: Partial<LdapSettingsInput> }) =>
		http.put<InstanceSettings>('/api/settings', patch)
};

export const resourceControls = {
	create: (body: ResourceControlCreate) => http.post<ResourceControl>('/api/resource_controls', body),
	update: (id: number, body: ResourceControlUpdate) => http.put<ResourceControl>(`/api/resource_controls/${id}`, body)
};

export const backup = {
	/** Streams the archive (binary); the caller reads the body and the file name. */
	download: (password: string) => send('POST', '/api/backup', { json: { password }, headers: { Accept: '*/*' }, timeout: 300_000 }),
	/** Fresh instances only: stages the backup; the server restarts on success. */
	restore: (file: File, password: string, setupToken: string) => {
		const form = new FormData();
		form.append('file', file);
		form.append('password', password);
		return send('POST', '/api/restore', { body: form, headers: { 'X-Setup-Token': setupToken }, timeout: 300_000, quiet: true });
	},
	/** S3 backups (administrators). */
	s3: {
		settings: () => http.get<S3BackupSettings>('/api/backup/s3/settings'),
		update: (body: S3BackupSettingsUpdate) => http.put<S3BackupSettings>('/api/backup/s3/settings', body),
		status: () => http.get<S3BackupStatus>('/api/backup/s3/status', quiet),
		execute: () => http.post<S3BackupStatus>('/api/backup/s3/execute', {}, { timeout: 3_600_000 }),
		list: () => http.get<S3Archive[]>('/api/backup/s3/backups', quiet),
		/** Replaces all data with the archive; the server restarts on success. */
		restore: (key: string, password: string) => http.post<null>('/api/backup/s3/restore', { key, password }, { timeout: 3_600_000 }),
		/** First run (no administrator): restore from S3 with explicit connection details. */
		restoreFresh: (body: S3FreshRestore, setupToken: string) =>
			http.post<null>('/api/backup/s3/restore', body, { headers: { 'X-Setup-Token': setupToken }, timeout: 3_600_000, quiet: true })
	},
	/** Unauthenticated liveness probe used while the server restarts. */
	status: (options?: RequestOptions) => http.get<Status>('/api/system/status', { quiet: true, timeout: 3000, ...options })
};
