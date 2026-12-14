import { describe, expect, it } from 'vitest';
import { appOf, formatCores, formatMemory, lttb, MetricsStore, niceCeil, parseQuantity, seriesId, type NodeMetrics, type PodMetrics, type SeriesData } from './metrics';

describe('parseQuantity', () => {
	it('parses CPU quantities into cores', () => {
		expect(parseQuantity('250m')).toBeCloseTo(0.25);
		expect(parseQuantity('1234567n')).toBeCloseTo(0.001234567, 12);
		expect(parseQuantity('15u')).toBeCloseTo(0.000015, 12);
		expect(parseQuantity('2')).toBe(2);
		expect(parseQuantity('1.5')).toBe(1.5);
		expect(parseQuantity('.5')).toBe(0.5);
	});

	it('parses memory quantities into bytes', () => {
		expect(parseQuantity('128Mi')).toBe(128 * 1024 * 1024);
		expect(parseQuantity('1Gi')).toBe(2 ** 30);
		expect(parseQuantity('1G')).toBe(1e9);
		expect(parseQuantity('12345Ki')).toBe(12345 * 1024);
		expect(parseQuantity('100k')).toBe(100_000);
		expect(parseQuantity('1e3')).toBe(1000);
		expect(parseQuantity('1.5E2')).toBe(150);
		expect(parseQuantity('2Ti')).toBe(2 * 2 ** 40);
	});

	it('rejects what is not a quantity', () => {
		for (const q of ['', 'abc', '12Q', 'Mi', '1..2', '1 Mi', undefined, null]) expect(parseQuantity(q)).toBeNaN();
		expect(parseQuantity(' 1Mi ')).toBe(2 ** 20);
		expect(parseQuantity(42)).toBe(42);
	});
});

describe('formatting', () => {
	it('shows cores like kubectl top', () => {
		expect(formatCores(0.25)).toBe('250m');
		expect(formatCores(0)).toBe('0m');
		expect(formatCores(1.5)).toBe('1.50');
		expect(formatCores(12.34)).toBe('12.3');
		expect(formatCores(Number.NaN)).toBe('—');
	});

	it('shows memory in binary units', () => {
		expect(formatMemory(128 * 2 ** 20)).toBe('128Mi');
		expect(formatMemory(1.5 * 2 ** 30)).toBe('1.5Gi');
		expect(formatMemory(512)).toBe('512');
	});
});

describe('niceCeil', () => {
	it('rounds up to 1, 2, 2.5 or 5 times a power of ten', () => {
		expect(niceCeil(0.37)).toBeCloseTo(0.5);
		expect(niceCeil(0.012)).toBeCloseTo(0.02);
		expect(niceCeil(2)).toBe(2);
		expect(niceCeil(2.2)).toBe(2.5);
		expect(niceCeil(730)).toBe(1000);
		expect(niceCeil(0)).toBe(0);
	});

	it('stays within the binary unit for memory', () => {
		expect(niceCeil(300 * 2 ** 20, 1024)).toBe(500 * 2 ** 20);
		expect(niceCeil(1.3 * 2 ** 30, 1024)).toBe(2 * 2 ** 30);
		expect(niceCeil(900, 1024)).toBe(1000);
	});
});

describe('lttb', () => {
	it('keeps short series untouched', () => {
		const r = lttb([1, 2, 3], [5, 6, 7], 10);
		expect(Array.from(r.t)).toEqual([1, 2, 3]);
		expect(Array.from(r.v)).toEqual([5, 6, 7]);
	});

	it('downsamples to the threshold and keeps the ends and spikes', () => {
		const t = Array.from({ length: 1000 }, (_, i) => i);
		const v = t.map((i) => (i === 500 ? 100 : Math.sin(i / 50)));
		const r = lttb(t, v, 50);
		expect(r.t.length).toBe(50);
		expect(r.t[0]).toBe(0);
		expect(r.t[49]).toBe(999);
		expect(Array.from(r.v)).toContain(100);
		for (let i = 1; i < r.t.length; i++) expect(r.t[i]).toBeGreaterThan(r.t[i - 1]!);
	});
});

