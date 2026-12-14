// Kubernetes application form: the form model, its validation, the manifests it
// generates (workload + optional Service + optional Ingress) and the reverse mapping
// that loads an existing workload into the form. Pure: no I/O.

import { kvFromRecord, kvProblems, kvRecord, type KeyValue } from './key-values.ts';

export type WorkloadKind = 'Deployment' | 'StatefulSet' | 'DaemonSet';
export type ServiceType = 'ClusterIP' | 'NodePort' | 'LoadBalancer';
export type PathType = 'Prefix' | 'Exact' | 'ImplementationSpecific';

export const WORKLOAD_KINDS: WorkloadKind[] = ['Deployment', 'StatefulSet', 'DaemonSet'];
export const SERVICE_TYPES: ServiceType[] = ['ClusterIP', 'NodePort', 'LoadBalancer'];

/** Label that ties the workload, its pods, its Service and its Ingress together. */
export const APP_LABEL = 'app.kubernetes.io/name';
/** Field manager of server-side applies (shared with the server's stack deployments). */
export const FIELD_MANAGER = 'container-crane';

export interface EnvVar {
	name: string;
	source: 'value' | 'configMap' | 'secret';
	/** Literal value (`source` = value). */
	value: string;
	/** ConfigMap or Secret name. */
	ref: string;
	/** Key in the ConfigMap or Secret. */
	key: string;
}

export interface PortSpec {
	/** Optional port name (generated from protocol and port when empty). */
	name: string;
	containerPort: number;
	/** Port the Service exposes (defaults to the container port). */
	servicePort: number | null;
	/** Fixed node port (NodePort/LoadBalancer only); empty lets the cluster pick one. */
	nodePort: number | null;
	protocol: 'TCP' | 'UDP';
}

export interface VolumeSpec {
	source: 'pvc' | 'configMap' | 'secret';
	/** PVC, ConfigMap or Secret name. */
	ref: string;
	mountPath: string;
	subPath: string;
	readOnly: boolean;
}

export interface ProbeSpec {
	type: 'none' | 'http' | 'tcp' | 'exec';
	path: string;
	port: number | null;
	/** Shell-free command, split on whitespace. */
	command: string;
	initialDelaySeconds: number;
	periodSeconds: number;
}

export interface AppForm {
	kind: WorkloadKind;
	name: string;
	namespace: string;
	image: string;
	imagePullPolicy: '' | 'Always' | 'IfNotPresent' | 'Never';
	replicas: number;
	labels: KeyValue[];
	env: EnvVar[];
	ports: PortSpec[];
	service: { enabled: boolean; name: string; type: ServiceType };
	ingress: { enabled: boolean; name: string; className: string; host: string; path: string; pathType: PathType; servicePort: number | null; tlsSecret: string };
	resources: { cpuRequest: string; cpuLimit: string; memoryRequest: string; memoryLimit: string };
	volumes: VolumeSpec[];
	liveness: ProbeSpec;
	readiness: ProbeSpec;
	/** Kept from an existing workload (immutable in Kubernetes); empty for new apps. */
	selector: Record<string, string>;
	/** Name of the edited container (the first one); empty uses the app name. */
	containerName: string;
}

export interface KubeObject {
	apiVersion: string;
	kind: string;
	metadata: { name: string; namespace?: string; labels?: Record<string, string>; annotations?: Record<string, string> };
	spec?: Record<string, unknown>;
	[key: string]: unknown;
}

export function emptyProbe(): ProbeSpec {
	return { type: 'none', path: '/', port: null, command: '', initialDelaySeconds: 0, periodSeconds: 10 };
}

export function newApp(namespace = 'default'): AppForm {
	return {
		kind: 'Deployment',
		name: '',
		namespace,
		image: '',
		imagePullPolicy: '',
		replicas: 1,
		labels: [],
		env: [],
		ports: [],
		service: { enabled: false, name: '', type: 'ClusterIP' },
		ingress: { enabled: false, name: '', className: '', host: '', path: '/', pathType: 'Prefix', servicePort: null, tlsSecret: '' },
		resources: { cpuRequest: '', cpuLimit: '', memoryRequest: '', memoryLimit: '' },
		volumes: [],
		liveness: emptyProbe(),
		readiness: emptyProbe(),
		selector: {},
		containerName: ''
	};
}

