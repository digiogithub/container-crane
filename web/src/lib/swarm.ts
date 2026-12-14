// Pure helpers for the Swarm pages: summaries of nodes, services and tasks, and the
// service create/edit form <-> Engine `ServiceSpec` conversion.
import type { StackEnvVar } from './api/types';
import type { Mount, NodeAvailability, NodeRole, NodeSpec, PortConfig, Service, ServiceSpec, SwarmInfoPart, SwarmNode, Task } from './api/swarm';
import { formatMemory, joinCommand, parseMemory, splitCommand } from './container-create';
import { imageRefProblem } from './image-build';
import { kvFromRecord, kvProblems, kvRecord, type KeyValue } from './key-values';
import { envProblems } from './stacks';

export type Tone = 'ok' | 'warn' | 'danger' | 'muted' | 'info';

// ---------------------------------------------------------------------------
// Membership

export interface SwarmMembership {
	/** The node is part of an active Swarm. */
	active: boolean;
	/** The node is a manager (Swarm resources can be managed through it). */
	manager: boolean;
	clusterId: string;
	nodeId: string;
	managers: number;
	nodes: number;
}

/** What `GET /info` says about Swarm membership. */
export function swarmMembership(info: SwarmInfoPart | null | undefined): SwarmMembership {
	const s = info?.Swarm;
	const active = s?.LocalNodeState === 'active';
	return {
		active,
		manager: active && !!s?.ControlAvailable,
		clusterId: s?.Cluster?.ID ?? '',
		nodeId: s?.NodeID ?? '',
		managers: s?.Managers ?? 0,
		nodes: s?.Nodes ?? 0
	};
}

// ---------------------------------------------------------------------------
// Nodes

export function nodeName(n: Pick<SwarmNode, 'ID' | 'Spec' | 'Description'>): string {
	return n.Description?.Hostname || n.Spec.Name || n.ID.slice(0, 12);
}

/** `manager (leader)`, `manager`, `worker`. */
export function nodeRoleLabel(n: Pick<SwarmNode, 'Spec' | 'ManagerStatus'>): string {
	if (n.Spec.Role !== 'manager') return 'worker';
	return n.ManagerStatus?.Leader ? 'manager (leader)' : 'manager';
}

export function nodeStateTone(state: string | undefined): Tone {
	if (state === 'ready') return 'ok';
	if (state === 'down') return 'danger';
	if (state === 'disconnected') return 'warn';
	return 'muted';
}

export function availabilityTone(a: string | undefined): Tone {
	return a === 'active' ? 'ok' : a === 'pause' ? 'warn' : a === 'drain' ? 'danger' : 'muted';
}

export interface ClusterCounts {
	managers: number;
	workers: number;
	ready: number;
	total: number;
	/** Managers whose reachability is not `reachable`. */
	unreachableManagers: number;
}

export function clusterCounts(nodes: readonly SwarmNode[]): ClusterCounts {
	let managers = 0;
	let ready = 0;
	let unreachableManagers = 0;
	for (const n of nodes) {
		if (n.Spec.Role === 'manager') {
			managers++;
			if (n.ManagerStatus?.Reachability && n.ManagerStatus.Reachability !== 'reachable') unreachableManagers++;
		}
		if (n.Status.State === 'ready') ready++;
	}
	return { managers, workers: nodes.length - managers, ready, total: nodes.length, unreachableManagers };
}

/** A node spec with changes applied (labels replaced as a whole when given). */
export function nodeSpecWith(spec: NodeSpec, changes: { role?: NodeRole; availability?: NodeAvailability; labels?: Record<string, string> }): NodeSpec {
	return {
		...spec,
		Labels: changes.labels ?? spec.Labels ?? {},
		Role: changes.role ?? spec.Role,
		Availability: changes.availability ?? spec.Availability
	};
}

// ---------------------------------------------------------------------------
// Services

export const STACK_LABEL = 'com.docker.stack.namespace';

export type ServiceModeName = 'replicated' | 'global' | 'replicated job' | 'global job';

export function serviceMode(spec: Pick<ServiceSpec, 'Mode'>): ServiceModeName {
	const m = spec.Mode ?? {};
	if (m.Global) return 'global';
	if (m.ReplicatedJob) return 'replicated job';
	if (m.GlobalJob) return 'global job';
	return 'replicated';
}

