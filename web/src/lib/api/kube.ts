// Kubernetes API through the server's transparent proxy: `/api/endpoints/{env}/kubernetes/<api path>`.
import { http, send, type RequestOptions } from './client';

export interface ObjectMeta {
	name: string;
	namespace?: string;
	uid: string;
	creationTimestamp?: string;
	labels?: Record<string, string>;
	ownerReferences?: { kind: string; name: string }[];
}

export interface KubeList<T> {
	items: T[];
}

export interface Namespace {
	metadata: ObjectMeta;
	status?: { phase?: string };
}

export interface Pod {
	metadata: ObjectMeta;
	spec?: { nodeName?: string; containers: { name: string; image: string }[] };
	status?: {
		phase?: string;
		podIP?: string;
		reason?: string;
		containerStatuses?: { name: string; ready: boolean; restartCount: number; state?: Record<string, { reason?: string } | undefined> }[];
	};
}

export interface Deployment {
	metadata: ObjectMeta;
	spec?: { replicas?: number };
	status?: { replicas?: number; readyReplicas?: number; updatedReplicas?: number; availableReplicas?: number };
}

export interface Service {
	metadata: ObjectMeta;
	spec?: { type?: string; clusterIP?: string; ports?: { name?: string; port: number; targetPort?: number | string; nodePort?: number; protocol?: string }[] };
}

export interface Node {
	metadata: ObjectMeta;
	status?: {
		conditions?: { type: string; status: string }[];
		nodeInfo?: { kubeletVersion?: string; osImage?: string; containerRuntimeVersion?: string };
		addresses?: { type: string; address: string }[];
		capacity?: Record<string, string>;
	};
}

export interface KubeEvent {
	metadata: ObjectMeta;
	type?: string;
	reason?: string;
	message?: string;
	count?: number;
	lastTimestamp?: string | null;
	eventTime?: string | null;
	involvedObject?: { kind?: string; name?: string; namespace?: string };
}

export const kubeBase = (env: number) => `/api/endpoints/${env}/kubernetes`;

/** Path of a namespaced collection, or the cluster-wide one when `ns` is empty. */
export function nsPath(group: string, resource: string, ns?: string): string {
	return ns ? `${group}/namespaces/${encodeURIComponent(ns)}/${resource}` : `${group}/${resource}`;
}

export function kube(env: number) {
	const base = kubeBase(env);
	const list = <T>(path: string, options?: RequestOptions) => http.get<KubeList<T>>(`${base}${path}`, { timeout: 15_000, ...options });
	return {
		base,
		namespaces: (o?: RequestOptions) => list<Namespace>('/api/v1/namespaces', o),
		pods: (ns?: string, o?: RequestOptions) => list<Pod>(nsPath('/api/v1', 'pods', ns), o),
		deployments: (ns?: string, o?: RequestOptions) => list<Deployment>(nsPath('/apis/apps/v1', 'deployments', ns), o),
		services: (ns?: string, o?: RequestOptions) => list<Service>(nsPath('/api/v1', 'services', ns), o),
		nodes: (o?: RequestOptions) => list<Node>('/api/v1/nodes', o),
		events: (ns?: string, o?: RequestOptions) => list<KubeEvent>(nsPath('/api/v1', 'events', ns), o),
		deletePod: (ns: string, name: string) => http.delete<unknown>(`${base}/api/v1/namespaces/${encodeURIComponent(ns)}/pods/${encodeURIComponent(name)}`),
		scale: (ns: string, name: string, replicas: number) =>
			http.patch<unknown>(
				`${base}/apis/apps/v1/namespaces/${encodeURIComponent(ns)}/deployments/${encodeURIComponent(name)}/scale`,
				{ spec: { replicas } },
				{ headers: { 'Content-Type': 'application/merge-patch+json' } }
			),
		podLogs: (ns: string, name: string, options: { container?: string; tailLines?: number; signal?: AbortSignal } = {}) =>
			send('GET', `${base}/api/v1/namespaces/${encodeURIComponent(ns)}/pods/${encodeURIComponent(name)}/log`, {
				signal: options.signal,
				timeout: 15_000,
				headers: { Accept: '*/*' },
				query: { follow: 'true', tailLines: options.tailLines ?? 1000, container: options.container }
			})
	};
}

/** Pod status as `kubectl get pods` shows it (waiting/terminated reasons first). */
export function podStatus(pod: Pod): string {
	for (const c of pod.status?.containerStatuses ?? []) {
		const waiting = c.state?.waiting?.reason;
		if (waiting) return waiting;
		const terminated = c.state?.terminated?.reason;
		if (terminated && !c.ready && pod.status?.phase !== 'Succeeded') return terminated;
	}
	return pod.status?.reason ?? pod.status?.phase ?? 'Unknown';
}

export function podRestarts(pod: Pod): number {
	return (pod.status?.containerStatuses ?? []).reduce((n, c) => n + c.restartCount, 0);
}

export function podReady(pod: Pod): string {
	const statuses = pod.status?.containerStatuses ?? [];
	return `${statuses.filter((c) => c.ready).length}/${pod.spec?.containers.length ?? statuses.length}`;
}

export function nodeReady(node: Node): boolean {
	return node.status?.conditions?.some((c) => c.type === 'Ready' && c.status === 'True') ?? false;
}

export { age } from '#lib/format.ts';