// --- validation ------------------------------------------------------------------------

const DNS_LABEL = /^[a-z]([-a-z0-9]*[a-z0-9])?$/;
const NAMESPACE = /^[a-z0-9]([-a-z0-9]*[a-z0-9])?$/;
const DNS_SUBDOMAIN = /^[a-z0-9]([-a-z0-9]*[a-z0-9])?(\.[a-z0-9]([-a-z0-9]*[a-z0-9])?)*$/;
const ENV_NAME = /^[-._a-zA-Z][-._a-zA-Z0-9]*$/;
const PORT_NAME = /^[a-z0-9]([-a-z0-9]*[a-z0-9])?$/;
const QUANTITY = /^[0-9]+(\.[0-9]+)?(m|k|M|G|T|P|E|Ki|Mi|Gi|Ti|Pi|Ei)?$/;
const LABEL_KEY = /^([a-z0-9]([-a-z0-9]*[a-z0-9])?(\.[a-z0-9]([-a-z0-9]*[a-z0-9])?)*\/)?[A-Za-z0-9]([-A-Za-z0-9_.]{0,61}[A-Za-z0-9])?$/;
const LABEL_VALUE = /^(([A-Za-z0-9][-A-Za-z0-9_.]{0,61})?[A-Za-z0-9])?$/;
const HOST = /^(\*\.)?[a-z0-9]([-a-z0-9]*[a-z0-9])?(\.[a-z0-9]([-a-z0-9]*[a-z0-9])?)*$/;

const validPort = (p: number | null | undefined): p is number => typeof p === 'number' && Number.isInteger(p) && p >= 1 && p <= 65535;

/** Name of the Service (and Ingress) of the app. */
export const serviceName = (f: AppForm) => f.service.name.trim() || f.name.trim();
export const ingressName = (f: AppForm) => f.ingress.name.trim() || f.name.trim();

/** Port names as generated: given name, else `tcp-8080`. */
export function portName(p: PortSpec): string {
	return p.name.trim() || `${p.protocol.toLowerCase()}-${p.containerPort}`;
}

