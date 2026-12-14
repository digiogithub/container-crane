// Docker Engine API through the server's transparent proxy:
// `/api/endpoints/{env}/docker/<engine path>` (unversioned paths).
import { http, send, type RequestOptions } from './client';

export const dockerBase = (env: number) => `/api/endpoints/${env}/docker`;

export interface ContainerPort {
	IP?: string;
	PrivatePort: number;
	PublicPort?: number;
	Type: string;
}

export interface ContainerSummary {
	Id: string;
	Names: string[];
	Image: string;
	ImageID: string;
	Command: string;
	Created: number;
	State: string;
	Status: string;
	Ports: ContainerPort[];
	Labels: Record<string, string>;
}

export interface ContainerInspect {
	Id: string;
	Name: string;
	Created: string;
	Path: string;
	Args: string[];
	State: { Status: string; Running: boolean; Paused: boolean; Restarting: boolean; ExitCode: number; StartedAt: string; FinishedAt: string; Health?: { Status: string } };
	Image: string;
	RestartCount: number;
	Config: { Image: string; Tty: boolean; Env?: string[] | null; Cmd?: string[] | null; Entrypoint?: string[] | null; WorkingDir?: string; User?: string; Labels?: Record<string, string> | null; Hostname?: string };
	HostConfig: { RestartPolicy?: { Name: string }; NetworkMode?: string };
	NetworkSettings: { Networks?: Record<string, { IPAddress?: string; Gateway?: string; MacAddress?: string }> | null; Ports?: Record<string, { HostIp: string; HostPort: string }[] | null> | null };
	Mounts?: { Type: string; Source: string; Destination: string; Mode: string; RW: boolean; Name?: string }[];
}

export interface ImageSummary {
	Id: string;
	RepoTags: string[] | null;
	RepoDigests: string[] | null;
	Created: number;
	Size: number;
	Containers: number;
}

export interface Volume {
	Name: string;
	Driver: string;
	Mountpoint: string;
	CreatedAt?: string;
	Scope: string;
	Labels: Record<string, string> | null;
}

export interface Network {
	Id: string;
	Name: string;
	Driver: string;
	Scope: string;
	Created: string;
	Internal: boolean;
	Attachable: boolean;
	IPAM?: { Config?: { Subnet?: string; Gateway?: string }[] | null };
	Containers?: Record<string, unknown>;
	Labels?: Record<string, string> | null;
}

export interface DockerEvent {
	Type: string;
	Action: string;
	Actor?: { ID: string; Attributes?: Record<string, string> };
	time: number;
}

/** One progress message of `POST /images/create`. */
export interface PullProgress {
	id?: string;
	status?: string;
	progress?: string;
	progressDetail?: { current?: number; total?: number };
	error?: string;
	errorDetail?: { message: string };
}

export type ContainerAction = 'start' | 'stop' | 'restart' | 'kill' | 'pause' | 'unpause';

/** Splits `name[:tag]` (registry ports kept) into `fromImage` and `tag`. */
export function parseImageRef(ref: string): { fromImage: string; tag: string } {
	const trimmed = ref.trim();
	const at = trimmed.indexOf('@');
	if (at >= 0) return { fromImage: trimmed.slice(0, at), tag: trimmed.slice(at + 1) };
	const slash = trimmed.lastIndexOf('/');
	const colon = trimmed.lastIndexOf(':');
	if (colon > slash) return { fromImage: trimmed.slice(0, colon), tag: trimmed.slice(colon + 1) || 'latest' };
	return { fromImage: trimmed, tag: 'latest' };
}

