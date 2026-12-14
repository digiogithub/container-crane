// CPU and memory usage from metrics-server (`metrics.k8s.io/v1beta1`): quantity parsing,
// a rolling-window sample store with per-namespace/application/cluster sums, and LTTB
// downsampling. Pure (no DOM, no fetch): it runs inside the metrics worker and in tests.

/** Decimal and binary suffixes of Kubernetes quantities. */
const SUFFIX: Record<string, number> = {
	n: 1e-9,
	u: 1e-6,
	m: 1e-3,
	'': 1,
	k: 1e3,
	M: 1e6,
	G: 1e9,
	T: 1e12,
	P: 1e15,
	E: 1e18,
	Ki: 2 ** 10,
	Mi: 2 ** 20,
	Gi: 2 ** 30,
	Ti: 2 ** 40,
	Pi: 2 ** 50,
	Ei: 2 ** 60
};

const QUANTITY = /^([+-]?(?:\d+\.?\d*|\.\d+))(?:([eE][+-]?\d+)|(Ki|Mi|Gi|Ti|Pi|Ei|n|u|m|k|M|G|T|P|E)?)$/;

/**
 * Value of a Kubernetes quantity in base units: cores for CPU (`250m` → 0.25,
 * `1234567n` → 0.001234567), bytes for memory (`128Mi` → 134217728, `1G` → 1e9).
 * Returns NaN for anything that is not a quantity.
 */
export function parseQuantity(q: string | number | null | undefined): number {
	if (typeof q === 'number') return q;
	if (typeof q !== 'string') return Number.NaN;
	const m = QUANTITY.exec(q.trim());
	if (!m) return Number.NaN;
	const n = Number(m[1]);
	if (m[2]) return n * 10 ** Number(m[2].slice(1));
	return n * (SUFFIX[m[3] ?? ''] ?? 1);
}

/** `0.25` → `250m`, `1.5` → `1.50` cores (as `kubectl top` shows them). */
export function formatCores(cores: number): string {
	if (!Number.isFinite(cores)) return '—';
	if (cores < 1) return `${Math.round(cores * 1000)}m`;
	return `${cores.toFixed(cores < 10 ? 2 : 1)}`;
}

/** `134217728` → `128Mi` (binary units, as Kubernetes shows memory). */
export function formatMemory(bytes: number): string {
	if (!Number.isFinite(bytes)) return '—';
	const units = ['', 'Ki', 'Mi', 'Gi', 'Ti', 'Pi'];
	let v = bytes;
	let i = 0;
	while (Math.abs(v) >= 1024 && i < units.length - 1) {
		v /= 1024;
		i++;
	}
	return `${v >= 100 || i === 0 ? Math.round(v) : v.toFixed(1)}${units[i]}`;
}

/** Smallest "nice" bound ≥ `x` (1, 2, 2.5, 5 × 10ⁿ; with `base` 1024, nice within the binary unit). */
export function niceCeil(x: number, base: 10 | 1024 = 10): number {
	if (!(x > 0)) return 0;
	let unit = 1;
	if (base === 1024) while (x / unit >= 1024) unit *= 1024;
	const v = x / unit;
	const mag = 10 ** Math.floor(Math.log10(v));
	const step = [1, 2, 2.5, 5, 10].find((s) => s * mag >= v * (1 - 1e-12)) ?? 10;
	return step * mag * unit;
}

// --- metrics-server objects ------------------------------------------------------------

export interface Usage {
	cpu?: string;
	memory?: string;
}

interface MetricsMeta {
	name: string;
	namespace?: string;
	labels?: Record<string, string>;
}

export interface NodeMetrics {
	metadata: MetricsMeta;
	timestamp?: string;
	window?: string;
	usage?: Usage;
}

export interface PodMetrics {
	metadata: MetricsMeta;
	timestamp?: string;
	window?: string;
	containers?: { name: string; usage?: Usage }[];
}

export interface MetricsList<T> {
	items?: T[];
}

