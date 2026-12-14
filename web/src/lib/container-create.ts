// Container creation form: validation, Engine `ContainerCreate` body, and the reverse
// (form pre-filled from `GET /containers/{id}/json` for duplicate/edit).
import type { StackEnvVar } from './api/types';
import { imageRefProblem } from './image-build';
import { kvFromRecord, kvProblems, kvRecord, splitList, type KeyValue } from './key-values';
import { envProblems } from './stacks';

export type Protocol = 'tcp' | 'udp' | 'sctp';
export const PROTOCOLS: Protocol[] = ['tcp', 'udp', 'sctp'];

export interface PortRow {
	hostIp: string;
	/** Empty (random), a port or a range `9000-9010`. */
	hostPort: string;
	/** A port or a range `8000-8010`. */
	containerPort: string;
	protocol: Protocol;
}

export interface MountRow {
	type: 'volume' | 'bind';
	/** Volume name (empty: anonymous volume) or absolute host path. */
	source: string;
	/** Absolute path in the container. */
	target: string;
	readOnly: boolean;
}

export type RestartName = 'no' | 'always' | 'unless-stopped' | 'on-failure';
export const RESTART_POLICIES: RestartName[] = ['no', 'always', 'unless-stopped', 'on-failure'];

export const LOG_DRIVERS = ['json-file', 'local', 'journald', 'syslog', 'gelf', 'fluentd', 'awslogs', 'splunk', 'etwlogs', 'gcplogs', 'none'];

export interface ContainerForm {
	name: string;
	image: string;
	/** Pull the image (`POST /images/create`) before creating the container. */
	alwaysPull: boolean;
	/** Shell-like words or a JSON array; empty keeps the image default. */
	command: string;
	entrypoint: string;
	workingDir: string;
	user: string;
	env: StackEnvVar[];
	labels: KeyValue[];
	ports: PortRow[];
	publishAll: boolean;
	mounts: MountRow[];
	/** Network name or mode (`bridge`, `host`, `none`, `container:<id>`); empty = Engine default. */
	network: string;
	ipAddress: string;
	/** Comma/space separated. */
	aliases: string;
	restart: RestartName;
	maxRetries: string;
	/** Megabytes, or a number with unit (`512m`, `1.5g`). Empty = unlimited. */
	memory: string;
	memoryReservation: string;
	/** CPUs, e.g. `0.5`. */
	cpus: string;
	cpuShares: string;
	privileged: boolean;
	init: boolean;
	tty: boolean;
	interactive: boolean;
	hostname: string;
	domainname: string;
	dns: string;
	/** One `host:ip` per line (or comma separated). */
	extraHosts: string;
	capAdd: string;
	capDrop: string;
	/** One `/dev/host[:/dev/container[:rwm]]` per line. */
	devices: string;
	logDriver: string;
	logOptions: KeyValue[];
	/** Start the container once created. */
	start: boolean;
}

export function emptyContainerForm(): ContainerForm {
	return {
		name: '',
		image: '',
		alwaysPull: false,
		command: '',
		entrypoint: '',
		workingDir: '',
		user: '',
		env: [],
		labels: [],
		ports: [],
		publishAll: false,
		mounts: [],
		network: '',
		ipAddress: '',
		aliases: '',
		restart: 'no',
		maxRetries: '',
		memory: '',
		memoryReservation: '',
		cpus: '',
		cpuShares: '',
		privileged: false,
		init: false,
		tty: false,
		interactive: false,
		hostname: '',
		domainname: '',
		dns: '',
		extraHosts: '',
		capAdd: '',
		capDrop: '',
		devices: '',
		logDriver: '',
		logOptions: [],
		start: true
	};
}

// ---------------------------------------------------------------------------
// Command lines

