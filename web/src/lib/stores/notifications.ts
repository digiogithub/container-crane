// Pure helpers of the in-app notification history (the toasts shown so far).

export type NotificationKind = 'info' | 'success' | 'warn' | 'error';

export interface NotificationEntry {
	/** Increasing id (the toast's id). */
	id: number;
	kind: NotificationKind;
	text: string;
	/** Epoch milliseconds. */
	time: number;
}

/** Notifications kept per tab. */
export const HISTORY_MAX = 50;

export interface HistoryState {
	/** Oldest first. */
	entries: NotificationEntry[];
	/** Entries with an id above this are unread. */
	readUpTo: number;
}

export const emptyHistory = (): HistoryState => ({ entries: [], readUpTo: 0 });

/** Appends an entry, keeping the newest `max`. */
export function pushHistory(state: HistoryState, entry: NotificationEntry, max = HISTORY_MAX): HistoryState {
	return { ...state, entries: [...state.entries, entry].slice(-max) };
}

export const unreadCount = (state: HistoryState): number => state.entries.filter((e) => e.id > state.readUpTo).length;

export const isUnread = (state: HistoryState, entry: NotificationEntry): boolean => entry.id > state.readUpTo;

export function markAllRead(state: HistoryState): HistoryState {
	return { ...state, readUpTo: Math.max(state.readUpTo, ...state.entries.map((e) => e.id)) };
}

/** Empties the list; ids keep counting so cleared entries never come back as unread. */
export const clearHistory = (state: HistoryState): HistoryState => ({ entries: [], readUpTo: Math.max(state.readUpTo, ...state.entries.map((e) => e.id)) });

/** Newest first, for display. */
export const newestFirst = (state: HistoryState): NotificationEntry[] => [...state.entries].reverse();

/** Highest id seen, so a reloaded tab continues the sequence. */
export const lastId = (state: HistoryState): number => Math.max(state.readUpTo, ...state.entries.map((e) => e.id), 0);

const KINDS = new Set<string>(['info', 'success', 'warn', 'error']);

/** Reads a stored history, dropping anything malformed. */
export function parseHistory(raw: string | null | undefined, max = HISTORY_MAX): HistoryState {
	if (!raw) return emptyHistory();
	let v: unknown;
	try {
		v = JSON.parse(raw);
	} catch {
		return emptyHistory();
	}
	if (!v || typeof v !== 'object') return emptyHistory();
	const o = v as { entries?: unknown; readUpTo?: unknown };
	const entries = (Array.isArray(o.entries) ? o.entries : [])
		.filter(
			(e): e is NotificationEntry =>
				!!e &&
				typeof e === 'object' &&
				Number.isInteger((e as NotificationEntry).id) &&
				KINDS.has((e as NotificationEntry).kind) &&
				typeof (e as NotificationEntry).text === 'string' &&
				Number.isFinite((e as NotificationEntry).time)
		)
		.map(({ id, kind, text, time }) => ({ id, kind, text, time }))
		.sort((a, b) => a.id - b.id)
		.slice(-max);
	const readUpTo = typeof o.readUpTo === 'number' && Number.isFinite(o.readUpTo) ? o.readUpTo : 0;
	return { entries, readUpTo };
}

export const serializeHistory = (state: HistoryState): string => JSON.stringify(state);

/** Relative age for the panel: `just now`, `5 min ago`, `2 h ago`, else the local date and time. */
export function age(time: number, now: number): string {
	const s = Math.max(0, Math.round((now - time) / 1000));
	if (s < 45) return 'just now';
	if (s < 3600) return `${Math.max(1, Math.round(s / 60))} min ago`;
	if (s < 86_400) return `${Math.round(s / 3600)} h ago`;
	return new Date(time).toLocaleString();
}