// --- series ----------------------------------------------------------------------------

export type Metric = 'cpu' | 'mem';

/**
 * Series ids. Nodes: `node/<name>`; their sum: `cluster`. Pods: `pod/<ns>/<name>`,
 * containers: `container/<ns>/<pod>/<name>`; sums per namespace `ns/<ns>`, per
 * application `app/<ns>/<app>` and of a whole pod listing `pods/<scope>` (`scope` is
 * the namespace the listing covered, `` for all namespaces).
 */
export type SeriesKind = 'node' | 'cluster' | 'pod' | 'container' | 'ns' | 'app' | 'pods';

/** Sources of listings: node metrics, or pod metrics of a scope (see `ingestPods`). */
export const NODES_SOURCE = 'nodes';

export const seriesId = {
	node: (name: string) => `node/${name}`,
	cluster: () => 'cluster',
	pod: (ns: string, name: string) => `pod/${ns}/${name}`,
	container: (ns: string, pod: string, name: string) => `container/${ns}/${pod}/${name}`,
	ns: (ns: string) => `ns/${ns}`,
	app: (ns: string, app: string) => `app/${ns}/${app}`,
	pods: (scope: string) => `pods/${scope}`
};

export const kindOf = (id: string): SeriesKind => (id.split('/', 1)[0] as SeriesKind) ?? 'node';

/** Labels that name the application a pod belongs to, in order of preference. */
export const APP_LABELS = ['app.kubernetes.io/instance', 'app.kubernetes.io/name', 'app', 'k8s-app'];

export function appOf(labels: Record<string, string> | undefined): string | null {
	for (const l of APP_LABELS) if (labels?.[l]) return labels[l];
	return null;
}

/** Points of one series: times (ms since epoch) and values, same length. */
export interface Points {
	t: Float64Array;
	v: Float64Array;
}

export interface SeriesData {
	id: string;
	cpu: Points;
	mem: Points;
}

/** Last sample of a series that was present in the latest listing. */
export interface Latest {
	id: string;
	cpu: number;
	mem: number;
	/** Number of pods summed (aggregates only). */
	pods?: number;
}

/** Append-only samples of one metric, pruned to the window. */
class Ring {
	t: number[] = [];
	v: number[] = [];

	push(t: number, v: number): boolean {
		const n = this.t.length;
		if (n && t <= (this.t[n - 1] ?? 0)) return false;
		this.t.push(t);
		this.v.push(v);
		return true;
	}

	prune(cutoff: number): void {
		let i = 0;
		while (i < this.t.length && (this.t[i] ?? 0) < cutoff) i++;
		if (i) {
			this.t.splice(0, i);
			this.v.splice(0, i);
		}
	}

	get last(): number {
		return this.v.at(-1) ?? Number.NaN;
	}
}

interface Entry {
	cpu: Ring;
	mem: Ring;
	pods?: number;
}

export interface IngestSummary {
	/** Series that received a new sample. */
	added: number;
	/** Items in the listing. */
	items: number;
}

/**
 * Rolling window of usage samples. Each metrics item carries the time metrics-server
 * scraped it (`timestamp`): polling faster than its resolution adds nothing, so the
 * window holds one point per scrape. Sums take the newest timestamp of their members.
 */
export class MetricsStore {
	readonly windowMs: number;
	#series = new Map<string, Entry>();
	/** Ids present in the latest listing of each source (`nodes`, `pods/<scope>`). */
	#current = new Map<string, Set<string>>();

	constructor(windowMs = 15 * 60_000) {
		this.windowMs = windowMs;
	}

	reset(): void {
		this.#series.clear();
		this.#current.clear();
	}

	get size(): number {
		return this.#series.size;
	}