/** Problems that keep the form from generating valid manifests (empty when fine). */
export function appProblems(f: AppForm): string[] {
	const out: string[] = [];
	const name = f.name.trim();
	if (!name) out.push('Enter a name.');
	else if (name.length > 63 || !DNS_LABEL.test(name)) out.push('The name must be lowercase letters, digits and “-”, start with a letter and be at most 63 characters.');
	if (!f.namespace.trim()) out.push('Choose a namespace.');
	else if (f.namespace.trim().length > 63 || !NAMESPACE.test(f.namespace.trim())) out.push('The namespace name is not valid.');
	if (!f.image.trim()) out.push('Enter an image.');
	else if (/\s/.test(f.image.trim())) out.push('The image reference cannot contain spaces.');
	if (f.kind !== 'DaemonSet' && (!Number.isInteger(f.replicas) || f.replicas < 0 || f.replicas > 1000)) out.push('Replicas must be a whole number between 0 and 1000.');

	out.push(...kvProblems(f.labels, 'Label', LABEL_KEY));
	for (const { key, value } of f.labels) if (key.trim() && !LABEL_VALUE.test(value)) out.push(`The value of label “${key.trim()}” is not a valid label value.`);
	if (f.labels.some((l) => l.key.trim() === APP_LABEL)) out.push(`The label ${APP_LABEL} is set from the application name.`);

	const envSeen = new Set<string>();
	f.env.forEach((e, i) => {
		const n = e.name.trim();
		if (!n) return void out.push(`Environment variable ${i + 1} has no name.`);
		if (!ENV_NAME.test(n)) out.push(`“${n}” is not a valid environment variable name.`);
		if (envSeen.has(n)) out.push(`Environment variable “${n}” is defined twice.`);
		envSeen.add(n);
		if (e.source !== 'value' && (!e.ref.trim() || !e.key.trim())) out.push(`Environment variable “${n}” needs a ${e.source === 'secret' ? 'Secret' : 'ConfigMap'} and a key.`);
	});

	const portNames = new Set<string>();
	const portKeys = new Set<string>();
	const servicePorts = new Set<string>();
	f.ports.forEach((p, i) => {
		if (!validPort(p.containerPort)) return void out.push(`Port ${i + 1}: the container port must be between 1 and 65535.`);
		const pn = portName(p);
		if (pn.length > 15 || !PORT_NAME.test(pn) || !/[a-z]/.test(pn)) out.push(`Port name “${pn}” must be at most 15 lowercase letters, digits and “-”, with at least one letter.`);
		if (portNames.has(pn)) out.push(`Port name “${pn}” is used twice.`);
		portNames.add(pn);
		const key = `${p.protocol}/${p.containerPort}`;
		if (portKeys.has(key)) out.push(`Container port ${key} is listed twice.`);
		portKeys.add(key);
		if (p.servicePort != null && !validPort(p.servicePort)) out.push(`Port ${i + 1}: the service port must be between 1 and 65535.`);
		const sp = `${p.protocol}/${p.servicePort ?? p.containerPort}`;
		if (f.service.enabled && servicePorts.has(sp)) out.push(`Service port ${sp} is used twice.`);
		servicePorts.add(sp);
		if (p.nodePort != null && f.service.enabled && f.service.type !== 'ClusterIP' && !(Number.isInteger(p.nodePort) && p.nodePort >= 1 && p.nodePort <= 65535)) {
			out.push(`Port ${i + 1}: the node port is not a valid port.`);
		}
	});

	if (f.service.enabled) {
		if (!f.ports.length) out.push('A Service needs at least one port.');
		const sn = serviceName(f);
		if (sn && (sn.length > 63 || !DNS_LABEL.test(sn))) out.push('The Service name is not valid.');
	}
	if (f.ingress.enabled) {
		if (!f.service.enabled) out.push('An Ingress needs the Service.');
		const host = f.ingress.host.trim();
		if (host && !HOST.test(host)) out.push(`“${host}” is not a valid host name.`);
		if (!f.ingress.path.startsWith('/')) out.push('The Ingress path must start with “/”.');
		const target = f.ingress.servicePort ?? f.ports[0]?.servicePort ?? f.ports[0]?.containerPort;
		if (!f.ports.some((p) => (p.servicePort ?? p.containerPort) === target)) out.push('The Ingress must point to one of the Service ports.');
		const iname = ingressName(f);
		if (iname && (iname.length > 253 || !DNS_SUBDOMAIN.test(iname))) out.push('The Ingress name is not valid.');
		if (f.ingress.tlsSecret.trim() && !host) out.push('TLS needs a host name.');
	}

	for (const [label, q] of [
		['CPU request', f.resources.cpuRequest],
		['CPU limit', f.resources.cpuLimit],
		['Memory request', f.resources.memoryRequest],
		['Memory limit', f.resources.memoryLimit]
	] as const) {
		if (q.trim() && !QUANTITY.test(q.trim())) out.push(`${label} “${q.trim()}” is not a valid quantity (e.g. 250m, 0.5, 128Mi, 1Gi).`);
	}

	const mounts = new Set<string>();
	f.volumes.forEach((v, i) => {
		if (!v.ref.trim()) out.push(`Volume ${i + 1} needs a ${v.source === 'pvc' ? 'volume claim' : v.source === 'secret' ? 'Secret' : 'ConfigMap'}.`);
		if (!v.mountPath.trim().startsWith('/')) out.push(`Volume ${i + 1}: the mount path must be absolute.`);
		if (mounts.has(v.mountPath.trim())) out.push(`Mount path ${v.mountPath.trim()} is used twice.`);
		mounts.add(v.mountPath.trim());
	});

	for (const [label, p] of [
		['Liveness', f.liveness],
		['Readiness', f.readiness]
	] as const) {
		if (p.type === 'none') continue;
		if ((p.type === 'http' || p.type === 'tcp') && !validPort(p.port)) out.push(`${label} probe: enter a port between 1 and 65535.`);
		if (p.type === 'http' && !p.path.startsWith('/')) out.push(`${label} probe: the path must start with “/”.`);
		if (p.type === 'exec' && !p.command.trim()) out.push(`${label} probe: enter a command.`);
		if (p.initialDelaySeconds < 0 || p.periodSeconds < 1) out.push(`${label} probe: the delay must be 0 or more and the period at least 1 second.`);
	}
	return out;
}

