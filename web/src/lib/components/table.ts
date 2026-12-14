export type SortDirection = 'asc' | 'desc';

export interface Column<T> {
	id: string;
	header: string;
	/** Value used for sorting and filtering. */
	value: (row: T) => string | number | boolean | null | undefined;
	/** Display text; defaults to `String(value)`. */
	format?: (row: T) => string;
	/** CSS grid track, e.g. `1fr`, `120px`. Default `1fr`. */
	width?: string;
	align?: 'start' | 'end';
	sortable?: boolean;
	/** Exclude from the text filter. */
	filterable?: boolean;
}

export interface SortState {
	column: string;
	direction: SortDirection;
}

const collator = new Intl.Collator(undefined, { numeric: true, sensitivity: 'base' });

function compareValues(a: unknown, b: unknown): number {
	if (a == null || a === '') return b == null || b === '' ? 0 : 1;
	if (b == null || b === '') return -1;
	if (typeof a === 'number' && typeof b === 'number') return a - b;
	if (typeof a === 'boolean' && typeof b === 'boolean') return Number(a) - Number(b);
	return collator.compare(String(a), String(b));
}

/** Returns a sorted copy (stable; empty values last in both directions). */
export function sortRows<T>(rows: readonly T[], columns: readonly Column<T>[], sort: SortState | null): T[] {
	const column = sort && columns.find((c) => c.id === sort.column);
	if (!sort || !column) return rows.slice();
	const dir = sort.direction === 'asc' ? 1 : -1;
	const keyed = rows.map((row, i) => ({ row, i, v: column.value(row) }));
	keyed.sort((x, y) => {
		const emptyX = x.v == null || x.v === '';
		const emptyY = y.v == null || y.v === '';
		if (emptyX !== emptyY) return emptyX ? 1 : -1;
		return compareValues(x.v, y.v) * dir || x.i - y.i;
	});
	return keyed.map((k) => k.row);
}

/**
 * Case-insensitive filter over the filterable columns. Whitespace-separated terms
 * must all match (in any column).
 */
export function filterRows<T>(rows: readonly T[], columns: readonly Column<T>[], query: string): T[] {
	const terms = query.toLowerCase().split(/\s+/).filter(Boolean);
	if (terms.length === 0) return rows.slice();
	const cols = columns.filter((c) => c.filterable !== false);
	return rows.filter((row) => {
		const haystack = cols.map((c) => String(c.format ? c.format(row) : (c.value(row) ?? ''))).join('\u0000').toLowerCase();
		return terms.every((t) => haystack.includes(t));
	});
}

/** Cycles none → asc → desc → none for the clicked column. */
export function nextSort(current: SortState | null, column: string): SortState | null {
	if (!current || current.column !== column) return { column, direction: 'asc' };
	return current.direction === 'asc' ? { column, direction: 'desc' } : null;
}