	#entry(id: string): Entry {
		let e = this.#series.get(id);
		if (!e) {
			e = { cpu: new Ring(), mem: new Ring() };
			this.#series.set(id, e);
		}
		return e;
	}

	#push(id: string, t: number, cpu: number, mem: number, pods?: number): number {
		const e = this.#entry(id);
		if (pods !== undefined) e.pods = pods;
		const a = e.cpu.push(t, Number.isFinite(cpu) ? cpu : 0);
		const b = e.mem.push(t, Number.isFinite(mem) ? mem : 0);
		return a || b ? 1 : 0;
	}

	#prune(now: number): void {
		const cutoff = now - this.windowMs;
		for (const [id, e] of this.#series) {
			e.cpu.prune(cutoff);
			e.mem.prune(cutoff);
			if (!e.cpu.t.length && !e.mem.t.length) this.#series.delete(id);
		}
	}

	/** Adds a `NodeMetricsList`; `now` bounds the window (and stands in for missing timestamps). */
	ingestNodes(list: MetricsList<NodeMetrics>, now: number): IngestSummary {
		const items = list.items ?? [];
		const ids = new Set<string>();
		let added = 0;
		let cpu = 0;
		let mem = 0;
		let newest = 0;
		for (const n of items) {
			const t = stamp(n.timestamp, now);
			const c = parseQuantity(n.usage?.cpu);
			const m = parseQuantity(n.usage?.memory);
			const id = seriesId.node(n.metadata.name);
			ids.add(id);
			added += this.#push(id, t, c, m);
			cpu += Number.isFinite(c) ? c : 0;
			mem += Number.isFinite(m) ? m : 0;
			newest = Math.max(newest, t);
		}
		if (items.length) {
			added += this.#push(seriesId.cluster(), newest, cpu, mem, items.length);
			ids.add(seriesId.cluster());
		}
		this.#current.set(NODES_SOURCE, ids);
		this.#prune(now);
		return { added, items: items.length };
	}

	/**
	 * Adds a `PodMetricsList` covering `scope` (a namespace, or `` for all namespaces the
	 * user can see). Namespace and application sums are complete for every namespace in
	 * the listing, whatever the scope. `sums: false` is for partial listings (one pod):
	 * only pod and container series are recorded.
	 */
	ingestPods(list: MetricsList<PodMetrics>, scope: string, now: number, sums = true): IngestSummary {
		const items = list.items ?? [];
		const ids = new Set<string>();
		const totals = new Map<string, { cpu: number; mem: number; t: number; pods: number }>();
		const add = (id: string, cpu: number, mem: number, t: number) => {
			if (!sums) return;
			const s = totals.get(id) ?? { cpu: 0, mem: 0, t: 0, pods: 0 };
			s.cpu += cpu;
			s.mem += mem;
			s.t = Math.max(s.t, t);
			s.pods++;
			totals.set(id, s);
		};
		let added = 0;
		for (const p of items) {
			const ns = p.metadata.namespace ?? '';
			const t = stamp(p.timestamp, now);
			let cpu = 0;
			let mem = 0;
			for (const c of p.containers ?? []) {
				const cc = finite(parseQuantity(c.usage?.cpu));
				const cm = finite(parseQuantity(c.usage?.memory));
				cpu += cc;
				mem += cm;
				const cid = seriesId.container(ns, p.metadata.name, c.name);
				ids.add(cid);
				added += this.#push(cid, t, cc, cm);
			}
			const id = seriesId.pod(ns, p.metadata.name);
			ids.add(id);
			added += this.#push(id, t, cpu, mem);
			add(seriesId.ns(ns), cpu, mem, t);
			add(seriesId.pods(scope), cpu, mem, t);
			const app = appOf(p.metadata.labels);
			if (app) add(seriesId.app(ns, app), cpu, mem, t);
		}
		if (!items.length && sums) totals.set(seriesId.pods(scope), { cpu: 0, mem: 0, t: now, pods: 0 });
		for (const [id, s] of totals) {
			ids.add(id);
			added += this.#push(id, s.t, s.cpu, s.mem, s.pods);
		}
		this.#current.set(seriesId.pods(scope), ids);
		this.#prune(now);
		return { added, items: items.length };
	}

	/** Points of `ids` (unknown ids give empty series), each downsampled to `maxPoints`. */
	series(ids: string[], maxPoints = 300): SeriesData[] {
		return ids.map((id) => {
			const e = this.#series.get(id);
			return {
				id,
				cpu: e ? lttb(e.cpu.t, e.cpu.v, maxPoints) : empty(),
				mem: e ? lttb(e.mem.t, e.mem.v, maxPoints) : empty()
			};
		});
	}

	/**
	 * Latest values of the series of `kind` present in the newest listing of `source`
	 * (`nodes`, or `pods/<scope>` as in {@link seriesId}; any source when omitted),
	 * optionally only those whose id starts with `prefix`. Sorted by CPU, highest first.
	 */
	latest(kind: SeriesKind, prefix = '', source?: string): Latest[] {
		const seen = new Set<string>();
		const sources = source === undefined ? [...this.#current.values()] : [this.#current.get(source) ?? new Set<string>()];
		for (const ids of sources) for (const id of ids) if (kindOf(id) === kind && id.startsWith(prefix)) seen.add(id);
		const out: Latest[] = [];
		for (const id of seen) {
			const e = this.#series.get(id);
			if (e) out.push({ id, cpu: e.cpu.last, mem: e.mem.last, ...(e.pods !== undefined ? { pods: e.pods } : {}) });
		}
		return out.sort((a, b) => b.cpu - a.cpu || a.id.localeCompare(b.id));
	}
}

