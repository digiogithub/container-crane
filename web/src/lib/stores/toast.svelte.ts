import {
	clearHistory,
	emptyHistory,
	lastId,
	markAllRead,
	newestFirst,
	parseHistory,
	pushHistory,
	serializeHistory,
	unreadCount,
	type HistoryState
} from './notifications.ts';

export type ToastKind = 'info' | 'success' | 'warn' | 'error';

export interface Toast {
	id: number;
	kind: ToastKind;
	text: string;
}

/** sessionStorage key of the notification history (per tab, survives reloads). */
const STORAGE_KEY = 'crane.notifications';

function loadHistory(): HistoryState {
	try {
		return typeof sessionStorage === 'undefined' ? emptyHistory() : parseHistory(sessionStorage.getItem(STORAGE_KEY));
	} catch {
		return emptyHistory();
	}
}

/** Transient notifications shown by `Toasts.svelte`, plus the history behind the top bar's bell. */
class Toasts {
	items = $state<Toast[]>([]);
	history = $state<HistoryState>(loadHistory());
	#seq = lastId(this.history);

	readonly unread = $derived(unreadCount(this.history));
	readonly recent = $derived(newestFirst(this.history));

	push(kind: ToastKind, text: string, ms = kind === 'error' || kind === 'warn' ? 8000 : 4000): number {
		// Collapse identical consecutive messages (e.g. several 403s at once).
		const last = this.items.at(-1);
		if (last && last.kind === kind && last.text === text) return last.id;
		const id = ++this.#seq;
		this.items = [...this.items, { id, kind, text }].slice(-5);
		this.#setHistory(pushHistory(this.history, { id, kind, text, time: Date.now() }));
		if (ms > 0) setTimeout(() => this.dismiss(id), ms);
		return id;
	}

	info = (text: string) => this.push('info', text);
	success = (text: string) => this.push('success', text);
	warn = (text: string) => this.push('warn', text);
	error = (text: string) => this.push('error', text);

	dismiss(id: number): void {
		this.items = this.items.filter((t) => t.id !== id);
	}

	markAllRead(): void {
		this.#setHistory(markAllRead(this.history));
	}

	clearHistory(): void {
		this.#setHistory(clearHistory(this.history));
	}

	#setHistory(next: HistoryState): void {
		this.history = next;
		try {
			if (typeof sessionStorage !== 'undefined') sessionStorage.setItem(STORAGE_KEY, serializeHistory(next));
		} catch {
			// Storage full or disabled: the in-memory history still works.
		}
	}
}

export const toasts = new Toasts();