/** Image without the `@sha256:` pin the Engine adds. */
export function serviceImage(spec: Pick<ServiceSpec, 'TaskTemplate'>): string {
	return (spec.TaskTemplate?.ContainerSpec?.Image ?? '').replace(/@sha256:[0-9a-f]+$/, '');
}

export function serviceStack(spec: Pick<ServiceSpec, 'Labels'>): string {
	return spec.Labels?.[STACK_LABEL] ?? '';
}

export interface Replicas {
	running: number;
	/** null when unknown (no status from the Engine). */
	desired: number | null;
	text: string;
	tone: Tone;
}

/**
 * Running/desired tasks. Uses `ServiceStatus` (`?status=true`), else the running tasks
 * counted from a task list, else the replicated spec.
 */
export function serviceReplicas(s: Pick<Service, 'Spec' | 'ServiceStatus'>, runningFromTasks?: number): Replicas {
	const desired = s.ServiceStatus?.DesiredTasks ?? (serviceMode(s.Spec) === 'replicated' ? (s.Spec.Mode.Replicated?.Replicas ?? 1) : null);
	const running = s.ServiceStatus?.RunningTasks ?? runningFromTasks ?? 0;
	const tone: Tone = desired == null ? 'muted' : desired === 0 ? 'muted' : running >= desired ? 'ok' : running === 0 ? 'danger' : 'warn';
	return { running, desired, text: desired == null ? `${running}` : `${running} / ${desired}`, tone };
}

export function formatPort(p: PortConfig): string {
	const proto = p.Protocol ?? 'tcp';
	const host = p.PublishMode === 'host' ? ' (host)' : '';
	return p.PublishedPort ? `${p.PublishedPort}→${p.TargetPort}/${proto}${host}` : `${p.TargetPort}/${proto}${host}`;
}

/** Published ports of a service (as the Engine assigned them, else as requested). */
export function servicePorts(s: Pick<Service, 'Spec' | 'Endpoint'>): string {
	const ports = s.Endpoint?.Ports?.length ? s.Endpoint.Ports : (s.Spec.EndpointSpec?.Ports ?? []);
	return [...new Set(ports.map(formatPort))].join(', ');
}

/** A copy of `spec` scaled to `replicas` (replicated services only). */
export function scaledSpec(spec: ServiceSpec, replicas: number): ServiceSpec {
	const copy = structuredClone(spec);
	copy.Mode = { Replicated: { Replicas: replicas } };
	return copy;
}

/** Running tasks per service id. */
export function runningTasksByService(tasks: readonly Task[]): Map<string, number> {
	const out = new Map<string, number>();
	for (const t of tasks) if (t.Status.State === 'running' && t.DesiredState === 'running') out.set(t.ServiceID, (out.get(t.ServiceID) ?? 0) + 1);
	return out;
}

// ---------------------------------------------------------------------------
// Tasks

export function taskStateTone(state: string): Tone {
	if (state === 'running' || state === 'complete') return 'ok';
	if (state === 'failed' || state === 'rejected' || state === 'orphaned') return 'danger';
	if (state === 'shutdown' || state === 'remove') return 'muted';
	return 'warn';
}

/** Current tasks first (desired running), then by slot, then newest. */
export function sortTasks(tasks: readonly Task[]): Task[] {
	return [...tasks].sort((a, b) => {
		const ca = a.DesiredState === 'running' ? 0 : 1;
		const cb = b.DesiredState === 'running' ? 0 : 1;
		if (ca !== cb) return ca - cb;
		if ((a.Slot ?? 0) !== (b.Slot ?? 0)) return (a.Slot ?? 0) - (b.Slot ?? 0);
		return Date.parse(b.Status.Timestamp ?? b.UpdatedAt) - Date.parse(a.Status.Timestamp ?? a.UpdatedAt);
	});
}

/** `web.1` / `web.<node>` style task name. */
export function taskName(t: Pick<Task, 'ID' | 'Slot' | 'NodeID'>, serviceName: string): string {
	return t.Slot ? `${serviceName}.${t.Slot}` : `${serviceName}.${(t.NodeID ?? t.ID).slice(0, 12)}`;
}

// ---------------------------------------------------------------------------
// Durations (Engine fields are nanoseconds)

const NS: Record<string, number> = { ns: 1, us: 1e3, µs: 1e3, ms: 1e6, s: 1e9, m: 60e9, h: 3600e9 };