export function docker(env: number) {
	const base = dockerBase(env);
	return {
		base,
		containers: (options?: RequestOptions) => http.get<ContainerSummary[]>(`${base}/containers/json`, { ...options, query: { all: 1 } }),
		inspect: (id: string, options?: RequestOptions) => http.get<ContainerInspect>(`${base}/containers/${encodeURIComponent(id)}/json`, options),
		action: (id: string, action: ContainerAction, options?: RequestOptions) =>
			http.post<null>(`${base}/containers/${encodeURIComponent(id)}/${action}`, undefined, { timeout: 60_000, ...options }),
		remove: (id: string, force = false, volumes = false) =>
			http.delete(`${base}/containers/${encodeURIComponent(id)}`, { query: { force: force ? 1 : undefined, v: volumes ? 1 : undefined }, timeout: 60_000 }),
		/** Opens the log stream (raw response: multiplexed when the container has no TTY). */
		logs: (id: string, options: { tail?: number; follow?: boolean; timestamps?: boolean; signal?: AbortSignal } = {}) =>
			send('GET', `${base}/containers/${encodeURIComponent(id)}/logs`, {
				signal: options.signal,
				timeout: 15_000,
				headers: { Accept: '*/*' },
				query: { follow: options.follow === false ? 0 : 1, stdout: 1, stderr: 1, tail: options.tail ?? 1000, timestamps: options.timestamps ? 1 : 0 }
			}),
		createExec: (id: string, cmd: string[]) =>
			http.post<{ Id: string }>(`${base}/containers/${encodeURIComponent(id)}/exec`, {
				AttachStdin: true,
				AttachStdout: true,
				AttachStderr: true,
				Tty: true,
				Cmd: cmd
			}),
		/** `POST /containers/create`; `body` comes from `buildContainerCreate`. */
		createContainer: (name: string, body: unknown) =>
			http.post<{ Id: string; Warnings?: string[] | null }>(`${base}/containers/create`, body, { query: { name: name || undefined }, timeout: 60_000 }),
		rename: (id: string, name: string) => http.post<null>(`${base}/containers/${encodeURIComponent(id)}/rename`, undefined, { query: { name } }),
		/** Image `Config` (defaults) and metadata; quiet: a missing image is an expected answer. */
		inspectImage: (ref: string) => http.get<{ Id: string; Config?: Record<string, unknown> | null }>(`${base}/images/${encodeURIComponent(ref)}/json`, { quiet: true }),
		/** `POST /build` path for a query from `buildQuery`. */
		buildPath: (query: string) => `${base}/build?${query}`,
		images: (options?: RequestOptions) => http.get<ImageSummary[]>(`${base}/images/json`, options),
		removeImage: (id: string, force = false) => http.delete<unknown>(`${base}/images/${encodeURIComponent(id)}`, { query: { force: force ? 1 : undefined }, timeout: 60_000 }),
		volumes: (options?: RequestOptions) => http.get<{ Volumes: Volume[] | null }>(`${base}/volumes`, options),
		createVolume: (Name: string, Driver = 'local') => http.post<Volume>(`${base}/volumes/create`, { Name, Driver }),
		removeVolume: (name: string) => http.delete(`${base}/volumes/${encodeURIComponent(name)}`),
		networks: (options?: RequestOptions) => http.get<Network[]>(`${base}/networks`, options),
		createNetwork: (Name: string, Driver: string, Subnet?: string) =>
			http.post<{ Id: string }>(`${base}/networks/create`, { Name, Driver, ...(Subnet ? { IPAM: { Config: [{ Subnet }] } } : {}) }),
		removeNetwork: (id: string) => http.delete(`${base}/networks/${encodeURIComponent(id)}`),
		eventsPath: `${base}/events`,
		pullPath: (ref: string) => {
			const { fromImage, tag } = parseImageRef(ref);
			return `${base}/images/create?${new URLSearchParams({ fromImage, tag })}`;
		}
	};
}

export const DEFAULT_SHELL = ['sh', '-c', 'command -v bash >/dev/null && exec bash || exec sh'];

/** Websocket URL of the exec bridge for the current page origin. */
export function execSocketUrl(env: number, execId: string, loc: Pick<Location, 'protocol' | 'host'> = location): string {
	const proto = loc.protocol === 'https:' ? 'wss:' : 'ws:';
	return `${proto}//${loc.host}/api/websocket/exec?${new URLSearchParams({ endpointId: String(env), id: execId })}`;
}

export function containerName(c: Pick<ContainerSummary, 'Names' | 'Id'>): string {
	return c.Names?.[0]?.replace(/^\//, '') || c.Id.slice(0, 12);
}

export function formatPorts(ports: ContainerPort[] | null | undefined): string {
	if (!ports?.length) return '';
	const seen = new Set<string>();
	for (const p of ports) {
		seen.add(p.PublicPort ? `${p.PublicPort}→${p.PrivatePort}/${p.Type}` : `${p.PrivatePort}/${p.Type}`);
	}
	return [...seen].join(', ');
}
