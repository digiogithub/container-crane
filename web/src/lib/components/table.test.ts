import { describe, expect, it } from 'vitest';
import { filterRows, nextSort, sortRows, type Column } from './table';

interface Row {
	name: string;
	cpu: number | null;
}

const columns: Column<Row>[] = [
	{ id: 'name', header: 'Name', value: (r) => r.name },
	{ id: 'cpu', header: 'CPU', value: (r) => r.cpu }
];
const rows: Row[] = [
	{ name: 'web-10', cpu: 3 },
	{ name: 'web-2', cpu: null },
	{ name: 'db', cpu: 12 }
];

describe('sortRows', () => {
	it('sorts strings naturally', () => {
		expect(sortRows(rows, columns, { column: 'name', direction: 'asc' }).map((r) => r.name)).toEqual(['db', 'web-2', 'web-10']);
	});

	it('sorts numbers descending with empty values last', () => {
		expect(sortRows(rows, columns, { column: 'cpu', direction: 'desc' }).map((r) => r.name)).toEqual(['db', 'web-10', 'web-2']);
		expect(sortRows(rows, columns, { column: 'cpu', direction: 'asc' }).map((r) => r.name)).toEqual(['web-10', 'db', 'web-2']);
	});

	it('returns a copy when unsorted', () => {
		const out = sortRows(rows, columns, null);
		expect(out).toEqual(rows);
		expect(out).not.toBe(rows);
	});
});

describe('filterRows', () => {
	it('matches all terms across columns', () => {
		expect(filterRows(rows, columns, 'WEB 3').map((r) => r.name)).toEqual(['web-10']);
		expect(filterRows(rows, columns, '  ')).toHaveLength(3);
	});
});

describe('nextSort', () => {
	it('cycles asc, desc, none', () => {
		const a = nextSort(null, 'name');
		const d = nextSort(a, 'name');
		expect(a?.direction).toBe('asc');
		expect(d?.direction).toBe('desc');
		expect(nextSort(d, 'name')).toBeNull();
		expect(nextSort(d, 'cpu')).toEqual({ column: 'cpu', direction: 'asc' });
	});
});