/** Nanoseconds of a Go-style duration (`10s`, `1m30s`, `500ms`; a bare number is seconds). NaN when invalid, 0 when empty. */
export function parseDuration(text: string): number {
	const t = text.trim();
	if (!t) return 0;
	if (/^\d+(\.\d+)?$/.test(t)) return Math.round(Number(t) * 1e9);
	if (!/^(\d+(\.\d+)?(ns|us|µs|ms|s|m|h))+$/.test(t)) return NaN;
	let total = 0;
	for (const [, n, unit] of t.matchAll(/(\d+(?:\.\d+)?)(ns|us|µs|ms|s|m|h)/g)) total += Number(n) * NS[unit!]!;
	return Math.round(total);
}

/** Inverse of `parseDuration` (empty for 0/undefined). */
export function formatDuration(ns: number | null | undefined): string {
	if (!ns) return '';
	if (ns % 1e9 !== 0) return ns % 1e6 === 0 ? `${ns / 1e6}ms` : `${ns}ns`;
	let s = ns / 1e9;
	const h = Math.floor(s / 3600);
	s -= h * 3600;
	const m = Math.floor(s / 60);
	s -= m * 60;
	return `${h ? `${h}h` : ''}${m ? `${m}m` : ''}${s ? `${s}s` : ''}`;
}

// ---------------------------------------------------------------------------
// Service form

export interface ServicePortRow {
	published: string;
	target: string;
	protocol: 'tcp' | 'udp' | 'sctp';
	mode: 'ingress' | 'host';
}

export interface ServiceMountRow {
	type: 'volume' | 'bind';
	source: string;
	target: string;
	readOnly: boolean;
}

export interface ServiceForm {
	name: string;
	image: string;
	/** `other`: a job mode the form does not edit (kept as is). */
	mode: 'replicated' | 'global' | 'other';
	replicas: string;
	/** Container arguments (`Args`); shell-like or a JSON array. */
	command: string;
	/** Overrides the image entrypoint (`Command`). */
	entrypoint: string;
	workingDir: string;
	user: string;
	env: StackEnvVar[];
	/** Service labels. */
	labels: KeyValue[];
	ports: ServicePortRow[];
	mounts: ServiceMountRow[];
	networks: string[];
	/** One placement constraint per line, e.g. `node.role==worker`. */
	constraints: string;
	restartCondition: 'any' | 'on-failure' | 'none';
	restartDelay: string;
	restartMaxAttempts: string;
	restartWindow: string;
	updateParallelism: string;
	updateDelay: string;
	updateFailureAction: 'pause' | 'continue' | 'rollback';
	updateOrder: 'stop-first' | 'start-first';
	limitCpus: string;
	limitMemory: string;
	reserveCpus: string;
	reserveMemory: string;
}

export function emptyServiceForm(): ServiceForm {
	return {
		name: '',
		image: '',
		mode: 'replicated',
		replicas: '1',
		command: '',
		entrypoint: '',
		workingDir: '',
		user: '',
		env: [],
		labels: [],
		ports: [],
		mounts: [],
		networks: [],
		constraints: '',
		restartCondition: 'any',
		restartDelay: '5s',
		restartMaxAttempts: '',
		restartWindow: '',
		updateParallelism: '1',
		updateDelay: '',
		updateFailureAction: 'pause',
		updateOrder: 'stop-first',
		limitCpus: '',
		limitMemory: '',
		reserveCpus: '',
		reserveMemory: ''
	};
}

export const SERVICE_NAME = /^[a-zA-Z0-9](?:[a-zA-Z0-9_-]{0,62})$/;
const CONSTRAINT = /^[A-Za-z0-9_.\-/]+\s*(==|!=)\s*\S.*$/;
const MOUNT_TARGET = /^\//;

function splitArgs(text: string, what: string, problems: string[]): string[] | undefined {
	const r = splitCommand(text);
	if (r.error) problems.push(`${what}: ${r.error}`);
	return r.args.length ? r.args : undefined;
}

function cpus(text: string, what: string, problems: string[]): number | undefined {
	const t = text.trim();
	if (!t) return undefined;
	const n = Number(t);
	if (!Number.isFinite(n) || n <= 0) {
		problems.push(`${what} must be a positive number of CPUs, e.g. 0.5.`);
		return undefined;
	}
	return Math.round(n * 1e9);
}

function memory(text: string, what: string, problems: string[]): number | undefined {
	const b = parseMemory(text);
	if (Number.isNaN(b)) {
		problems.push(`${what}: use megabytes or a unit (512m, 1.5g).`);
		return undefined;
	}
	return b || undefined;
}

