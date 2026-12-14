// Docker Swarm through the Engine proxy (`/api/endpoints/{env}/docker/...`) plus the
// compatible service webhook and force-update endpoints.
import { http, send, type RequestOptions } from './client';
import { dockerBase } from './docker';

/** The parts of `GET /info` that describe Swarm membership. */
export interface SwarmInfoPart {
	Swarm?: {
		NodeID?: string;
		NodeAddr?: string;
		/** `inactive`, `pending`, `active`, `error`, `locked`. */
		LocalNodeState?: string;
		ControlAvailable?: boolean;
		Managers?: number;
		Nodes?: number;
		Cluster?: { ID?: string } | null;
	} | null;
	ServerVersion?: string;
	Name?: string;
}

/** `GET /swarm` (join tokens are never displayed). */
export interface SwarmInspect {
	ID: string;
	Version: { Index: number };
	CreatedAt: string;
	UpdatedAt: string;
	Spec: {
		Name?: string;
		Labels?: Record<string, string> | null;
		Orchestration?: { TaskHistoryRetentionLimit?: number } | null;
		Raft?: { SnapshotInterval?: number; KeepOldSnapshots?: number; LogEntriesForSlowFollowers?: number; ElectionTick?: number; HeartbeatTick?: number } | null;
		Dispatcher?: { HeartbeatPeriod?: number } | null;
		CAConfig?: { NodeCertExpiry?: number } | null;
		EncryptionConfig?: { AutoLockManagers?: boolean } | null;
	};
	DefaultAddrPool?: string[] | null;
	SubnetSize?: number;
	DataPathPort?: number;
	RootRotationInProgress?: boolean;
}

export type NodeRole = 'worker' | 'manager';
export type NodeAvailability = 'active' | 'pause' | 'drain';

export interface NodeSpec {
	Name?: string;
	Labels?: Record<string, string> | null;
	Role: NodeRole;
	Availability: NodeAvailability;
}

export interface SwarmNode {
	ID: string;
	Version: { Index: number };
	CreatedAt: string;
	UpdatedAt: string;
	Spec: NodeSpec;
	Description?: {
		Hostname?: string;
		Platform?: { Architecture?: string; OS?: string };
		Resources?: { NanoCPUs?: number; MemoryBytes?: number };
		Engine?: { EngineVersion?: string; Labels?: Record<string, string> | null; Plugins?: { Type: string; Name: string }[] | null };
	};
	/** `unknown`, `down`, `ready`, `disconnected`. */
	Status: { State: string; Message?: string; Addr?: string };
	ManagerStatus?: { Leader?: boolean; Reachability?: string; Addr?: string } | null;
}

export interface Mount {
	Type: 'volume' | 'bind' | 'tmpfs' | 'npipe' | 'cluster';
	Source?: string;
	Target: string;
	ReadOnly?: boolean;
}

export interface PortConfig {
	Name?: string;
	Protocol?: 'tcp' | 'udp' | 'sctp';
	TargetPort: number;
	PublishedPort?: number;
	/** `ingress` (routing mesh) or `host`. */
	PublishMode?: 'ingress' | 'host';
}

export interface ContainerSpec {
	Image: string;
	Labels?: Record<string, string> | null;
	Command?: string[] | null;
	Args?: string[] | null;
	Hostname?: string;
	Env?: string[] | null;
	Dir?: string;
	User?: string;
	TTY?: boolean;
	OpenStdin?: boolean;
	Mounts?: Mount[] | null;
	Secrets?: unknown[] | null;
	Configs?: unknown[] | null;
	[key: string]: unknown;
}

export interface RestartPolicy {
	Condition?: 'none' | 'on-failure' | 'any';
	/** Nanoseconds. */
	Delay?: number;
	MaxAttempts?: number;
	/** Nanoseconds. */
	Window?: number;
}

export interface UpdateConfig {
	Parallelism?: number;
	/** Nanoseconds. */
	Delay?: number;
	FailureAction?: 'continue' | 'pause' | 'rollback';
	/** Nanoseconds. */
	Monitor?: number;
	MaxFailureRatio?: number;
	Order?: 'stop-first' | 'start-first';
}

export interface ResourceSpec {
	NanoCPUs?: number;
	MemoryBytes?: number;
}

export interface TaskTemplate {
	ContainerSpec: ContainerSpec;
	Resources?: { Limits?: ResourceSpec | null; Reservations?: ResourceSpec | null } | null;
	RestartPolicy?: RestartPolicy | null;
	Placement?: { Constraints?: string[] | null; Preferences?: unknown[] | null; MaxReplicas?: number; Platforms?: unknown[] | null } | null;
	Networks?: { Target: string; Aliases?: string[] | null }[] | null;
	LogDriver?: { Name: string; Options?: Record<string, string> | null } | null;
	ForceUpdate?: number;
	Runtime?: string;
	[key: string]: unknown;
}

export interface ServiceSpec {
	Name: string;
	Labels?: Record<string, string> | null;
	TaskTemplate: TaskTemplate;
	Mode: { Replicated?: { Replicas?: number }; Global?: Record<string, never>; ReplicatedJob?: { MaxConcurrent?: number; TotalCompletions?: number }; GlobalJob?: Record<string, never> };
	UpdateConfig?: UpdateConfig | null;
	RollbackConfig?: UpdateConfig | null;
	Networks?: { Target: string; Aliases?: string[] | null }[] | null;
	EndpointSpec?: { Mode?: 'vip' | 'dnsrr'; Ports?: PortConfig[] | null } | null;
	[key: string]: unknown;
}

