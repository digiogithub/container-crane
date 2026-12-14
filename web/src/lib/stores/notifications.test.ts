import { describe, expect, it } from 'vitest';
import {
	age,
	clearHistory,
	emptyHistory,
	isUnread,
	lastId,
	markAllRead,
	newestFirst,
	parseHistory,
	pushHistory,
	serializeHistory,
	unreadCount,
	type HistoryState
} from './notifications';

const entry = (id: number) => ({ id, kind: 'info' as const, text: `n${id}`, time: id * 1000 });

function filled(n: number, max?: number): HistoryState {
	let s = emptyHistory();
	for (let i = 1; i <= n; i++) s = pushHistory(s, entry(i), max);
	return s;
}

describe('notification history', () => {
	it('keeps the newest entries only', () => {
		const s = filled(60);
		expect(s.entries).toHaveLength(50);
		expect(s.entries[0]!.id).toBe(11);
		expect(newestFirst(s)[0]!.id).toBe(60);
		expect(filled(5, 3).entries.map((e) => e.id)).toEqual([3, 4, 5]);
	});

	it('counts unread entries and marks them read', () => {
		let s = filled(3);
		expect(unreadCount(s)).toBe(3);
		s = markAllRead(s);
		expect(unreadCount(s)).toBe(0);
		s = pushHistory(s, entry(4));
		expect(unreadCount(s)).toBe(1);
		expect(isUnread(s, s.entries.at(-1)!)).toBe(true);
		expect(isUnread(s, s.entries[0]!)).toBe(false);
	});

	it('clears without resurrecting old ids', () => {
		const s = clearHistory(filled(3));
		expect(s.entries).toEqual([]);
		expect(unreadCount(s)).toBe(0);
		expect(lastId(s)).toBe(3);
		expect(lastId(emptyHistory())).toBe(0);
	});

	it('round-trips through storage and rejects garbage', () => {
		const s = markAllRead(filled(2));
		expect(parseHistory(serializeHistory(s))).toEqual(s);
		expect(parseHistory(null)).toEqual(emptyHistory());
		expect(parseHistory('{')).toEqual(emptyHistory());
		expect(parseHistory('42')).toEqual(emptyHistory());
		const raw = JSON.stringify({ entries: [entry(2), { id: 'x' }, { ...entry(1), kind: 'nope' }, { ...entry(3), extra: true }], readUpTo: 'a' });
		expect(parseHistory(raw)).toEqual({ entries: [entry(2), entry(3)], readUpTo: 0 });
	});

	it('describes ages', () => {
		expect(age(0, 10_000)).toBe('just now');
		expect(age(0, 5 * 60_000)).toBe('5 min ago');
		expect(age(0, 2 * 3600_000)).toBe('2 h ago');
	});
});