function duration(text: string, what: string, problems: string[]): number | undefined {
	const n = parseDuration(text);
	if (Number.isNaN(n)) {
		problems.push(`${what}: use a duration such as 5s, 1m30s or 500ms.`);
		return undefined;
	}
	return n || undefined;
}

function nonNegativeInt(text: string, what: string, problems: string[]): number | undefined {
	const t = text.trim();
	if (!t) return undefined;
	if (!/^\d+$/.test(t)) {
		problems.push(`${what} must be a whole number.`);
		return undefined;
	}
	return Number(t);
}

const compact = <T extends object>(o: T): T => Object.fromEntries(Object.entries(o).filter(([, v]) => v !== undefined)) as T;

/**
 * Validates the form and builds a `ServiceSpec`. With `base` (editing), fields the form
 * does not manage (secrets, configs, health check, log driver, …) are kept.
 */
export function buildServiceSpec(f: ServiceForm, base?: ServiceSpec): { spec: ServiceSpec; problems: string[] } {
	const problems: string[] = [];
	const name = f.name.trim();
	if (!name) problems.push('Give the service a name.');
	else if (!SERVICE_NAME.test(name)) problems.push('The name must be up to 63 letters, digits, “_” or “-”, starting with a letter or digit.');

	const image = f.image.trim();
	if (!image) problems.push('Choose an image.');
	else {
		const p = imageRefProblem(image, { allowDigest: true });
		if (p) problems.push(p);
	}

	let mode: ServiceSpec['Mode'];
	if (f.mode === 'global') mode = { Global: {} };
	else if (f.mode === 'other' && base) mode = structuredClone(base.Mode);
	else {
		const r = nonNegativeInt(f.replicas || '0', 'Replicas', problems);
		mode = { Replicated: { Replicas: r ?? 0 } };
	}

	const env = f.env.filter((v) => v.name.trim() || v.value);
	problems.push(...envProblems(env));
	problems.push(...kvProblems(f.labels, 'Label'));

	const ports: PortConfig[] = [];
	f.ports.forEach((p, i) => {
		if (!p.target.trim() && !p.published.trim()) return;
		const target = Number(p.target.trim());
		if (!Number.isInteger(target) || target < 1 || target > 65535) return void problems.push(`Port ${i + 1}: the target port must be within 1-65535.`);
		const pubText = p.published.trim();
		const published = pubText ? Number(pubText) : undefined;
		if (published !== undefined && (!Number.isInteger(published) || published < 1 || published > 65535))
			return void problems.push(`Port ${i + 1}: the published port must be within 1-65535 (empty: assigned by Swarm).`);
		ports.push(compact({ Protocol: p.protocol, TargetPort: target, PublishedPort: published, PublishMode: p.mode }));
	});
	const seenPorts = new Set<string>();
	for (const p of ports) {
		if (!p.PublishedPort) continue;
		const k = `${p.PublishedPort}/${p.Protocol}`;
		if (seenPorts.has(k)) problems.push(`Published port ${k} is used twice.`);
		seenPorts.add(k);
	}

	const mounts: Mount[] = [];
	f.mounts.forEach((m, i) => {
		const target = m.target.trim();
		const source = m.source.trim();
		if (!target && !source) return;
		if (!MOUNT_TARGET.test(target)) return void problems.push(`Mount ${i + 1}: the container path must be absolute.`);
		if (m.type === 'bind' && !source.startsWith('/')) return void problems.push(`Mount ${i + 1}: a bind mount needs an absolute host path (on every node that runs the task).`);
		mounts.push(compact({ Type: m.type, Source: source || undefined, Target: target, ReadOnly: m.readOnly || undefined }));
	});

	const constraints = f.constraints
		.split('\n')
		.map((c) => c.trim())
		.filter(Boolean);
	for (const c of constraints) if (!CONSTRAINT.test(c)) problems.push(`Constraint “${c}” must look like node.role==worker or node.labels.zone!=a.`);

	const entrypoint = splitArgs(f.entrypoint, 'Entrypoint', problems);
	const args = splitArgs(f.command, 'Command', problems);

	const restartDelay = duration(f.restartDelay, 'Restart delay', problems);
	const restartWindow = duration(f.restartWindow, 'Restart window', problems);
	const maxAttempts = nonNegativeInt(f.restartMaxAttempts, 'Maximum restart attempts', problems);
	const parallelism = nonNegativeInt(f.updateParallelism, 'Update parallelism', problems);
	const updateDelay = duration(f.updateDelay, 'Update delay', problems);

	const limits = compact({ NanoCPUs: cpus(f.limitCpus, 'CPU limit', problems), MemoryBytes: memory(f.limitMemory, 'Memory limit', problems) });
	const reservations = compact({ NanoCPUs: cpus(f.reserveCpus, 'CPU reservation', problems), MemoryBytes: memory(f.reserveMemory, 'Memory reservation', problems) });

	const spec: ServiceSpec = base ? structuredClone(base) : { Name: name, TaskTemplate: { ContainerSpec: { Image: image } }, Mode: mode };
	spec.Name = name;
	spec.Mode = mode;
	spec.Labels = kvRecord(f.labels);

	const tt = spec.TaskTemplate;
	const cs = { ...tt.ContainerSpec };
	cs.Image = image;
	setOrDelete(cs, 'Command', entrypoint);
	setOrDelete(cs, 'Args', args);
	setOrDelete(cs, 'Dir', f.workingDir.trim() || undefined);
	setOrDelete(cs, 'User', f.user.trim() || undefined);
	setOrDelete(cs, 'Env', env.length ? env.map((v) => `${v.name.trim()}=${v.value}`) : undefined);
	// Volume/bind mounts come from the form; other kinds (tmpfs, …) of the base are kept.
	const otherMounts = (cs.Mounts ?? []).filter((m) => m.Type !== 'volume' && m.Type !== 'bind');
	setOrDelete(cs, 'Mounts', mounts.length || otherMounts.length ? [...otherMounts, ...mounts] : undefined);
	tt.ContainerSpec = cs;

	const placement = { ...(tt.Placement ?? {}) };
	setOrDelete(placement, 'Constraints', constraints.length ? constraints : undefined);
	setOrDelete(tt as Record<string, unknown>, 'Placement', Object.keys(placement).length ? placement : undefined);

	tt.RestartPolicy = compact({ Condition: f.restartCondition, Delay: restartDelay, MaxAttempts: maxAttempts, Window: restartWindow });

	const resources = compact({
		Limits: Object.keys(limits).length ? limits : undefined,
		Reservations: Object.keys(reservations).length ? reservations : undefined
	});
	setOrDelete(tt as Record<string, unknown>, 'Resources', Object.keys(resources).length ? resources : undefined);

	// Networks: the task template is where current Engines expect them; keep aliases.
	const previous = [...(tt.Networks ?? []), ...(spec.Networks ?? [])];
	const nets = [...new Set(f.networks.map((n) => n.trim()).filter(Boolean))].map((target) => {
		const prev = previous.find((p) => p.Target === target);
		return prev?.Aliases?.length ? { Target: target, Aliases: prev.Aliases } : { Target: target };
	});
	setOrDelete(tt as Record<string, unknown>, 'Networks', nets.length ? nets : undefined);
	delete spec.Networks;

	spec.UpdateConfig = compact({
		...(spec.UpdateConfig ?? {}),
		Parallelism: parallelism ?? 1,
		Delay: updateDelay,
		FailureAction: f.updateFailureAction,
		Order: f.updateOrder
	});

	const endpoint: NonNullable<ServiceSpec['EndpointSpec']> = { ...(spec.EndpointSpec ?? {}), Ports: ports };
	if (!ports.length) delete endpoint.Ports;
	setOrDelete(spec as Record<string, unknown>, 'EndpointSpec', Object.keys(endpoint).length ? endpoint : undefined);

	return { spec, problems };
}

