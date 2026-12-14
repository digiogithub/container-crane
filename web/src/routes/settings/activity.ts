/** Appends an older page, dropping duplicates (entries are newest first, ids descending). */
export function mergeActivity<T extends { id: number }>(current: T[], older: T[]): T[] {
	const seen = new Set(current.map((a) => a.id));
	return [...current, ...older.filter((a) => !seen.has(a.id))];
}

export type ResultFilter = 'all' | 'success' | 'failure';

/** Filters of the activity and sign-in log views, as edited in the UI. */
export interface LogFilters {
	/** Exact username, '' for everyone. */
	user: string;
	/** Environment id, '' for every environment (activity only). */
	environment: string;
	/** `YYYY-MM-DD` (local day) or ''. */
	from: string;
	to: string;
	search: string;
	/** Sign-ins only. */
	result: ResultFilter;
}

export const emptyFilters = (): LogFilters => ({ user: '', environment: '', from: '', to: '', search: '', result: 'all' });

/** Unix seconds of the start (`end = false`) or last second (`end = true`) of a local `YYYY-MM-DD` day. */
export function dayBound(day: string, end: boolean): number | undefined {
	const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(day.trim());
	if (!m) return undefined;
	const d = end ? new Date(Number(m[1]), Number(m[2]) - 1, Number(m[3]) + 1) : new Date(Number(m[1]), Number(m[2]) - 1, Number(m[3]));
	const t = d.getTime();
	if (!Number.isFinite(t)) return undefined;
	return Math.floor(t / 1000) - (end ? 1 : 0);
}

/**
 * Query parameters for `GET /api/crane/activity` (`kind = 'activity'`) or
 * `/api/crane/auth-log` (`'auth'`). Empty filters are left out. The sign-in log has no
 * result parameter: the result filter becomes the search text when no text is given
 * (the view filters the rows by result as well).
 */
export function logQuery(f: LogFilters, kind: 'activity' | 'auth'): Record<string, string | number | undefined> {
	const q: Record<string, string | number | undefined> = {};
	if (f.user.trim()) q.user = f.user.trim();
	if (kind === 'activity' && /^\d+$/.test(f.environment)) q.environmentId = Number(f.environment);
	const since = dayBound(f.from, false);
	const until = dayBound(f.to, true);
	if (since !== undefined) q.since = since;
	if (until !== undefined) q.until = until;
	const search = f.search.trim();
	if (search) q.search = search;
	if (kind === 'auth' && f.result !== 'all') q.result = f.result;
	return q;
}

/** Stable string of a query (sorted keys), to compare and debounce filter changes. */
export function queryKey(q: Record<string, string | number | undefined>): string {
	const params = new URLSearchParams();
	for (const k of Object.keys(q).sort()) if (q[k] !== undefined) params.set(k, String(q[k]));
	return params.toString();
}

/** Whether a sign-in row matches the result filter. */
export const matchesResult = (result: string, filter: ResultFilter): boolean => filter === 'all' || result.toLowerCase() === filter;

/** Whether an activity action came through the MCP server (`POST (mcp)`). */
export const isMcpAction = (action: string): boolean => /\(mcp\)\s*$/i.test(action);

/** The HTTP method of an action, without the `(mcp)` marker. */
export const actionMethod = (action: string): string => action.replace(/\s*\(mcp\)\s*$/i, '');

/** Whether a log result is a failure: an HTTP status ≥ 400, or anything but `ok`/`success`/2xx/3xx. */
export function isFailedResult(result: string): boolean {
	const r = result.trim();
	if (/^\d{3}$/.test(r)) return Number(r) >= 400;
	return !/^(ok|success)$/i.test(r);
}

/**
 * Name to save an export under: the server's name (or `fallback`) stamped with the day
 * and the date range, e.g. `activity-2026-12-14.csv` or `activity-2026-12-01_2026-12-14.csv`.
 * Never a path.
 */
export function exportFileName(serverName: string | null | undefined, fallback: string, f: Pick<LogFilters, 'from' | 'to'>, today: Date): string {
	const base = (serverName ?? '').split(/[\\/]/).pop()?.trim() || fallback;
	const dot = base.lastIndexOf('.');
	const [stem, ext] = dot > 0 ? [base.slice(0, dot), base.slice(dot)] : [base, '.csv'];
	const iso = (d: Date) => `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
	const valid = (s: string) => (/^\d{4}-\d{2}-\d{2}$/.test(s) ? s : '');
	const from = valid(f.from);
	const to = valid(f.to);
	const range = from || to ? `${from || 'start'}_${to || iso(today)}` : iso(today);
	return `${stem}-${range}${ext}`;
}