const finite = (n: number) => (Number.isFinite(n) ? n : 0);
const empty = (): Points => ({ t: new Float64Array(0), v: new Float64Array(0) });

function stamp(ts: string | undefined, fallback: number): number {
	const t = ts ? Date.parse(ts) : Number.NaN;
	return Number.isFinite(t) ? t : fallback;
}

/**
 * Largest-Triangle-Three-Buckets downsampling: keeps the first and last points and, per
 * bucket, the point that best preserves the shape. Series at or under `threshold` points
 * are returned as they are.
 */
export function lttb(t: ArrayLike<number>, v: ArrayLike<number>, threshold: number): Points {
	const T = (i: number) => t[i] ?? 0;
	const V = (i: number) => v[i] ?? 0;
	const n = Math.min(t.length, v.length);
	if (threshold >= n || threshold < 3) return { t: Float64Array.from({ length: n }, (_, i) => T(i)), v: Float64Array.from({ length: n }, (_, i) => V(i)) };
	const ot = new Float64Array(threshold);
	const ov = new Float64Array(threshold);
	const every = (n - 2) / (threshold - 2);
	let a = 0;
	ot[0] = T(0);
	ov[0] = V(0);
	for (let i = 0; i < threshold - 2; i++) {
		// Average of the next bucket: the third vertex of the triangle.
		const nextStart = Math.floor((i + 1) * every) + 1;
		const nextEnd = Math.min(Math.floor((i + 2) * every) + 1, n);
		let avgT = 0;
		let avgV = 0;
		for (let j = nextStart; j < nextEnd; j++) {
			avgT += T(j);
			avgV += V(j);
		}
		const len = Math.max(nextEnd - nextStart, 1);
		avgT /= len;
		avgV /= len;
		const start = Math.floor(i * every) + 1;
		const end = Math.floor((i + 1) * every) + 1;
		let best = start;
		let area = -1;
		for (let j = start; j < end; j++) {
			const s = Math.abs((T(a) - avgT) * (V(j) - V(a)) - (T(a) - T(j)) * (avgV - V(a)));
			if (s > area) {
				area = s;
				best = j;
			}
		}
		ot[i + 1] = T(best);
		ov[i + 1] = V(best);
		a = best;
	}
	ot[threshold - 1] = T(n - 1);
	ov[threshold - 1] = V(n - 1);
	return { t: ot, v: ov };
}