// --- manifest generation ---------------------------------------------------------------

/** Volume name of a source (shared when several mounts use the same source). */
export function volumeName(v: Pick<VolumeSpec, 'source' | 'ref'>): string {
	const prefix = v.source === 'pvc' ? 'pvc' : v.source === 'secret' ? 'secret' : 'cm';
	const base = `${prefix}-${v.ref.trim().toLowerCase().replace(/[^a-z0-9-]+/g, '-')}`
		.slice(0, 63)
		.replace(/-+$/, '');
	return base || prefix;
}

function probe(p: ProbeSpec): Record<string, unknown> | undefined {
	const timing = { initialDelaySeconds: p.initialDelaySeconds || undefined, periodSeconds: p.periodSeconds !== 10 ? p.periodSeconds : undefined };
	switch (p.type) {
		case 'http':
			return clean({ httpGet: { path: p.path, port: p.port }, ...timing });
		case 'tcp':
			return clean({ tcpSocket: { port: p.port }, ...timing });
		case 'exec':
			return clean({ exec: { command: p.command.trim().split(/\s+/) }, ...timing });
		default:
			return undefined;
	}
}

/** Drops undefined values and empty objects/arrays (shallow per level, recursive). */
function clean<T>(v: T): T {
	if (Array.isArray(v)) return v.map(clean) as T;
	if (v && typeof v === 'object') {
		const out: Record<string, unknown> = {};
		for (const [k, x] of Object.entries(v)) {
			const c = clean(x);
			if (c === undefined) continue;
			if (c && typeof c === 'object' && !Array.isArray(c) && !Object.keys(c).length) continue;
			if (Array.isArray(c) && !c.length) continue;
			out[k] = c;
		}
		return out as T;
	}
	return v;
}

/** Labels of every object of the app (user labels plus the app label). */
export function appLabels(f: AppForm): Record<string, string> {
	return { ...kvRecord(f.labels), [APP_LABEL]: f.name.trim() };
}

export function selectorOf(f: AppForm): Record<string, string> {
	return Object.keys(f.selector).length ? { ...f.selector } : { [APP_LABEL]: f.name.trim() };
}

export function buildWorkload(f: AppForm): KubeObject {
	const name = f.name.trim();
	const namespace = f.namespace.trim();
	const labels = appLabels(f);
	const selector = selectorOf(f);
	const volumes = new Map<string, Record<string, unknown>>();
	for (const v of f.volumes) {
		const vn = volumeName(v);
		if (volumes.has(vn)) continue;
		const ref = v.ref.trim();
		volumes.set(
			vn,
			v.source === 'pvc'
				? { name: vn, persistentVolumeClaim: { claimName: ref } }
				: v.source === 'secret'
					? { name: vn, secret: { secretName: ref } }
					: { name: vn, configMap: { name: ref } }
		);
	}
	const container = clean({
		name: f.containerName || name,
		image: f.image.trim(),
		imagePullPolicy: f.imagePullPolicy || undefined,
		ports: f.ports.map((p) => ({ name: portName(p), containerPort: p.containerPort, protocol: p.protocol })),
		env: f.env.map((e) =>
			e.source === 'value'
				? { name: e.name.trim(), value: e.value }
				: { name: e.name.trim(), valueFrom: { [e.source === 'secret' ? 'secretKeyRef' : 'configMapKeyRef']: { name: e.ref.trim(), key: e.key.trim() } } }
		),
		resources: {
			requests: { cpu: f.resources.cpuRequest.trim() || undefined, memory: f.resources.memoryRequest.trim() || undefined },
			limits: { cpu: f.resources.cpuLimit.trim() || undefined, memory: f.resources.memoryLimit.trim() || undefined }
		},
		volumeMounts: f.volumes.map((v) => ({ name: volumeName(v), mountPath: v.mountPath.trim(), subPath: v.subPath.trim() || undefined, readOnly: v.readOnly || undefined })),
		livenessProbe: probe(f.liveness),
		readinessProbe: probe(f.readiness)
	});
	const template = {
		metadata: { labels: { ...labels, ...selector } },
		spec: clean({ containers: [container], volumes: [...volumes.values()] })
	};
	const spec: Record<string, unknown> = { selector: { matchLabels: selector }, template };
	if (f.kind !== 'DaemonSet') spec.replicas = f.replicas;
	if (f.kind === 'StatefulSet') spec.serviceName = serviceName(f);
	return { apiVersion: 'apps/v1', kind: f.kind, metadata: { name, namespace, labels }, spec };
}

