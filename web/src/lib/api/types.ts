// Hand-written until the server publishes its OpenAPI document; then these are
// generated with openapi-typescript (ADR 0003).

/** `GET /api/status` (compatible API, PascalCase). */
export interface Status {
	Version: string;
	InstanceID: string;
}

/** `GET /api/crane/system/info` (native API). */
export interface SystemInfo {
	name: string;
	version: string;
	compat_version: string;
	instance_id: string;
	uptime_secs: number;
}

// ---------------------------------------------------------------------------
// Session and users (compatible API, PascalCase).

/** 1 administrator, 2 standard user. */
export type UserRole = 1 | 2;

export interface User {
	Id: number;
	Username: string;
	Role: UserRole;
}

export interface AuthProvider {
	id: 'github' | 'google' | string;
	login_url: string;
}

export interface ApiKey {
	id: number;
	description: string;
	prefix: string;
	dateCreated: number;
	lastUsed: number;
}

export interface ApiKeyCreated {
	rawAPIKey: string;
	apiKey: ApiKey;
}

export type SsoProvider = 'github' | 'google';

export interface SsoIdentity {
	id: number;
	email: string;
	provider: SsoProvider | null;
	user_id: number;
	pinned: boolean;
}

export type BindingRole = 'environment_administrator' | 'operator' | 'helpdesk' | 'standard_user' | 'read_only_user';

export interface RoleBinding {
	id?: number;
	subject: { kind: 'user' | 'team'; id: number };
	scope: { kind: 'environment' | 'environment_group'; id: number };
	role: BindingRole;
}

// ---------------------------------------------------------------------------
// Environments.

export type EnvironmentKind = 'docker' | 'kubernetes_local' | 'kubernetes_kubeconfig' | (string & {});

/** `GET /api/crane/environments` (native). */
export interface Environment {
	id: number;
	name: string;
	kind: EnvironmentKind;
	url: string;
	public_url?: string | null;
	group_id?: number | null;
	tag_ids: number[];
}

export interface EnvironmentCreate {
	name: string;
	kind: EnvironmentKind;
	url: string;
	kubeconfig?: string;
}

export interface EndpointSnapshot {
	DockerVersion?: string;
	RunningContainerCount?: number;
	StoppedContainerCount?: number;
	HealthyContainerCount?: number;
	UnhealthyContainerCount?: number;
	ImageCount?: number;
	VolumeCount?: number;
	TotalCPU?: number;
	TotalMemory?: number;
	KubernetesVersion?: string;
	NodeCount?: number;
	Time?: number;
}

/** `GET /api/endpoints` (compatible): status and snapshots. */
export interface Endpoint {
	Id: number;
	Name: string;
	Type: number;
	URL: string;
	/** 1 up, 2 down. */
	Status: number;
	Snapshots?: EndpointSnapshot[] | null;
	Kubernetes?: { Snapshots?: EndpointSnapshot[] | null } | null;
}
