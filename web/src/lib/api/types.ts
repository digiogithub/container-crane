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
	tls_enabled?: boolean;
}

/** PEM material for a Docker API over TLS (`tcp://` URLs). */
export interface DockerTls {
	ca_pem?: string | null;
	cert_pem?: string | null;
	key_pem?: string | null;
	skip_verify: boolean;
}

export interface EnvironmentCreate {
	name: string;
	kind: EnvironmentKind;
	url: string;
	kubeconfig?: string;
	tls?: DockerTls;
}

/** `PUT /api/endpoints/{id}` (compatible). */
export interface EndpointUpdate {
	Name?: string;
	URL?: string;
	PublicURL?: string;
	GroupID?: number;
	TagIDs?: number[];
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
	PublicURL?: string;
	GroupId?: number;
	TagIds?: number[];
	/** 1 up, 2 down. */
	Status: number;
	Snapshots?: EndpointSnapshot[] | null;
	Kubernetes?: { Snapshots?: EndpointSnapshot[] | null } | null;
}

// ---------------------------------------------------------------------------
// Stacks (compatible API).

/** 2 compose (standalone), 3 Kubernetes manifest. */
export type StackType = 1 | 2 | 3;
/** 1 active, 2 inactive, 3 deploying, 4 error. */
export type StackStatus = 1 | 2 | 3 | 4;

export interface StackEnvVar {
	name: string;
	value: string;
}

export interface Stack {
	Id: number;
	Name: string;
	Type: StackType;
	EndpointId: number;
	Status: StackStatus;
	Env: StackEnvVar[] | null;
	Namespace?: string;
	CreationDate: number;
	CreatedBy: string;
	UpdateDate: number;
	UpdatedBy: string;
}

// ---------------------------------------------------------------------------
// Teams, groups, tags (compatible API).

export interface Team {
	Id: number;
	Name: string;
}

/** Role 1 leader, 2 member. */
export interface TeamMembership {
	Id: number;
	UserID: number;
	TeamID: number;
	Role: 1 | 2;
}

export interface EndpointGroup {
	Id: number;
	Name: string;
	Description: string;
	TagIds: number[];
}

export interface Tag {
	ID: number;
	Name: string;
	Endpoints: Record<string, boolean>;
}

// ---------------------------------------------------------------------------
// Native extras.

export interface ActivityEntry {
	id: number;
	ts: number;
	username: string;
	action: string;
	target: string;
	environment_id: number | null;
	result: string;
}

export interface NamespaceAccess {
	users: number[];
	teams: number[];
}

export interface DrainReport {
	evicted: string[];
	skipped: string[];
	failed: string[];
}