export function buildService(f: AppForm): KubeObject {
	const ports = f.ports.map((p) =>
		clean({
			name: portName(p),
			port: p.servicePort ?? p.containerPort,
			targetPort: portName(p),
			protocol: p.protocol,
			nodePort: f.service.type !== 'ClusterIP' && p.nodePort != null ? p.nodePort : undefined
		})
	);
	return {
		apiVersion: 'v1',
		kind: 'Service',
		metadata: { name: serviceName(f), namespace: f.namespace.trim(), labels: appLabels(f) },
		spec: { type: f.service.type, selector: selectorOf(f), ports }
	};
}

/** Service port the Ingress points to. */
export function ingressPort(f: AppForm): number {
	return f.ingress.servicePort ?? f.ports[0]?.servicePort ?? f.ports[0]?.containerPort ?? 80;
}

export function buildIngress(f: AppForm): KubeObject {
	const host = f.ingress.host.trim();
	const rule = clean({
		host: host || undefined,
		http: { paths: [{ path: f.ingress.path || '/', pathType: f.ingress.pathType, backend: { service: { name: serviceName(f), port: { number: ingressPort(f) } } } }] }
	});
	const tls = f.ingress.tlsSecret.trim() ? [{ hosts: [host], secretName: f.ingress.tlsSecret.trim() }] : undefined;
	return {
		apiVersion: 'networking.k8s.io/v1',
		kind: 'Ingress',
		metadata: { name: ingressName(f), namespace: f.namespace.trim(), labels: appLabels(f) },
		spec: clean({ ingressClassName: f.ingress.className || undefined, rules: [rule], tls })
	};
}

/** Every object the form describes, in apply order. */
export function buildManifests(f: AppForm): KubeObject[] {
	const out = [buildWorkload(f)];
	if (f.service.enabled && f.ports.length) out.push(buildService(f));
	if (f.ingress.enabled && f.service.enabled) out.push(buildIngress(f));
	return out;
}

/** Multi-document text of JSON objects (JSON is YAML; the dry run endpoint accepts it). */
export function manifestText(objects: unknown[]): string {
	return objects.map((o) => JSON.stringify(o, null, 2)).join('\n---\n');
}

/**
 * Body of the Ingress create/update calls of the helper API
 * (`/api/kubernetes/{id}/namespaces/{ns}/ingresses`), which enforce the ingress class
 * policy. `annotations` are kept from the live Ingress (the update replaces them).
 */
export function ingressWriteBody(f: AppForm, annotations: Record<string, string> = {}) {
	const host = f.ingress.host.trim();
	return {
		Name: ingressName(f),
		Namespace: f.namespace.trim(),
		ClassName: f.ingress.className,
		Annotations: annotations,
		Labels: appLabels(f),
		Hosts: host ? [host] : [],
		Paths: [{ Host: host, Path: f.ingress.path || '/', PathType: f.ingress.pathType, ServiceName: serviceName(f), Port: ingressPort(f) }],
		TLS: f.ingress.tlsSecret.trim() ? [{ Hosts: [host], SecretName: f.ingress.tlsSecret.trim() }] : []
	};
}

// --- loading an existing app -----------------------------------------------------------

