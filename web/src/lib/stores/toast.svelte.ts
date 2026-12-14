export type ToastKind = 'info' | 'success' | 'warn' | 'error';

export interface Toast {
	id: number;
	kind: ToastKind;
	text: string;
}

/** Transient notifications shown by `Toasts.svelte`. */
class Toasts {
	items = $state<Toast[]>([]);
	#seq = 0;

	push(kind: ToastKind, text: string, ms = kind === 'error' || kind === 'warn' ? 8000 : 4000): number {
		// Collapse identical consecutive messages (e.g. several 403s at once).
		const last = this.items.at(-1);
		if (last && last.kind === kind && last.text === text) return last.id;
		const id = ++this.#seq;
		this.items = [...this.items, { id, kind, text }].slice(-5);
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
}

export const toasts = new Toasts();