describe('appOf', () => {
	it('prefers the standard labels', () => {
		expect(appOf({ app: 'web', 'app.kubernetes.io/name': 'nginx' })).toBe('nginx');
		expect(appOf({ 'app.kubernetes.io/instance': 'rel', 'app.kubernetes.io/name': 'nginx' })).toBe('rel');
		expect(appOf({ 'k8s-app': 'kube-dns' })).toBe('kube-dns');
		expect(appOf({ other: 'x' })).toBeNull();
		expect(appOf(undefined)).toBeNull();
	});
});

const T0 = Date.parse('2026-12-14T10:00:00Z');
const iso = (ms: number) => new Date(ms).toISOString();

function nodes(t: number, usage: Record<string, [string, string]>): { items: NodeMetrics[] } {
	return { items: Object.entries(usage).map(([name, [cpu, memory]]) => ({ metadata: { name }, timestamp: iso(t), usage: { cpu, memory } })) };
}

function pod(ns: string, name: string, t: number, containers: Record<string, [string, string]>, labels?: Record<string, string>): PodMetrics {
	return { metadata: { name, namespace: ns, labels }, timestamp: iso(t), containers: Object.entries(containers).map(([n, [cpu, memory]]) => ({ name: n, usage: { cpu, memory } })) };
}