interface LiveContainer {
	name?: string;
	image?: string;
	imagePullPolicy?: string;
	ports?: { name?: string; containerPort: number; protocol?: string }[];
	env?: { name: string; value?: string; valueFrom?: { configMapKeyRef?: { name?: string; key: string }; secretKeyRef?: { name?: string; key: string }; [k: string]: unknown } }[];
	resources?: { requests?: Record<string, string>; limits?: Record<string, string> };
	volumeMounts?: { name: string; mountPath: string; subPath?: string; readOnly?: boolean }[];
	livenessProbe?: LiveProbe;
	readinessProbe?: LiveProbe;
}

interface LiveProbe {
	httpGet?: { path?: string; port?: number | string };
	tcpSocket?: { port?: number | string };
	exec?: { command?: string[] };
	initialDelaySeconds?: number;
	periodSeconds?: number;
}

interface LiveVolume {
	name: string;
	persistentVolumeClaim?: { claimName: string };
	configMap?: { name?: string };
	secret?: { secretName?: string };
}

export interface LiveWorkload {
	kind?: string;
	metadata: { name: string; namespace?: string; labels?: Record<string, string> };
	spec?: {
		replicas?: number;
		selector?: { matchLabels?: Record<string, string> };
		template?: { spec?: { containers?: LiveContainer[]; volumes?: LiveVolume[] } };
	};
}

export interface LiveService {
	metadata: { name: string; labels?: Record<string, string> };
	spec?: { type?: string; ports?: { name?: string; port: number; targetPort?: number | string; nodePort?: number; protocol?: string }[] };
}

export interface LiveIngress {
	metadata: { name: string; labels?: Record<string, string>; annotations?: Record<string, string> };
	spec?: {
		ingressClassName?: string;
		tls?: { hosts?: string[]; secretName?: string }[];
		rules?: { host?: string; http?: { paths?: { path?: string; pathType?: string; backend?: { service?: { name: string; port?: { number?: number; name?: string } } } }[] } }[];
	};
}

function probeFrom(p: LiveProbe | undefined, ports: PortSpec[], warn: (m: string) => void, label: string): ProbeSpec {
	const out = emptyProbe();
	if (!p) return out;
	const port = (v: number | string | undefined): number | null => {
		if (typeof v === 'number') return v;
		const named = ports.find((x) => portName(x) === v);
		if (named) return named.containerPort;
		if (v !== undefined) warn(`${label} probe port “${v}” could not be resolved.`);
		return null;
	};
	if (p.httpGet) Object.assign(out, { type: 'http', path: p.httpGet.path ?? '/', port: port(p.httpGet.port) });
	else if (p.tcpSocket) Object.assign(out, { type: 'tcp', port: port(p.tcpSocket.port) });
	else if (p.exec) {
		Object.assign(out, { type: 'exec', command: (p.exec.command ?? []).join(' ') });
		if ((p.exec.command ?? []).some((c) => /\s/.test(c))) warn(`${label} probe command has arguments with spaces; the form splits on spaces.`);
	} else warn(`${label} probe type is not supported by the form and will be removed.`);
	out.initialDelaySeconds = p.initialDelaySeconds ?? 0;
	out.periodSeconds = p.periodSeconds ?? 10;
	return out;
}

/**
 * Loads an existing workload (and its Service and Ingress, when they belong to the app)
 * into the form. `warnings` lists what the form cannot represent.
 */
