// The normaliser and line diff run in crane-wasm (native tests in
// crates/crane-wasm/src/manifest.rs); these tests go through the same binding the diff
// worker uses, then exercise the TypeScript views of the result.
import { beforeAll, describe, expect, it } from 'vitest';
import { initSync, manifestDiff, yamlToJson } from '#lib/wasm/pkg/crane_wasm.js';
import { changeStarts, diffStatus, diffSummary, nextChange, toSplit, type DiffRow, type LineDiff } from './manifest-diff.ts';

type Fs = { readFileSync(path: URL): Uint8Array };

beforeAll(() => {
	const fs = (globalThis as unknown as { process: { getBuiltinModule(name: string): Fs } }).process.getBuiltinModule('fs');
	initSync({ module: fs.readFileSync(new URL('./wasm/pkg/crane_wasm_bg.wasm', import.meta.url)) });
});

const diff = (left: unknown, right: unknown, context = 3): LineDiff => JSON.parse(manifestDiff(JSON.stringify(left), JSON.stringify(right), context)) as LineDiff;

const live = {
	apiVersion: 'apps/v1',
	kind: 'Deployment',
	metadata: {
		name: 'web',
		namespace: 'default',
		uid: 'abc',
		resourceVersion: '123',
		generation: 4,
		creationTimestamp: '2026-12-14T10:00:00Z',
		managedFields: [{ manager: 'kubectl' }],
		annotations: { 'kubectl.kubernetes.io/last-applied-configuration': '{}' }
	},
	spec: { replicas: 2, template: { spec: { containers: [{ name: 'web', image: 'nginx:1.26' }] } } },
	status: { readyReplicas: 2 }
};

describe('normalisation (WASM)', () => {
	it('ignores server-managed fields', () => {
		const clean = { apiVersion: 'apps/v1', kind: 'Deployment', metadata: { name: 'web', namespace: 'default' }, spec: live.spec };
		const d = diff(live, clean);
		expect(d.rows).toEqual([]);
		expect(diffStatus(d)).toBe('unchanged');
	});

	it('shows a real change with line numbers', () => {
		const next = structuredClone(live);
		next.spec.template.spec.containers[0]!.image = 'nginx:1.27';
		const d = diff(live, next);
		expect(d.added).toBe(1);
		expect(d.removed).toBe(1);
		expect(d.rows[0]?.k).toBe('h');
		const del = d.rows.find((r) => r.k === 'd')!;
		const add = d.rows.find((r) => r.k === 'a')!;
		expect(del.s).toContain('nginx:1.26');
		expect(add.s).toContain('nginx:1.27');
		expect(del.o).toBe(add.n);
		expect(diffSummary(d)).toBe('+1 −1');
		expect(diffStatus(d)).toBe('update');
	});

	it('marks new and deleted objects', () => {
		expect(diffStatus(diff(null, live))).toBe('create');
		expect(diffStatus(diff(live, null))).toBe('delete');
	});

	it('masks Secret values but shows which changed', () => {
		const a = { kind: 'Secret', metadata: { name: 's' }, data: { user: 'YQ==', pass: 'Yg==' } };
		const b = { kind: 'Secret', metadata: { name: 's' }, data: { user: 'YQ==', pass: 'Yw==' } };
		const d = diff(a, b, -1);
		const text = d.rows.map((r) => r.s).join('\n');
		expect(text).not.toContain('Yg==');
		expect(text).not.toContain('Yw==');
		expect(d.rows.find((r) => r.k === 'a')?.s).toContain('(hidden, changed)');
	});

	it('keeps every line with a negative context', () => {
		const next = structuredClone(live);
		next.spec.replicas = 3;
		const d = diff(live, next, -1);
		expect(d.rows.some((r) => r.k === 'h')).toBe(false);
		expect(d.rows.length).toBe(d.newLines + d.removed);
	});

	it('parses multi-document YAML', () => {
		expect(JSON.parse(yamlToJson('a: 1\n---\nb: [x]\n'))).toEqual([{ a: 1 }, { b: ['x'] }]);
		expect(() => yamlToJson('a: [1\n')).toThrow();
	});
});

const rows: DiffRow[] = [
	{ k: 'h', o: 0, n: 0, s: '@@ -1,4 +1,4 @@' },
	{ k: 'c', o: 1, n: 1, s: 'a' },
	{ k: 'd', o: 2, n: 0, s: 'b' },
	{ k: 'd', o: 3, n: 0, s: 'c' },
	{ k: 'a', o: 0, n: 2, s: 'B' },
	{ k: 'c', o: 4, n: 3, s: 'd' },
	{ k: 'a', o: 0, n: 4, s: 'e' }
];

describe('side by side', () => {
	it('pairs removed and added runs', () => {
		const s = toSplit(rows);
		expect(s[0]).toEqual({ hunk: '@@ -1,4 +1,4 @@' });
		expect(s[1]).toEqual({ left: { line: 1, text: 'a', kind: 'c' }, right: { line: 1, text: 'a', kind: 'c' } });
		expect(s[2]).toEqual({ left: { line: 2, text: 'b', kind: 'd' }, right: { line: 2, text: 'B', kind: 'a' } });
		expect(s[3]).toEqual({ left: { line: 3, text: 'c', kind: 'd' }, right: null });
		expect(s[5]).toEqual({ left: null, right: { line: 4, text: 'e', kind: 'a' } });
		expect(s).toHaveLength(6);
	});
});

describe('change navigation', () => {
	it('finds the start of each run of changes', () => {
		expect(changeStarts(rows)).toEqual([2, 6]);
		expect(changeStarts(toSplit(rows))).toEqual([2, 5]);
	});

	it('moves forwards and backwards with wrap-around', () => {
		const starts = [2, 6];
		expect(nextChange(starts, -1, 1)).toBe(2);
		expect(nextChange(starts, 2, 1)).toBe(6);
		expect(nextChange(starts, 6, 1)).toBe(2);
		expect(nextChange(starts, 6, -1)).toBe(2);
		expect(nextChange(starts, 2, -1)).toBe(6);
		expect(nextChange([], 0, 1)).toBe(-1);
	});
});