/** Splits a command like a POSIX shell would (quotes, backslashes); a JSON array is taken as is. */
export function splitCommand(text: string): { args: string[]; error?: string } {
	const t = text.trim();
	if (!t) return { args: [] };
	if (t.startsWith('[')) {
		try {
			const parsed: unknown = JSON.parse(t);
			if (Array.isArray(parsed) && parsed.every((a) => typeof a === 'string')) return { args: parsed };
		} catch {
			// fall through to shell-like parsing
		}
	}
	const args: string[] = [];
	let cur = '';
	let inWord = false;
	let quote: '"' | "'" | null = null;
	for (let i = 0; i < t.length; i++) {
		const c = t[i]!;
		if (quote === "'") {
			if (c === "'") quote = null;
			else cur += c;
		} else if (quote === '"') {
			if (c === '"') quote = null;
			else if (c === '\\' && i + 1 < t.length && '"\\$`'.includes(t[i + 1]!)) cur += t[++i];
			else cur += c;
		} else if (c === "'" || c === '"') {
			quote = c;
			inWord = true;
		} else if (c === '\\') {
			if (i + 1 < t.length) cur += t[++i];
			inWord = true;
		} else if (/\s/.test(c)) {
			if (inWord) args.push(cur);
			cur = '';
			inWord = false;
		} else {
			cur += c;
			inWord = true;
		}
	}
	if (quote) return { args: [], error: `Unterminated ${quote === '"' ? 'double' : 'single'} quote.` };
	if (inWord) args.push(cur);
	return { args };
}

/** Inverse of `splitCommand`: quotes words that need it. */
export function joinCommand(args: string[] | null | undefined): string {
	return (args ?? [])
		.map((a) => {
			if (a !== '' && /^[A-Za-z0-9_@%+=:,./-]+$/.test(a)) return a;
			if (!a.includes("'")) return `'${a}'`;
			return `"${a.replace(/(["\\$`])/g, '\\$1')}"`;
		})
		.join(' ');
}

// ---------------------------------------------------------------------------
// Value parsing

const MIB = 1024 * 1024;
const UNITS: Record<string, number> = { b: 1, k: 1024, kb: 1024, m: MIB, mb: MIB, g: 1024 * MIB, gb: 1024 * MIB, t: 1024 * 1024 * MIB, tb: 1024 * 1024 * MIB };

/** Bytes from megabytes (`512`) or a number with unit (`256m`, `1.5g`, `1048576b`); 0 for empty, NaN if invalid. */
export function parseMemory(text: string): number {
	const t = text.trim().toLowerCase();
	if (!t) return 0;
	const m = /^(\d+(?:\.\d+)?)\s*([a-z]*)$/.exec(t);
	if (!m) return NaN;
	const unit = m[2] ? UNITS[m[2]] : MIB;
	if (!unit) return NaN;
	return Math.round(Number(m[1]) * unit);
}

/** Bytes → the form's megabyte text (empty for 0). */
export function formatMemory(bytes: number | null | undefined): string {
	if (!bytes) return '';
	const mb = bytes / MIB;
	return Number.isInteger(mb) ? String(mb) : `${bytes}b`;
}

/** `[first, last]` of `80` or `8000-8010`, or null when invalid. */
export function parsePortRange(text: string): [number, number] | null {
	const m = /^(\d{1,5})(?:-(\d{1,5}))?$/.exec(text.trim());
	if (!m) return null;
	const a = Number(m[1]);
	const b = m[2] ? Number(m[2]) : a;
	if (a < 1 || b > 65535 || b < a) return null;
	return [a, b];
}

const IPV4 = /^(25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)(\.(25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)){3}$/;
export const isIPv4 = (s: string) => IPV4.test(s);
export function isIPv6(s: string): boolean {
	if (!/^[0-9a-fA-F:.]+$/.test(s) || !s.includes(':')) return false;
	const dbl = s.split('::');
	if (dbl.length > 2) return false;
	const groups = s.split(':').filter(Boolean);
	const last = groups.at(-1) ?? '';
	const v4Tail = last.includes('.');
	if (v4Tail && !isIPv4(last)) return false;
	const hexGroups = v4Tail ? groups.slice(0, -1) : groups;
	if (!hexGroups.every((g) => /^[0-9a-fA-F]{1,4}$/.test(g))) return false;
	const count = hexGroups.length + (v4Tail ? 2 : 0);
	return dbl.length === 2 ? count < 8 : count === 8;
}
export const isIP = (s: string) => isIPv4(s) || isIPv6(s);