export function formFromLive(w: LiveWorkload, service?: LiveService | null, ingress?: LiveIngress | null): { form: AppForm; warnings: string[] } {
	const warnings: string[] = [];
	const warn = (m: string) => warnings.push(m);
	const f = newApp(w.metadata.namespace ?? 'default');
	f.kind = (WORKLOAD_KINDS as string[]).includes(w.kind ?? '') ? (w.kind as WorkloadKind) : 'Deployment';
	f.name = w.metadata.name;
	f.replicas = w.spec?.replicas ?? 1;
	f.selector = { ...(w.spec?.selector?.matchLabels ?? {}) };
	const labels = { ...(w.metadata.labels ?? {}) };
	delete labels[APP_LABEL];
	f.labels = kvFromRecord(labels);

	const containers = w.spec?.template?.spec?.containers ?? [];
	if (containers.length > 1) warn(`The workload has ${containers.length} containers; the form edits the first one (${containers[0]?.name ?? ''}) and leaves the others alone.`);
	const c = containers[0] ?? {};
	f.containerName = c.name ?? '';
	f.image = c.image ?? '';
	f.imagePullPolicy = (['Always', 'IfNotPresent', 'Never'] as const).find((p) => p === c.imagePullPolicy) ?? '';
	f.ports = (c.ports ?? []).map((p) => ({ name: p.name ?? '', containerPort: p.containerPort, servicePort: null, nodePort: null, protocol: p.protocol === 'UDP' ? 'UDP' : 'TCP' }));
	f.env = [];
	for (const e of c.env ?? []) {
		if (e.valueFrom?.configMapKeyRef) f.env.push({ name: e.name, source: 'configMap', value: '', ref: e.valueFrom.configMapKeyRef.name ?? '', key: e.valueFrom.configMapKeyRef.key });
		else if (e.valueFrom?.secretKeyRef) f.env.push({ name: e.name, source: 'secret', value: '', ref: e.valueFrom.secretKeyRef.name ?? '', key: e.valueFrom.secretKeyRef.key });
		else if (e.valueFrom) warn(`Environment variable ${e.name} uses a source the form does not support; it is left as it is.`);
		else f.env.push({ name: e.name, source: 'value', value: e.value ?? '', ref: '', key: '' });
	}
	f.resources = {
		cpuRequest: c.resources?.requests?.cpu ?? '',
		memoryRequest: c.resources?.requests?.memory ?? '',
		cpuLimit: c.resources?.limits?.cpu ?? '',
		memoryLimit: c.resources?.limits?.memory ?? ''
	};
	const vols = new Map((w.spec?.template?.spec?.volumes ?? []).map((v) => [v.name, v]));
	f.volumes = [];
	for (const m of c.volumeMounts ?? []) {
		const v = vols.get(m.name);
		const base = { mountPath: m.mountPath, subPath: m.subPath ?? '', readOnly: !!m.readOnly };
		if (v?.persistentVolumeClaim) f.volumes.push({ source: 'pvc', ref: v.persistentVolumeClaim.claimName, ...base });
		else if (v?.configMap) f.volumes.push({ source: 'configMap', ref: v.configMap.name ?? '', ...base });
		else if (v?.secret) f.volumes.push({ source: 'secret', ref: v.secret.secretName ?? '', ...base });
		else if (!m.mountPath.startsWith('/var/run/secrets/kubernetes.io')) warn(`The mount ${m.mountPath} uses a volume type the form does not support; it is left as it is.`);
	}
	f.liveness = probeFrom(c.livenessProbe, f.ports, warn, 'Liveness');
	f.readiness = probeFrom(c.readinessProbe, f.ports, warn, 'Readiness');

	if (service) {
		f.service = { enabled: true, name: service.metadata.name, type: (SERVICE_TYPES as string[]).includes(service.spec?.type ?? '') ? (service.spec?.type as ServiceType) : 'ClusterIP' };
		for (const sp of service.spec?.ports ?? []) {
			const target = sp.targetPort ?? sp.port;
			const p = f.ports.find((x) => (typeof target === 'number' ? x.containerPort === target : portName(x) === target));
			if (p) {
				p.servicePort = sp.port === p.containerPort ? null : sp.port;
				p.nodePort = sp.nodePort ?? null;
			} else warn(`Service port ${sp.port} does not match a container port and will be removed.`);
		}
		// Ports generated by the form are named after protocol and port; keep given names.
	}
	if (ingress) {
		const rules = ingress.spec?.rules ?? [];
		const paths = rules.flatMap((r) => (r.http?.paths ?? []).map((p) => ({ host: r.host ?? '', ...p })));
		if (rules.length > 1 || paths.length > 1) warn('The Ingress has several rules or paths; the form keeps the first one.');
		const p = paths[0];
		f.ingress = {
			enabled: true,
			name: ingress.metadata.name,
			className: ingress.spec?.ingressClassName ?? ingress.metadata.annotations?.['kubernetes.io/ingress.class'] ?? '',
			host: p?.host ?? rules[0]?.host ?? '',
			path: p?.path ?? '/',
			pathType: (['Prefix', 'Exact', 'ImplementationSpecific'] as const).find((t) => t === p?.pathType) ?? 'Prefix',
			servicePort: p?.backend?.service?.port?.number ?? null,
			tlsSecret: ingress.spec?.tls?.[0]?.secretName ?? ''
		};
	}
	return { form: f, warnings };
}