export interface Service {
	ID: string;
	Version: { Index: number };
	CreatedAt: string;
	UpdatedAt: string;
	Spec: ServiceSpec;
	PreviousSpec?: ServiceSpec | null;
	Endpoint?: { Spec?: ServiceSpec['EndpointSpec']; Ports?: PortConfig[] | null; VirtualIPs?: { NetworkID: string; Addr: string }[] | null };
	UpdateStatus?: { State?: string; StartedAt?: string; CompletedAt?: string; Message?: string } | null;
	/** Present with `?status=true`. */
	ServiceStatus?: { RunningTasks: number; DesiredTasks: number; CompletedTasks?: number } | null;
}

export interface Task {
	ID: string;
	Version: { Index: number };
	CreatedAt: string;
	UpdatedAt: string;
	Name?: string;
	ServiceID: string;
	Slot?: number;
	NodeID?: string;
	Spec?: { ContainerSpec?: { Image?: string } };
	Status: { Timestamp?: string; State: string; Message?: string; Err?: string; ContainerStatus?: { ContainerID?: string; ExitCode?: number } };
	DesiredState: string;
}

/** Configs and secrets share this shape (secrets never carry `Data`). */
export interface SwarmObject {
	ID: string;
	Version: { Index: number };
	CreatedAt: string;
	UpdatedAt: string;
	Spec: { Name: string; Labels?: Record<string, string> | null; Data?: string; Driver?: unknown; Templating?: unknown };
}

export type SwarmObjectKind = 'configs' | 'secrets';

/** A service webhook of the compatible API. */
export interface ServiceWebhook {
	Id: number;
	Token: string;
	ResourceId: string;
	EndpointId: number;
	RegistryId: number;
	Type: number;
}

const enc = encodeURIComponent;

export function swarm(env: number) {
	const base = dockerBase(env);
	return {
		info: (options?: RequestOptions) => http.get<SwarmInfoPart>(`${base}/info`, options),
		inspect: (options?: RequestOptions) => http.get<SwarmInspect>(`${base}/swarm`, options),
		nodes: (options?: RequestOptions) => http.get<SwarmNode[]>(`${base}/nodes`, options),
		node: (id: string, options?: RequestOptions) => http.get<SwarmNode>(`${base}/nodes/${enc(id)}`, options),
		updateNode: (id: string, version: number, spec: NodeSpec) => http.post<null>(`${base}/nodes/${enc(id)}/update`, spec, { query: { version } }),
		removeNode: (id: string, force = false) => http.delete(`${base}/nodes/${enc(id)}`, { query: { force: force ? 1 : undefined } }),
		services: (options?: RequestOptions) => http.get<Service[]>(`${base}/services`, { ...options, query: { status: 'true' } }),
		service: (id: string, options?: RequestOptions) => http.get<Service>(`${base}/services/${enc(id)}`, options),
		createService: (spec: ServiceSpec) => http.post<{ ID: string; Warnings?: string[] | null }>(`${base}/services/create`, spec, { timeout: 60_000 }),
		/** Full-spec update; `rollback` asks the Engine to go back to `PreviousSpec`. */
		updateService: (id: string, version: number, spec: ServiceSpec, options: { rollback?: boolean } = {}) =>
			http.post<{ Warnings?: string[] | null }>(`${base}/services/${enc(id)}/update`, spec, {
				query: { version, rollback: options.rollback ? 'previous' : undefined },
				timeout: 60_000
			}),
		removeService: (id: string) => http.delete(`${base}/services/${enc(id)}`, { timeout: 60_000 }),
		/** Raw log stream (multiplexed unless the service has a TTY). */
		logs: (id: string, options: { tail?: number; follow?: boolean; timestamps?: boolean; signal?: AbortSignal } = {}) =>
			send('GET', `${base}/services/${enc(id)}/logs`, {
				signal: options.signal,
				timeout: 15_000,
				headers: { Accept: '*/*' },
				query: { follow: options.follow === false ? 0 : 1, stdout: 1, stderr: 1, tail: options.tail ?? 1000, timestamps: options.timestamps ? 1 : 0 }
			}),
		tasks: (filters: Record<string, string[]>, options?: RequestOptions) => http.get<Task[]>(`${base}/tasks`, { ...options, query: { filters: JSON.stringify(filters) } }),
		objects: (kind: SwarmObjectKind, options?: RequestOptions) => http.get<SwarmObject[]>(`${base}/${kind}`, options),
		/** `Data` is base64 (see `toBase64`). */
		createObject: (kind: SwarmObjectKind, Name: string, Data: string, Labels: Record<string, string> = {}) =>
			http.post<{ ID: string }>(`${base}/${kind}/create`, { Name, Data, Labels }),
		removeObject: (kind: SwarmObjectKind, id: string) => http.delete(`${base}/${kind}/${enc(id)}`),
		/** Redeploys the tasks of a service (optionally pulling the image again). */
		forceUpdate: (serviceID: string, pullImage: boolean) =>
			http.put<unknown>(`/api/endpoints/${env}/forceupdateservice`, { serviceID, pullImage }, { timeout: 120_000 }),
		networks: (options?: RequestOptions) => http.get<{ Id: string; Name: string; Driver: string; Scope: string }[]>(`${base}/networks`, options),
		volumes: (options?: RequestOptions) => http.get<{ Volumes: { Name: string }[] | null }>(`${base}/volumes`, options)
	};
}

export const webhooks = {
	list: (resourceId: string, env: number, options?: RequestOptions) =>
		http.get<ServiceWebhook[]>('/api/webhooks', { ...options, query: { filters: JSON.stringify({ ResourceID: resourceId, EndpointID: env }) } }),
	create: (resourceId: string, env: number, registryId = 0) =>
		http.post<ServiceWebhook>('/api/webhooks', { ResourceID: resourceId, EndpointID: env, WebhookType: 1, RegistryID: registryId }),
	remove: (id: number) => http.delete(`/api/webhooks/${id}`)
};
