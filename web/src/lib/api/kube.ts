// Kubernetes API through the server's transparent proxy: `/api/endpoints/{env}/kubernetes/<api path>`.
import { http, send, type RequestOptions } from './client';

export interface ObjectMeta {
	name: string;
	namespace?: string;
	uid: string;
	creationTimestamp?: string;
	labels?: Record<string, string>;
	annotations?: Record<string, string>;
	ownerReferences?: OwnerReference[];
}

export interface OwnerReference {
	kind: string;
	name: string;
	apiVersion?: string;
	uid?: string;
	controller?: boolean;
	blockOwnerDeletion?: boolean;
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

/** Pod selector and template labels shared by the workload kinds. */
interface WorkloadSpec {
	selector?: { matchLabels?: Record<string, string> };
	template?: { metadata?: { labels?: Record<string, string> }; spec?: { containers?: { name: string; image: string }[] } };
}

export interface Deployment {
	metadata: ObjectMeta;
	spec?: { replicas?: number } & WorkloadSpec;
	status?: { replicas?: number; readyReplicas?: number; updatedReplicas?: number; availableReplicas?: number };
}

export interface StatefulSet {
	metadata: ObjectMeta;
	spec?: { replicas?: number } & WorkloadSpec;
	status?: { replicas?: number; readyReplicas?: number; updatedReplicas?: number };
}

export interface DaemonSet {
	metadata: ObjectMeta;
	spec?: WorkloadSpec;
	status?: { desiredNumberScheduled?: number; numberReady?: number };
}

export interface CronJob {
	metadata: ObjectMeta;
	spec?: {
		schedule?: string;
		suspend?: boolean;
		timeZone?: string;
		jobTemplate?: { metadata?: { labels?: Record<string, string>; annotations?: Record<string, string> }; spec?: Record<string, unknown> };
	};
	status?: { lastScheduleTime?: string; lastSuccessfulTime?: string; active?: { name?: string }[] };
}

export interface Job {
	apiVersion?: string;
	kind?: string;
	metadata: ObjectMeta;
	spec?: Record<string, unknown> & { completions?: number; parallelism?: number; suspend?: boolean; template?: WorkloadSpec['template'] };
	status?: {
		active?: number;
		succeeded?: number;
		failed?: number;
		startTime?: string;
		completionTime?: string;
		conditions?: { type: string; status: string; reason?: string; message?: string; lastTransitionTime?: string }[];
	};
}

export interface Service {
	metadata: ObjectMeta;
	spec?: {
		selector?: Record<string, string>; type?: string; clusterIP?: string; ports?: { name?: string; port: number; targetPort?: number | string; nodePort?: number; protocol?: string }[] };
}

export interface Node {
	metadata: ObjectMeta;
	spec?: { unschedulable?: boolean; taints?: { key: string; value?: string; effect: string }[]; podCIDR?: string };
	status?: {
		conditions?: { type: string; status: string; reason?: string; message?: string; lastTransitionTime?: string }[];
		allocatable?: Record<string, string>;
		nodeInfo?: { kubeletVersion?: string; osImage?: string; containerRuntimeVersion?: string; kernelVersion?: string; architecture?: string };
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

export interface Ingress {
	metadata: ObjectMeta;
	spec?: {
		ingressClassName?: string;
		tls?: { hosts?: string[] }[];
		rules?: { host?: string; http?: { paths?: { path?: string; backend?: { service?: { name: string; port?: { number?: number; name?: string } } } }[] } }[];
	};
	status?: { loadBalancer?: { ingress?: { ip?: string; hostname?: string }[] } };
}

export interface ConfigMap {
	metadata: ObjectMeta;
	data?: Record<string, string>;
	binaryData?: Record<string, string>;
}

export interface Secret {
	metadata: ObjectMeta;
	type?: string;
	data?: Record<string, string>;
}

export interface PersistentVolumeClaim {
	metadata: ObjectMeta;
	spec?: { storageClassName?: string; accessModes?: string[]; resources?: { requests?: { storage?: string } }; volumeName?: string };
	status?: { phase?: string; capacity?: { storage?: string } };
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
		statefulSets: (ns?: string, o?: RequestOptions) => list<StatefulSet>(nsPath('/apis/apps/v1', 'statefulsets', ns), o),
		daemonSets: (ns?: string, o?: RequestOptions) => list<DaemonSet>(nsPath('/apis/apps/v1', 'daemonsets', ns), o),
		cronJobs: (ns?: string, o?: RequestOptions) => list<CronJob>(nsPath('/apis/batch/v1', 'cronjobs', ns), o),
		jobs: (ns?: string, o?: RequestOptions) => list<Job>(nsPath('/apis/batch/v1', 'jobs', ns), o),
		/** Pods of one namespace matching a label selector (`a=b,c=d`). */
		podsMatching: (ns: string, labelSelector: string, o?: RequestOptions) =>
			http.get<KubeList<Pod>>(`${base}${nsPath('/api/v1', 'pods', ns)}`, { timeout: 15_000, ...o, query: { labelSelector } }),
		services: (ns?: string, o?: RequestOptions) => list<Service>(nsPath('/api/v1', 'services', ns), o),
		nodes: (o?: RequestOptions) => list<Node>('/api/v1/nodes', o),
		events: (ns?: string, o?: RequestOptions) => list<KubeEvent>(nsPath('/api/v1', 'events', ns), o),
		ingresses: (ns?: string, o?: RequestOptions) => list<Ingress>(nsPath('/apis/networking.k8s.io/v1', 'ingresses', ns), o),
		configMaps: (ns?: string, o?: RequestOptions) => list<ConfigMap>(nsPath('/api/v1', 'configmaps', ns), o),
		secrets: (ns?: string, o?: RequestOptions) => list<Secret>(nsPath('/api/v1', 'secrets', ns), o),
		pvcs: (ns?: string, o?: RequestOptions) => list<PersistentVolumeClaim>(nsPath('/api/v1', 'persistentvolumeclaims', ns), o),
		podsOnNode: (node: string, o?: RequestOptions) => http.get<KubeList<Pod>>(`${base}/api/v1/pods`, { timeout: 15_000, ...o, query: { fieldSelector: `spec.nodeName=${node}` } }),
		/** Any object by API path (e.g. `/api/v1/namespaces/x/pods/y`). */
		get: <T = unknown>(path: string, o?: RequestOptions) => http.get<T>(`${base}${path}`, { timeout: 15_000, ...o }),
		deletePod: (ns: string, name: string) => http.delete<unknown>(`${base}/api/v1/namespaces/${encodeURIComponent(ns)}/pods/${encodeURIComponent(name)}`),
		scale: (ns: string, name: string, replicas: number, kind: 'deployments' | 'statefulsets' = 'deployments') =>
			http.patch<unknown>(
				`${base}/apis/apps/v1/namespaces/${encodeURIComponent(ns)}/${kind}/${encodeURIComponent(name)}/scale`,
				{ spec: { replicas } },
				{ headers: { 'Content-Type': 'application/merge-patch+json' } }
			),
		/** Rolling restart, as `kubectl rollout restart` does: stamps the pod template. */
		restart: (kind: 'deployments' | 'statefulsets' | 'daemonsets', ns: string, name: string) =>
			http.patch<unknown>(
				`${base}/apis/apps/v1/namespaces/${encodeURIComponent(ns)}/${kind}/${encodeURIComponent(name)}`,
				{ spec: { template: { metadata: { annotations: { 'kubectl.kubernetes.io/restartedAt': new Date().toISOString() } } } } },
				{ headers: { 'Content-Type': 'application/merge-patch+json' } }
			),
		suspendCronJob: (ns: string, name: string, suspend: boolean) =>
			http.patch<CronJob>(
				`${base}/apis/batch/v1/namespaces/${encodeURIComponent(ns)}/cronjobs/${encodeURIComponent(name)}`,
				{ spec: { suspend } },
				{ headers: { 'Content-Type': 'application/merge-patch+json' } }
			),
		createJob: (ns: string, job: unknown) => http.post<Job>(`${base}/apis/batch/v1/namespaces/${encodeURIComponent(ns)}/jobs`, job),
		/** Deletes a Job and, in the background, its pods (the API default would orphan them). */
		deleteJob: (ns: string, name: string) =>
			http.delete<unknown>(`${base}/apis/batch/v1/namespaces/${encodeURIComponent(ns)}/jobs/${encodeURIComponent(name)}`, {
				query: { propagationPolicy: 'Background' }
			}),
		podLogs: (ns: string, name: string, options: { container?: string; tailLines?: number; signal?: AbortSignal } = {}) =>
			send('GET', `${base}/api/v1/namespaces/${encodeURIComponent(ns)}/pods/${encodeURIComponent(name)}/log`, {
				signal: options.signal,
				timeout: 15_000,
				headers: { Accept: '*/*' },
				query: { follow: 'true', tailLines: options.tailLines ?? 1000, container: options.container }
			})
	};
}

/** API path of an object, for the YAML view. */
export type ObjectKind =
	| 'pods'
	| 'deployments'
	| 'statefulsets'
	| 'cronjobs'
	| 'jobs'
	| 'services'
	| 'ingresses'
	| 'configmaps'
	| 'secrets'
	| 'persistentvolumeclaims'
	| 'nodes'
	| 'namespaces';

const GROUP: Partial<Record<ObjectKind, string>> = {
	deployments: '/apis/apps/v1',
	statefulsets: '/apis/apps/v1',
	cronjobs: '/apis/batch/v1',
	jobs: '/apis/batch/v1',
	ingresses: '/apis/networking.k8s.io/v1'
};

export function objectPath(kind: ObjectKind, meta: Pick<ObjectMeta, 'name' | 'namespace'>): string {
	const group = GROUP[kind] ?? '/api/v1';
	const ns = meta.namespace && kind !== 'nodes' && kind !== 'namespaces' ? `/namespaces/${encodeURIComponent(meta.namespace)}` : '';
	return `${group}${ns}/${kind}/${encodeURIComponent(meta.name)}`;
}

/** Websocket URL of the pod exec bridge. `command` is one program name (no arguments). */
export function podSocketUrl(
	env: number,
	ns: string,
	pod: string,
	container: string,
	command = 'sh',
	loc: Pick<Location, 'protocol' | 'host'> = location
): string {
	const proto = loc.protocol === 'https:' ? 'wss:' : 'ws:';
	const q = new URLSearchParams({ endpointId: String(env), namespace: ns, podName: pod, containerName: container, command });
	return `${proto}//${loc.host}/api/websocket/pod?${q}`;
}

/** Websocket URL of the kubectl shell (a per-user pod started by the server). */
export function kubectlShellUrl(env: number, loc: Pick<Location, 'protocol' | 'host'> = location): string {
	const proto = loc.protocol === 'https:' ? 'wss:' : 'ws:';
	return `${proto}//${loc.host}/api/websocket/kubernetes-shell?endpointId=${encodeURIComponent(String(env))}`;
}

/** Commands the pod bridge accepts: one program name made of alphanumerics and `/._-`. */
export function validPodCommand(command: string): boolean {
	return /^[A-Za-z0-9/._-]+$/.test(command);
}

/** Decodes a Secret value (base64) to text; binary content is reported as such. */
export function decodeSecretValue(b64: string): { text: string; binary: boolean } {
	let bytes: Uint8Array;
	try {
		bytes = Uint8Array.from(atob(b64), (c) => c.charCodeAt(0));
	} catch {
		return { text: '(not valid base64)', binary: true };
	}
	try {
		return { text: new TextDecoder('utf-8', { fatal: true }).decode(bytes), binary: false };
	} catch {
		return { text: `(${bytes.length} bytes of binary data)`, binary: true };
	}
}

/** Removes noise from an object before showing it as YAML; masks Secret data unless `reveal`. */
export function presentable(obj: unknown, reveal = false): unknown {
	if (!obj || typeof obj !== 'object') return obj;
	const copy = structuredClone(obj) as { kind?: string; metadata?: { managedFields?: unknown }; data?: Record<string, string>; stringData?: Record<string, string> };
	if (copy.metadata) delete copy.metadata.managedFields;
	if (copy.kind === 'Secret' && !reveal) {
		for (const field of ['data', 'stringData'] as const) {
			const d = copy[field];
			if (d) for (const k of Object.keys(d)) d[k] = '••••••';
		}
	}
	return copy;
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

/** UI link to the read-only YAML view of an object. */
export function yamlHref(kind: Parameters<typeof objectPath>[0], meta: Pick<ObjectMeta, 'name' | 'namespace'>): string {
	return `/kubernetes/yaml?path=${encodeURIComponent(objectPath(kind, meta))}`;
}