// --- API paths -------------------------------------------------------------------------

const PLURAL: Record<string, string> = {
	Deployment: 'deployments',
	StatefulSet: 'statefulsets',
	DaemonSet: 'daemonsets',
	Service: 'services',
	Ingress: 'ingresses',
	ConfigMap: 'configmaps',
	Secret: 'secrets',
	PersistentVolumeClaim: 'persistentvolumeclaims'
};

/** Kubernetes API path of a namespaced object of a known kind (for apply/get/delete through the proxy). */
export function objectApiPath(o: Pick<KubeObject, 'apiVersion' | 'kind'> & { metadata: { name: string; namespace?: string } }): string {
	const plural = PLURAL[o.kind] ?? `${o.kind.toLowerCase()}s`;
	const group = o.apiVersion.includes('/') ? `/apis/${o.apiVersion}` : `/api/${o.apiVersion}`;
	const ns = o.metadata.namespace ? `/namespaces/${encodeURIComponent(o.metadata.namespace)}` : '';
	return `${group}${ns}/${plural}/${encodeURIComponent(o.metadata.name)}`;
}

/** UI link of the form editing a workload. */
export function editAppHref(kind: WorkloadKind, namespace: string, name: string): string {
	return `/kubernetes/apps/edit?${new URLSearchParams({ kind, namespace, name })}`;
}

// --- apply plan ------------------------------------------------------------------------

/**
 * What applying does with one object: `apply` (server-side apply through the
 * Kubernetes proxy), `replace` (PUT of a whole edited object), `delete`, or
 * `ingress-create`/`ingress-update` through the helper API, which enforces the
 * ingress class policy.
 */
export type PlanAction = 'apply' | 'replace' | 'delete' | 'ingress-create' | 'ingress-update';

export interface PlanItem {
	action: PlanAction;
	kind: string;
	name: string;
	namespace: string;
	/** Kubernetes API path of the object. */
	path: string;
	/** The manifest (absent for deletions). */
	object?: KubeObject;
	/** Helper API body (ingress actions). */
	body?: unknown;
}

function item(action: PlanAction, o: KubeObject, body?: unknown): PlanItem {
	return { action, kind: o.kind, name: o.metadata.name, namespace: o.metadata.namespace ?? '', path: objectApiPath(o), object: action === 'delete' ? undefined : o, body };
}

/** Live objects of an app being edited (null when absent). */
export interface LiveApp {
	service?: { metadata: { name: string } } | null;
	ingress?: { metadata: { name: string; annotations?: Record<string, string> } } | null;
}

/** The steps that make the cluster match the form, given what exists already. */
export function planApp(f: AppForm, live: LiveApp = {}): PlanItem[] {
	const ns = f.namespace.trim();
	const out: PlanItem[] = [item('apply', buildWorkload(f))];
	const svcOn = f.service.enabled && f.ports.length > 0;
	if (svcOn) out.push(item('apply', buildService(f)));
	const ingOn = f.ingress.enabled && svcOn;
	if (ingOn) {
		const ing = buildIngress(f);
		const exists = live.ingress?.metadata.name === ing.metadata.name;
		out.push(item(exists ? 'ingress-update' : 'ingress-create', ing, ingressWriteBody(f, exists ? (live.ingress?.metadata.annotations ?? {}) : {})));
	}
	// Removals of what the app had and the form turned off (or renamed).
	if (live.ingress && (!ingOn || live.ingress.metadata.name !== ingressName(f))) {
		out.push(item('delete', { apiVersion: 'networking.k8s.io/v1', kind: 'Ingress', metadata: { name: live.ingress.metadata.name, namespace: ns } }));
	}
	if (live.service && (!svcOn || live.service.metadata.name !== serviceName(f))) {
		out.push(item('delete', { apiVersion: 'v1', kind: 'Service', metadata: { name: live.service.metadata.name, namespace: ns } }));
	}
	return out;
}