function setOrDelete<T extends object, K extends keyof T>(o: T, key: K, value: T[K] | undefined): void {
	if (value === undefined) delete o[key];
	else o[key] = value;
}

/** Fields of a spec the form keeps without showing them (for a note on the edit page). */
export function unmanagedFields(spec: ServiceSpec): string[] {
	const out: string[] = [];
	const cs = spec.TaskTemplate.ContainerSpec;
	if (cs.Secrets?.length) out.push('secrets');
	if (cs.Configs?.length) out.push('configs');
	if (cs.Healthcheck) out.push('health check');
	if (spec.TaskTemplate.LogDriver) out.push('log driver');
	if (cs.Labels && Object.keys(cs.Labels).length) out.push('container labels');
	if ((cs.Mounts ?? []).some((m) => m.Type !== 'volume' && m.Type !== 'bind')) out.push('tmpfs and other mounts');
	if (spec.TaskTemplate.Placement?.Preferences?.length) out.push('placement preferences');
	if (spec.RollbackConfig) out.push('rollback settings');
	if (serviceMode(spec).endsWith('job')) out.push(`mode (${serviceMode(spec)})`);
	return out;
}

/** The form for an existing service spec. */
export function serviceFormFromSpec(spec: ServiceSpec): ServiceForm {
	const tt = spec.TaskTemplate;
	const cs = tt.ContainerSpec;
	const mode = serviceMode(spec);
	const rp = tt.RestartPolicy ?? {};
	const uc = spec.UpdateConfig ?? {};
	const nets = tt.Networks?.length ? tt.Networks : (spec.Networks ?? []);
	return {
		name: spec.Name,
		image: serviceImage(spec),
		mode: mode === 'replicated' ? 'replicated' : mode === 'global' ? 'global' : 'other',
		replicas: String(spec.Mode.Replicated?.Replicas ?? 1),
		command: joinCommand(cs.Args),
		entrypoint: joinCommand(cs.Command),
		workingDir: cs.Dir ?? '',
		user: cs.User ?? '',
		env: (cs.Env ?? []).map((e) => {
			const i = e.indexOf('=');
			return i < 0 ? { name: e, value: '' } : { name: e.slice(0, i), value: e.slice(i + 1) };
		}),
		labels: kvFromRecord(spec.Labels),
		ports: (spec.EndpointSpec?.Ports ?? []).map((p) => ({
			published: p.PublishedPort ? String(p.PublishedPort) : '',
			target: String(p.TargetPort),
			protocol: p.Protocol ?? 'tcp',
			mode: p.PublishMode ?? 'ingress'
		})),
		mounts: (cs.Mounts ?? [])
			.filter((m): m is Mount & { Type: 'volume' | 'bind' } => m.Type === 'volume' || m.Type === 'bind')
			.map((m) => ({ type: m.Type, source: m.Source ?? '', target: m.Target, readOnly: !!m.ReadOnly })),
		networks: nets.map((n) => n.Target),
		constraints: (tt.Placement?.Constraints ?? []).join('\n'),
		restartCondition: rp.Condition ?? 'any',
		restartDelay: formatDuration(rp.Delay),
		restartMaxAttempts: rp.MaxAttempts ? String(rp.MaxAttempts) : '',
		restartWindow: formatDuration(rp.Window),
		updateParallelism: uc.Parallelism != null ? String(uc.Parallelism) : '1',
		updateDelay: formatDuration(uc.Delay),
		updateFailureAction: uc.FailureAction ?? 'pause',
		updateOrder: uc.Order ?? 'stop-first',
		limitCpus: tt.Resources?.Limits?.NanoCPUs ? String(tt.Resources.Limits.NanoCPUs / 1e9) : '',
		limitMemory: formatMemory(tt.Resources?.Limits?.MemoryBytes),
		reserveCpus: tt.Resources?.Reservations?.NanoCPUs ? String(tt.Resources.Reservations.NanoCPUs / 1e9) : '',
		reserveMemory: formatMemory(tt.Resources?.Reservations?.MemoryBytes)
	};
}

