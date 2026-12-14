// Session, users, environments and access control endpoints.
import { http, request, type RequestOptions } from './client';
import type {
	ApiKey,
	ApiKeyCreated,
	AuthProvider,
	Endpoint,
	Environment,
	EnvironmentCreate,
	RoleBinding,
	SsoIdentity,
	SsoProvider,
	User,
	UserRole
} from './types';

const quiet: RequestOptions = { quiet: true };

export const auth = {
	login: (Username: string, Password: string) => http.post<{ jwt: string }>('/api/auth', { Username, Password }, quiet),
	logout: () => http.post<null>('/api/auth/logout', undefined, quiet),
	me: (options?: RequestOptions) => http.get<User>('/api/users/me', { ...quiet, ...options }),
	providers: () => http.get<{ providers: AuthProvider[] }>('/api/crane/auth/providers', quiet),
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
	remove: (id: number) => http.delete(`/api/crane/sso/identities/${id}`)
};

export const teams = {
	create: (name: string, members: number[]) => http.post<{ id: number }>('/api/crane/teams', { name, members })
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
	snapshot: (id: number) => http.post<null>(`/api/endpoints/${id}/snapshot`, undefined, { timeout: 30_000 })
};