export const CONTAINER_NAME = /^\/?[a-zA-Z0-9][a-zA-Z0-9_.-]+$/;
const VOLUME_NAME = /^[a-zA-Z0-9][a-zA-Z0-9_.-]+$/;
const HOSTNAME = /^[a-zA-Z0-9]([a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?(\.[a-zA-Z0-9]([a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?)*$/;
const CAPABILITY = /^(CAP_)?[A-Z_]+$/;
const IMAGE_ID = /^(sha256:)?[0-9a-f]{12,64}$/;
/** Networks that do not accept fixed IPs or aliases. */
const BUILTIN_NETWORKS = new Set(['', 'default', 'bridge', 'host', 'none']);

// ---------------------------------------------------------------------------
// Engine body

export interface ContainerCreateBody {
	Image: string;
	Cmd?: string[];
	Entrypoint?: string[];
	WorkingDir?: string;
	User?: string;
	Env?: string[];
	Labels?: Record<string, string>;
	Tty?: boolean;
	OpenStdin?: boolean;
	Hostname?: string;
	Domainname?: string;
	ExposedPorts?: Record<string, Record<string, never>>;
	Volumes?: Record<string, Record<string, never>>;
	HostConfig: {
		Binds?: string[];
		PortBindings?: Record<string, { HostIp: string; HostPort: string }[]>;
		PublishAllPorts?: boolean;
		NetworkMode?: string;
		RestartPolicy: { Name: RestartName; MaximumRetryCount?: number };
		Memory?: number;
		MemoryReservation?: number;
		NanoCpus?: number;
		CpuShares?: number;
		Privileged?: boolean;
		Init?: boolean;
		Dns?: string[];
		ExtraHosts?: string[];
		CapAdd?: string[];
		CapDrop?: string[];
		Devices?: { PathOnHost: string; PathInContainer: string; CgroupPermissions: string }[];
		LogConfig?: { Type: string; Config: Record<string, string> };
	};
	NetworkingConfig?: {
		EndpointsConfig: Record<string, { IPAMConfig?: { IPv4Address?: string; IPv6Address?: string }; Aliases?: string[] }>;
	};
}

export interface CreateRequest {
	/** Problems that block the request; `body` is only set when empty. */
	problems: string[];
	name: string;
	body?: ContainerCreateBody;
}

function lines(text: string): string[] {
	return text
		.split(/[\n,]+/)
		.map((s) => s.trim())
		.filter(Boolean);
}

/** Validates the form and builds the `POST /containers/create` request. */
export function buildContainerCreate(f: ContainerForm): CreateRequest {
	const problems: string[] = [];
	const name = f.name.trim().replace(/^\//, '');
	if (name && !CONTAINER_NAME.test(name)) problems.push('The name must be at least 2 characters: letters, digits, “_”, “.”, “-”, starting with a letter or digit.');

	const image = f.image.trim();
	if (!image) problems.push('Choose an image.');
	else if (!IMAGE_ID.test(image)) {
		const p = imageRefProblem(image, { allowDigest: true });
		if (p) problems.push(p);
	}
	if (f.alwaysPull && IMAGE_ID.test(image)) problems.push('An image ID cannot be pulled: give a name:tag or turn off “Always pull”.');

	const cmd = splitCommand(f.command);
	if (cmd.error) problems.push(`Command: ${cmd.error}`);
	const entrypoint = splitCommand(f.entrypoint);
	if (entrypoint.error) problems.push(`Entrypoint: ${entrypoint.error}`);

	const env = f.env.filter((v) => v.name.trim() || v.value);
	problems.push(...envProblems(env));
	problems.push(...kvProblems(f.labels, 'Label'));

	const network = f.network.trim();
	const hostNet = network === 'host' || network.startsWith('container:');

	// Ports
	const exposed: Record<string, Record<string, never>> = {};
	const bindings: Record<string, { HostIp: string; HostPort: string }[]> = {};
	f.ports.forEach((p, i) => {
		const n = i + 1;
		if (!p.containerPort.trim() && !p.hostPort.trim() && !p.hostIp.trim()) return;
		const c = parsePortRange(p.containerPort);
		if (!c) return void problems.push(`Port ${n}: the container port must be a port or range within 1-65535.`);
		const hostText = p.hostPort.trim();
		const h = hostText ? parsePortRange(hostText) : null;
		if (hostText && !h) return void problems.push(`Port ${n}: the host port must be a port or range within 1-65535.`);
		const hostIp = p.hostIp.trim();
		if (hostIp && !isIP(hostIp)) return void problems.push(`Port ${n}: “${hostIp}” is not an IP address.`);
		if (!PROTOCOLS.includes(p.protocol)) return void problems.push(`Port ${n}: unknown protocol.`);
		const count = c[1] - c[0] + 1;
		if (count > 1 && h && h[1] - h[0] + 1 !== count) return void problems.push(`Port ${n}: the host and container ranges must have the same size.`);
		for (let k = 0; k < count; k++) {
			const key = `${c[0] + k}/${p.protocol}`;
			exposed[key] = {};
			const hostPort = !h ? '' : count > 1 ? String(h[0] + k) : hostText;
			(bindings[key] ??= []).push({ HostIp: hostIp, HostPort: hostPort });
		}
	});
	if (hostNet && (Object.keys(bindings).length || f.publishAll)) problems.push('Port mappings do not apply with host or container networking: remove them.');

	// Mounts
	const binds: string[] = [];
	const anonymous: Record<string, Record<string, never>> = {};
	const targets = new Set<string>();
	f.mounts.forEach((m, i) => {
		const n = i + 1;
		const target = m.target.trim();
		const source = m.source.trim();
		if (!target && !source) return;
		if (!target.startsWith('/')) return void problems.push(`Volume ${n}: the container path must be absolute.`);
		if (target.includes(':')) return void problems.push(`Volume ${n}: the container path cannot contain “:”.`);
		if (targets.has(target)) return void problems.push(`Volume ${n}: ${target} is mounted twice.`);
		targets.add(target);
		if (m.type === 'bind') {
			if (!source.startsWith('/')) return void problems.push(`Volume ${n}: the host path must be absolute.`);
			if (source.includes(':')) return void problems.push(`Volume ${n}: the host path cannot contain “:”.`);
		} else if (!source) {
			if (m.readOnly) return void problems.push(`Volume ${n}: an anonymous volume cannot be read-only; give it a name.`);
			anonymous[target] = {};
			return;
		} else if (!VOLUME_NAME.test(source)) return void problems.push(`Volume ${n}: “${source}” is not a valid volume name.`);
		binds.push(`${source}:${target}${m.readOnly ? ':ro' : ''}`);
	});

	// Network
	const ip = f.ipAddress.trim();
	const aliases = splitList(f.aliases);
	const endpoint: { IPAMConfig?: { IPv4Address?: string; IPv6Address?: string }; Aliases?: string[] } = {};
	if (ip || aliases.length) {
		if (BUILTIN_NETWORKS.has(network) || network.startsWith('container:')) problems.push('A fixed IP address and aliases need a user-defined network.');
		if (ip && !isIP(ip)) problems.push(`“${ip}” is not an IP address.`);
		if (ip) endpoint.IPAMConfig = isIPv4(ip) ? { IPv4Address: ip } : { IPv6Address: ip };
		if (aliases.length) endpoint.Aliases = aliases;
	}

	// Restart policy
	let maxRetries: number | undefined;
	if (!RESTART_POLICIES.includes(f.restart)) problems.push('Unknown restart policy.');
	if (f.restart === 'on-failure' && f.maxRetries.trim()) {
		maxRetries = Number(f.maxRetries.trim());
		if (!Number.isInteger(maxRetries) || maxRetries < 0) problems.push('Maximum retries must be a whole number (0 = unlimited).');
	}

	// Resources
	const memory = parseMemory(f.memory);
	const reservation = parseMemory(f.memoryReservation);
	if (Number.isNaN(memory)) problems.push('Memory limit: give megabytes, or a number with unit (e.g. 512m, 1.5g).');
	else if (memory && memory < 6 * MIB) problems.push('Memory limit: the minimum is 6 MB.');
	if (Number.isNaN(reservation)) problems.push('Memory reservation: give megabytes, or a number with unit (e.g. 256m).');
	else if (memory && reservation && reservation > memory) problems.push('The memory reservation cannot exceed the memory limit.');
	let nanoCpus = 0;
	if (f.cpus.trim()) {
		const cpus = Number(f.cpus.trim());
		if (!Number.isFinite(cpus) || cpus <= 0) problems.push('CPU limit must be a positive number of CPUs (e.g. 0.5).');
		else nanoCpus = Math.round(cpus * 1e9);
	}
	let cpuShares = 0;
	if (f.cpuShares.trim()) {
		cpuShares = Number(f.cpuShares.trim());
		if (!Number.isInteger(cpuShares) || cpuShares < 2 || cpuShares > 262144) problems.push('CPU shares must be a whole number between 2 and 262144 (default 1024).');
	}

	// Runtime
	const hostname = f.hostname.trim();
	if (hostname && (!HOSTNAME.test(hostname) || hostname.length > 253)) problems.push(`“${hostname}” is not a valid hostname.`);
	const domainname = f.domainname.trim();
	if (domainname && !HOSTNAME.test(domainname)) problems.push(`“${domainname}” is not a valid domain name.`);
	const dns = splitList(f.dns);
	for (const d of dns) if (!isIP(d)) problems.push(`DNS server “${d}” is not an IP address.`);
	const extraHosts: string[] = [];
	for (const entry of lines(f.extraHosts)) {
		const sep = entry.search(/[:=]/);
		const host = sep > 0 ? entry.slice(0, sep).trim() : '';
		const addr = sep > 0 ? entry.slice(sep + 1).trim() : '';
		if (!host || !HOSTNAME.test(host) || !(isIP(addr) || addr === 'host-gateway')) problems.push(`Extra host “${entry}” must be host:ip (or host:host-gateway).`);
		else extraHosts.push(`${host}:${addr}`);
	}
	const caps = (text: string, what: string) =>
		splitList(text).map((c) => {
			const up = c.toUpperCase();
			if (!CAPABILITY.test(up)) problems.push(`${what}: “${c}” is not a capability name.`);
			return up;
		});
	const capAdd = caps(f.capAdd, 'Capabilities to add');
	const capDrop = caps(f.capDrop, 'Capabilities to drop');
	const devices = lines(f.devices).map((d) => {
		const parts = d.split(':');
		let [onHost = '', inContainer = '', perms = 'rwm'] = parts;
		// `/dev/x:rwm` is host path + permissions.
		if (parts.length === 2 && /^[rwm]+$/.test(inContainer)) [inContainer, perms] = ['', inContainer];
		inContainer ||= onHost;
		if (parts.length > 3 || !onHost.startsWith('/') || !inContainer.startsWith('/') || !/^[rwm]+$/.test(perms)) {
			problems.push(`Device “${d}” must be /dev/host[:/dev/container][:rwm].`);
		}
		return { PathOnHost: onHost, PathInContainer: inContainer, CgroupPermissions: perms };
	});
	const logDriver = f.logDriver.trim();
	problems.push(...kvProblems(f.logOptions, 'Log option'));
	const logOptions = kvRecord(f.logOptions);
	if (!logDriver && Object.keys(logOptions).length) problems.push('Choose a logging driver to set log options.');

	if (problems.length) return { problems, name };

	const body: ContainerCreateBody = {
		Image: image,
		HostConfig: { RestartPolicy: { Name: f.restart } }
	};
	if (cmd.args.length) body.Cmd = cmd.args;
	if (entrypoint.args.length) body.Entrypoint = entrypoint.args;
	if (f.workingDir.trim()) body.WorkingDir = f.workingDir.trim();
	if (f.user.trim()) body.User = f.user.trim();
	if (env.length) body.Env = env.map((v) => `${v.name.trim()}=${v.value}`);
	const labels = kvRecord(f.labels);
	if (Object.keys(labels).length) body.Labels = labels;
	if (f.tty) body.Tty = true;
	if (f.interactive) body.OpenStdin = true;
	if (hostname) body.Hostname = hostname;
	if (domainname) body.Domainname = domainname;
	if (Object.keys(exposed).length) body.ExposedPorts = exposed;
	if (Object.keys(anonymous).length) body.Volumes = anonymous;
	const hc = body.HostConfig;
	if (binds.length) hc.Binds = binds;
	if (Object.keys(bindings).length) hc.PortBindings = bindings;
	if (f.publishAll) hc.PublishAllPorts = true;
	if (network) hc.NetworkMode = network;
	if (f.restart === 'on-failure' && maxRetries !== undefined) hc.RestartPolicy.MaximumRetryCount = maxRetries;
	if (memory) hc.Memory = memory;
	if (reservation) hc.MemoryReservation = reservation;
	if (nanoCpus) hc.NanoCpus = nanoCpus;
	if (cpuShares) hc.CpuShares = cpuShares;
	if (f.privileged) hc.Privileged = true;
	if (f.init) hc.Init = true;
	if (dns.length) hc.Dns = dns;
	if (extraHosts.length) hc.ExtraHosts = extraHosts;
	if (capAdd.length) hc.CapAdd = capAdd;
	if (capDrop.length) hc.CapDrop = capDrop;
	if (devices.length) hc.Devices = devices;
	if (logDriver) hc.LogConfig = { Type: logDriver, Config: logOptions };
	if (network && !BUILTIN_NETWORKS.has(network) && !network.startsWith('container:')) {
		body.NetworkingConfig = { EndpointsConfig: { [network]: endpoint } };
	}
	return { problems, name, body };
}

// ---------------------------------------------------------------------------
// Pre-filling from an existing container

/** The parts of `GET /containers/{id}/json` the form reads. */
export interface InspectForForm {
	Id: string;
	Name: string;
	Config: {
		Image: string;
		Cmd?: string[] | null;
		Entrypoint?: string[] | null;
		WorkingDir?: string;
		User?: string;
		Env?: string[] | null;
		Labels?: Record<string, string> | null;
		Tty?: boolean;
		OpenStdin?: boolean;
		Hostname?: string;
		Domainname?: string;
	};
	HostConfig: {
		PortBindings?: Record<string, { HostIp?: string; HostPort?: string }[] | null> | null;
		PublishAllPorts?: boolean;
		NetworkMode?: string;
		RestartPolicy?: { Name?: string; MaximumRetryCount?: number };
		Memory?: number;
		MemoryReservation?: number;
		NanoCpus?: number;
		CpuShares?: number;
		Privileged?: boolean;
		Init?: boolean | null;
		Dns?: string[] | null;
		ExtraHosts?: string[] | null;
		CapAdd?: string[] | null;
		CapDrop?: string[] | null;
		Devices?: { PathOnHost: string; PathInContainer: string; CgroupPermissions: string }[] | null;
		LogConfig?: { Type?: string; Config?: Record<string, string> | null };
		Tmpfs?: Record<string, string> | null;
	};
	NetworkSettings?: {
		Networks?: Record<string, { IPAMConfig?: { IPv4Address?: string; IPv6Address?: string } | null; Aliases?: string[] | null }> | null;
	};
	Mounts?: { Type: string; Name?: string; Source: string; Destination: string; RW: boolean }[] | null;
}

/** Image defaults (`GET /images/{name}/json` → `Config`) used to keep only overrides. */
export interface ImageDefaults {
	Cmd?: string[] | null;
	Entrypoint?: string[] | null;
	Env?: string[] | null;
	Labels?: Record<string, string> | null;
	WorkingDir?: string;
	User?: string;
	Volumes?: Record<string, unknown> | null;
}

const sameList = (a: string[] | null | undefined, b: string[] | null | undefined) => JSON.stringify(a ?? []) === JSON.stringify(b ?? []);
const ANON_VOLUME = /^[0-9a-f]{64}$/;
const ORCHESTRATOR_LABEL = /^com\.docker\.(compose|stack|swarm)\./;

/**
 * Form values reproducing a container. `duplicate` gives a new name, drops fixed IPs,
 * anonymous volumes and compose labels; `edit` keeps them (the original is replaced).
 * `notes` lists settings the form cannot carry over.
 */
export function formFromInspect(c: InspectForForm, mode: 'duplicate' | 'edit', image?: ImageDefaults | null): { form: ContainerForm; notes: string[] } {
	const f = emptyContainerForm();
	const notes: string[] = [];
	const cfg = c.Config;
	const hc = c.HostConfig;
	const name = c.Name.replace(/^\//, '');
	f.name = mode === 'edit' ? name : `${name}-copy`;
	f.image = cfg.Image;

	const imageEnv = new Set(image?.Env ?? []);
	f.env = (cfg.Env ?? [])
		.filter((e) => !imageEnv.has(e))
		.map((e) => {
			const eq = e.indexOf('=');
			return eq < 0 ? { name: e, value: '' } : { name: e.slice(0, eq), value: e.slice(eq + 1) };
		});
	const imageLabels = image?.Labels ?? {};
	f.labels = kvFromRecord(
		Object.fromEntries(Object.entries(cfg.Labels ?? {}).filter(([k, v]) => imageLabels[k] !== v && (mode === 'edit' || !ORCHESTRATOR_LABEL.test(k))))
	);
	if (mode === 'duplicate' && Object.keys(cfg.Labels ?? {}).some((k) => ORCHESTRATOR_LABEL.test(k))) notes.push('Compose/stack labels were left out: the copy is a standalone container.');

	const entrypointOverridden = !image || !sameList(cfg.Entrypoint, image.Entrypoint);
	if (entrypointOverridden && cfg.Entrypoint?.length) f.entrypoint = joinCommand(cfg.Entrypoint);
	if (!image || entrypointOverridden || !sameList(cfg.Cmd, image.Cmd)) f.command = joinCommand(cfg.Cmd);
	if (cfg.WorkingDir && cfg.WorkingDir !== image?.WorkingDir) f.workingDir = cfg.WorkingDir;
	if (cfg.User && cfg.User !== image?.User) f.user = cfg.User;
	f.tty = !!cfg.Tty;
	f.interactive = !!cfg.OpenStdin;
	if (cfg.Hostname && !c.Id.startsWith(cfg.Hostname)) f.hostname = cfg.Hostname;
	f.domainname = cfg.Domainname ?? '';

	for (const [key, binds] of Object.entries(hc.PortBindings ?? {})) {
		const [port = '', proto = 'tcp'] = key.split('/');
		for (const b of binds ?? [{}]) {
			f.ports.push({ hostIp: b.HostIp ?? '', hostPort: b.HostPort ?? '', containerPort: port, protocol: (PROTOCOLS.includes(proto as Protocol) ? proto : 'tcp') as Protocol });
		}
	}
	f.publishAll = !!hc.PublishAllPorts;

	const imageVolumes = new Set(Object.keys(image?.Volumes ?? {}));
	for (const m of c.Mounts ?? []) {
		if (m.Type === 'bind') f.mounts.push({ type: 'bind', source: m.Source, target: m.Destination, readOnly: !m.RW });
		else if (m.Type === 'volume') {
			const anon = !!m.Name && ANON_VOLUME.test(m.Name);
			if (anon && mode === 'duplicate') {
				if (!imageVolumes.has(m.Destination)) f.mounts.push({ type: 'volume', source: '', target: m.Destination, readOnly: false });
			} else f.mounts.push({ type: 'volume', source: m.Name ?? '', target: m.Destination, readOnly: !m.RW });
		} else notes.push(`The ${m.Type} mount at ${m.Destination} is not carried over.`);
	}
	if (hc.Tmpfs && Object.keys(hc.Tmpfs).length) notes.push('tmpfs mounts are not carried over.');

	const mode_ = hc.NetworkMode && hc.NetworkMode !== 'default' ? hc.NetworkMode : 'bridge';
	f.network = mode_;
	const nets = c.NetworkSettings?.Networks ?? {};
	const primary = nets[mode_];
	if (primary && !BUILTIN_NETWORKS.has(mode_)) {
		const ipam = primary.IPAMConfig;
		if (mode === 'edit') f.ipAddress = ipam?.IPv4Address || ipam?.IPv6Address || '';
		else if (ipam?.IPv4Address || ipam?.IPv6Address) notes.push('The fixed IP address was left out (it belongs to the original).');
		f.aliases = (primary.Aliases ?? []).filter((a) => a !== name && !c.Id.startsWith(a)).join(', ');
	}
	const others = Object.keys(nets).filter((n) => n !== mode_);
	if (others.length) notes.push(`Also connected to ${others.join(', ')}: only the primary network is carried over; connect the others afterwards.`);

	const restart = (hc.RestartPolicy?.Name || 'no') as RestartName;
	f.restart = RESTART_POLICIES.includes(restart) ? restart : 'no';
	if (f.restart === 'on-failure' && hc.RestartPolicy?.MaximumRetryCount) f.maxRetries = String(hc.RestartPolicy.MaximumRetryCount);
	f.memory = formatMemory(hc.Memory);
	f.memoryReservation = formatMemory(hc.MemoryReservation);
	f.cpus = hc.NanoCpus ? String(hc.NanoCpus / 1e9) : '';
	f.cpuShares = hc.CpuShares ? String(hc.CpuShares) : '';
	f.privileged = !!hc.Privileged;
	f.init = !!hc.Init;
	f.dns = (hc.Dns ?? []).join(', ');
	f.extraHosts = (hc.ExtraHosts ?? []).join('\n');
	f.capAdd = (hc.CapAdd ?? []).join(', ');
	f.capDrop = (hc.CapDrop ?? []).join(', ');
	f.devices = (hc.Devices ?? [])
		.map((d) => `${d.PathOnHost}${d.PathInContainer && d.PathInContainer !== d.PathOnHost ? `:${d.PathInContainer}` : ''}${d.CgroupPermissions && d.CgroupPermissions !== 'rwm' ? `:${d.CgroupPermissions}` : ''}`)
		.join('\n');
	f.logDriver = hc.LogConfig?.Type ?? '';
	f.logOptions = kvFromRecord(hc.LogConfig?.Config);
	f.start = true;
	return { form: f, notes };
}

/** Name for an original container set aside while its replacement is created. */
export function replacedName(name: string, now = new Date()): string {
	const p = (n: number) => String(n).padStart(2, '0');
	return `${name}-replaced-${now.getFullYear()}${p(now.getMonth() + 1)}${p(now.getDate())}${p(now.getHours())}${p(now.getMinutes())}${p(now.getSeconds())}`;
}

// ---------------------------------------------------------------------------
// Pre-fill from query parameters (app templates, links)

/** `[ip:][host:]container[/proto]` → a port row, or null. */
export function parsePortSpec(spec: string): PortRow | null {
	const [main, proto = 'tcp'] = spec.trim().split('/', 2) as [string, string?];
	if (!main || !PROTOCOLS.includes(proto as Protocol)) return null;
	const parts = main.split(':');
	if (parts.length > 3) return null;
	const containerPort = parts.pop()!;
	const hostPort = parts.pop() ?? '';
	const hostIp = parts.pop() ?? '';
	if (!/^\d+(-\d+)?$/.test(containerPort) || (hostPort && !/^\d+(-\d+)?$/.test(hostPort))) return null;
	return { hostIp, hostPort, containerPort, protocol: proto as Protocol };
}

/** `[source:]target[:ro]` → a mount row (absolute source: bind, other: named volume, none: anonymous). */
export function parseVolumeSpec(spec: string): MountRow | null {
	const parts = spec.trim().split(':');
	let readOnly = false;
	if (parts.length > 1 && (parts.at(-1) === 'ro' || parts.at(-1) === 'rw')) readOnly = parts.pop() === 'ro';
	if (parts.length > 2 || !parts.at(-1)?.startsWith('/')) return null;
	const target = parts.pop()!;
	const source = parts.pop() ?? '';
	return { type: source.startsWith('/') ? 'bind' : 'volume', source, target, readOnly };
}

/**
 * Applies `?image=&name=&env=K=V&port=&volume=&label=K=V&restart=&cmd=&network=&hostname=&privileged=1&tty=1`
 * (repeatable `env`, `port`, `volume`, `label`) to a new form. Returns the values it could not use.
 */
export function applyQueryPrefill(form: ContainerForm, params: Pick<URLSearchParams, 'get' | 'getAll'>): string[] {
	const ignored: string[] = [];
	const image = params.get('image');
	if (image) form.image = image;
	const name = params.get('name');
	if (name) form.name = name;
	for (const e of params.getAll('env')) {
		const i = e.indexOf('=');
		if (i > 0) form.env.push({ name: e.slice(0, i), value: e.slice(i + 1) });
		else if (e) form.env.push({ name: e, value: '' });
	}
	for (const l of params.getAll('label')) {
		const i = l.indexOf('=');
		if (i > 0) form.labels.push({ key: l.slice(0, i), value: l.slice(i + 1) });
		else if (l) ignored.push(`label ${l}`);
	}
	for (const p of params.getAll('port')) {
		const row = parsePortSpec(p);
		if (row) form.ports.push(row);
		else ignored.push(`port ${p}`);
	}
	for (const v of params.getAll('volume')) {
		const row = parseVolumeSpec(v);
		if (row) form.mounts.push(row);
		else ignored.push(`volume ${v}`);
	}
	const restart = params.get('restart');
	if (restart) {
		if (RESTART_POLICIES.includes(restart as RestartName)) form.restart = restart as RestartName;
		else ignored.push(`restart policy ${restart}`);
	}
	const cmd = params.get('cmd');
	if (cmd) form.command = cmd;
	const network = params.get('network');
	if (network) form.network = network;
	const hostname = params.get('hostname');
	if (hostname) form.hostname = hostname;
	if (params.get('privileged') === '1') form.privileged = true;
	if (params.get('tty') === '1') form.tty = form.interactive = true;
	return ignored;
}