describe('MetricsStore', () => {
	it('records node samples and the cluster sum once per scrape', () => {
		const s = new MetricsStore();
		expect(s.ingestNodes(nodes(T0, { a: ['500m', '1Gi'], b: ['250m', '512Mi'] }), T0).added).toBe(3);
		// Same scrape polled again: nothing new.
		expect(s.ingestNodes(nodes(T0, { a: ['500m', '1Gi'], b: ['250m', '512Mi'] }), T0 + 5000).added).toBe(0);
		s.ingestNodes(nodes(T0 + 15_000, { a: ['1', '2Gi'], b: ['0', '512Mi'] }), T0 + 15_000);
		const [a, cluster] = s.series([seriesId.node('a'), seriesId.cluster()]) as [SeriesData, SeriesData];
		expect(Array.from(a.cpu.v)).toEqual([0.5, 1]);
		expect(Array.from(a.cpu.t)).toEqual([T0, T0 + 15_000]);
		expect(Array.from(cluster.cpu.v)).toEqual([0.75, 1]);
		expect(Array.from(cluster.mem.v)).toEqual([1.5 * 2 ** 30, 2.5 * 2 ** 30]);
		expect(s.latest('node').map((l) => l.id)).toEqual(['node/a', 'node/b']);
		expect(s.latest('cluster')[0]).toMatchObject({ cpu: 1, pods: 2 });
	});

	it('sums pods per namespace, application and listing', () => {
		const s = new MetricsStore();
		s.ingestPods(
			{
				items: [
					pod('web', 'web-1', T0, { nginx: ['100m', '64Mi'], sidecar: ['10m', '16Mi'] }, { app: 'web' }),
					pod('web', 'web-2', T0, { nginx: ['200m', '64Mi'] }, { app: 'web' }),
					pod('db', 'pg-0', T0 + 1000, { pg: ['300m', '256Mi'] })
				]
			},
			'',
			T0 + 2000
		);
		const latest = (k: Parameters<MetricsStore['latest']>[0]) => Object.fromEntries(s.latest(k).map((l) => [l.id, l]));
		expect(latest('pod')['pod/web/web-1']!.cpu).toBeCloseTo(0.11);
		expect(latest('container')['container/web/web-1/sidecar']!.mem).toBe(16 * 2 ** 20);
		expect(latest('ns')['ns/web']).toMatchObject({ pods: 2, mem: 144 * 2 ** 20 });
		expect(latest('ns')['ns/web']!.cpu).toBeCloseTo(0.31);
		expect(latest('ns')['ns/db']!.cpu).toBeCloseTo(0.3);
		expect(latest('app')['app/web/web']).toMatchObject({ pods: 2 });
		expect(Object.keys(latest('app'))).toEqual(['app/web/web']);
		expect(latest('pods')['pods/']).toMatchObject({ pods: 3 });
		expect(latest('pods')['pods/']!.cpu).toBeCloseTo(0.61);
		// Prefix filter and ordering by CPU.
		expect(s.latest('pod', 'pod/web/').map((l) => l.id)).toEqual(['pod/web/web-2', 'pod/web/web-1']);
	});

	it('drops pods that left the listing from latest but keeps their history in the window', () => {
		const s = new MetricsStore();
		s.ingestPods({ items: [pod('a', 'p1', T0, { c: ['1m', '1Mi'] }), pod('a', 'p2', T0, { c: ['2m', '1Mi'] })] }, 'a', T0);
		s.ingestPods({ items: [pod('a', 'p2', T0 + 15_000, { c: ['3m', '1Mi'] })] }, 'a', T0 + 15_000);
		expect(s.latest('pod').map((l) => l.id)).toEqual(['pod/a/p2']);
		expect(s.series(['pod/a/p1'])[0]!.cpu.v.length).toBe(1);
		expect(s.latest('pods')[0]).toMatchObject({ id: 'pods/a', pods: 1 });
	});

	it('records only pod and container series for partial listings', () => {
		const s = new MetricsStore();
		s.ingestPods({ items: [pod('a', 'p1', T0, { c: ['5m', '1Mi'] }, { app: 'x' })] }, 'a/p1', T0, false);
		expect(s.latest('pod').map((l) => l.id)).toEqual(['pod/a/p1']);
		expect(s.latest('container').map((l) => l.id)).toEqual(['container/a/p1/c']);
		expect(s.latest('ns')).toEqual([]);
		expect(s.latest('app')).toEqual([]);
		expect(s.latest('pods')).toEqual([]);
	});

	it('reports latest values per source', () => {
		const s = new MetricsStore();
		s.ingestPods({ items: [pod('a', 'p1', T0, { c: ['1m', '1Mi'] }), pod('b', 'p2', T0, { c: ['1m', '1Mi'] })] }, '', T0);
		s.ingestPods({ items: [pod('a', 'p1', T0, { c: ['1m', '1Mi'] })] }, 'a', T0);
		expect(s.latest('pod', '', seriesId.pods('a')).map((l) => l.id)).toEqual(['pod/a/p1']);
		expect(s.latest('pod', '', seriesId.pods('')).map((l) => l.id)).toEqual(['pod/a/p1', 'pod/b/p2']);
		expect(s.latest('pod', '', 'pods/unknown')).toEqual([]);
	});

	it('records an empty listing as zero usage', () => {
		const s = new MetricsStore();
		s.ingestPods({ items: [] }, 'empty', T0);
		expect(s.latest('pods')).toEqual([{ id: 'pods/empty', cpu: 0, mem: 0, pods: 0 }]);
	});

	it('prunes samples older than the window', () => {
		const s = new MetricsStore(60_000);
		s.ingestNodes(nodes(T0, { a: ['1', '1Gi'] }), T0);
		s.ingestNodes(nodes(T0 + 30_000, { a: ['2', '1Gi'] }), T0 + 30_000);
		s.ingestNodes(nodes(T0 + 90_000, { a: ['3', '1Gi'] }), T0 + 90_000);
		expect(Array.from(s.series(['node/a'])[0]!.cpu.v)).toEqual([2, 3]);
		s.ingestNodes({ items: [] }, T0 + 1_000_000);
		expect(s.size).toBe(0);
		expect(s.series(['node/a'])[0]!.cpu.v.length).toBe(0);
	});

	it('falls back to the poll time when an item has no timestamp and ignores bad quantities', () => {
		const s = new MetricsStore();
		s.ingestNodes({ items: [{ metadata: { name: 'x' }, usage: { cpu: 'bogus', memory: '1Ki' } }] }, T0);
		const [x] = s.series(['node/x']) as [SeriesData];
		expect(Array.from(x.cpu.t)).toEqual([T0]);
		expect(Array.from(x.cpu.v)).toEqual([0]);
		expect(Array.from(x.mem.v)).toEqual([1024]);
	});

	it('reset forgets everything', () => {
		const s = new MetricsStore();
		s.ingestNodes(nodes(T0, { a: ['1', '1Gi'] }), T0);
		s.reset();
		expect(s.size).toBe(0);
		expect(s.latest('node')).toEqual([]);
	});
});