// ---------------------------------------------------------------------------
// Configs, secrets and webhooks

export const OBJECT_NAME = /^[a-zA-Z0-9](?:[a-zA-Z0-9_.-]{0,63})$/;

export function objectNameProblem(name: string): string | null {
	if (!name.trim()) return 'Give it a name.';
	if (!OBJECT_NAME.test(name.trim())) return 'Use up to 64 letters, digits, “_”, “.” or “-”, starting with a letter or digit.';
	return null;
}

/** UTF-8 text → base64 (the Engine's `Data` encoding). */
export function toBase64(text: string): string {
	const bytes = new TextEncoder().encode(text);
	let bin = '';
	for (let i = 0; i < bytes.length; i += 0x8000) bin += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
	return btoa(bin);
}

/** base64 → UTF-8 text (invalid bytes replaced). */
export function fromBase64(data: string): string {
	const bin = atob(data);
	const bytes = new Uint8Array(bin.length);
	for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
	return new TextDecoder().decode(bytes);
}

/** URL that redeploys a service when POSTed to (optionally with a new image tag). */
export function serviceWebhookUrl(origin: string, token: string, tag?: string): string {
	const url = `${origin.replace(/\/+$/, '')}/api/webhooks/${token}`;
	return tag?.trim() ? `${url}?tag=${encodeURIComponent(tag.trim())}` : url;
}
