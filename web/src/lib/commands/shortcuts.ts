/**
 * Global keyboard shortcut registry.
 *
 * Key syntax: `mod+k` (Ctrl on Linux/Windows, Cmd on macOS), `shift+?`, `?`, `/`,
 * `escape`, and two-step sequences separated by a space: `g d`.
 */
export interface Shortcut {
	id: string;
	keys: string;
	description: string;
	group?: string;
	/** Also fire while focus is in an input/textarea/contenteditable. */
	allowInInput?: boolean;
	handler: (event: KeyboardEvent) => void;
}

/** The subset of `KeyboardEvent` the registry reads (eases testing). */
export type KeyLike = Pick<KeyboardEvent, 'key' | 'ctrlKey' | 'metaKey' | 'altKey' | 'shiftKey'> & {
	target?: EventTarget | null;
	preventDefault(): void;
};

interface Chord {
	key: string;
	mod: boolean;
	alt: boolean;
	shift: boolean | null;
}

const SEQUENCE_TIMEOUT_MS = 1000;

export function isMac(): boolean {
	return typeof navigator !== 'undefined' && /mac|iphone|ipad/i.test(navigator.platform || navigator.userAgent);
}

function parseChord(spec: string): Chord {
	const parts = spec.toLowerCase().split('+');
	const key = parts.pop() ?? '';
	const has = (m: string) => parts.includes(m);
	// Shift is implied by printable symbols such as `?`, so only enforce it when written.
	return { key, mod: has('mod') || has('ctrl') || has('meta'), alt: has('alt'), shift: has('shift') ? true : null };
}

export function parseKeys(keys: string): Chord[] {
	return keys.trim().split(/\s+/).map(parseChord);
}

function chordMatches(chord: Chord, e: KeyLike, mac: boolean): boolean {
	const mod = mac ? e.metaKey : e.ctrlKey;
	if (chord.mod !== mod) return false;
	if (!mac && e.metaKey) return false;
	if (mac && e.ctrlKey && !chord.mod) return false;
	if (chord.alt !== e.altKey) return false;
	if (chord.shift !== null && chord.shift !== e.shiftKey) return false;
	return e.key.toLowerCase() === chord.key;
}

/** Human-readable label for a key spec, e.g. `mod+k` → `Ctrl K` / `⌘ K`. */
export function formatKeys(keys: string, mac = isMac()): string {
	return parseKeys(keys)
		.map((c) => {
			const parts: string[] = [];
			if (c.mod) parts.push(mac ? '⌘' : 'Ctrl');
			if (c.alt) parts.push(mac ? '⌥' : 'Alt');
			if (c.shift) parts.push('Shift');
			parts.push(c.key.length === 1 ? c.key.toUpperCase() : c.key[0]!.toUpperCase() + c.key.slice(1));
			return parts.join(' ');
		})
		.join(' then ');
}

function isEditable(target: EventTarget | null | undefined): boolean {
	if (!target || typeof (target as HTMLElement).tagName !== 'string') return false;
	const el = target as HTMLElement;
	const tag = el.tagName.toLowerCase();
	return tag === 'input' || tag === 'textarea' || tag === 'select' || el.isContentEditable === true;
}

export class ShortcutRegistry {
	#shortcuts = new Map<string, { shortcut: Shortcut; chords: Chord[] }>();
	#pending: { chords: Chord[]; at: number } | null = null;
	#mac: boolean;
	#now: () => number;

	constructor(options: { mac?: boolean; now?: () => number } = {}) {
		this.#mac = options.mac ?? isMac();
		this.#now = options.now ?? (() => Date.now());
	}

	/** Registers a shortcut; returns a function that unregisters it. */
	register(shortcut: Shortcut): () => void {
		this.#shortcuts.set(shortcut.id, { shortcut, chords: parseKeys(shortcut.keys) });
		return () => {
			if (this.#shortcuts.get(shortcut.id)?.shortcut === shortcut) this.#shortcuts.delete(shortcut.id);
		};
	}

	list(): Shortcut[] {
		return [...this.#shortcuts.values()].map((s) => s.shortcut);
	}

	/** Dispatches a keydown. Returns `true` when a shortcut handled it. */
	handle(e: KeyLike): boolean {
		if (['shift', 'control', 'alt', 'meta'].includes(e.key.toLowerCase())) return false;
		const now = this.#now();
		const pending = this.#pending && now - this.#pending.at <= SEQUENCE_TIMEOUT_MS ? this.#pending.chords : [];
		this.#pending = null;
		if (pending.length > 0 && this.#dispatch(e, pending, now)) return true;
		// A key that does not continue the pending sequence is tried on its own.
		return this.#dispatch(e, [], now);
	}

	#dispatch(e: KeyLike, pending: Chord[], now: number): boolean {
		const editable = isEditable(e.target);
		const typed = pending.length;
		let startsSequence = false;
		for (const { shortcut, chords } of this.#shortcuts.values()) {
			if (editable && !shortcut.allowInInput) continue;
			if (chords.length <= typed) continue;
			if (!pending.every((c, i) => sameChord(c, chords[i]!))) continue;
			if (!chordMatches(chords[typed]!, e, this.#mac)) continue;
			if (chords.length === typed + 1) {
				e.preventDefault();
				shortcut.handler(e as KeyboardEvent);
				return true;
			}
			startsSequence = true;
		}
		if (startsSequence) {
			this.#pending = { chords: [...pending, parseChord(e.key.toLowerCase())], at: now };
			return true;
		}
		return false;
	}
}

function sameChord(a: Chord, b: Chord): boolean {
	return a.key === b.key && a.mod === b.mod && a.alt === b.alt;
}

/** The application-wide registry. */
export const shortcuts = new ShortcutRegistry();
