import { FitAddon, init, Terminal } from 'ghostty-web';
import { DEFAULT_FONT, type Disposable, type TerminalAdapter, type TerminalOptions, type TerminalTheme } from './types';

let ready: Promise<void> | null = null;

/** Loads the ghostty-vt WASM once per page. */
export function initGhostty(): Promise<void> {
	ready ??= init();
	return ready;
}

/**
 * ghostty-web implementation (experimental, ADR 0005). Call {@link initGhostty}
 * before constructing. No search addon: callers fall back to the log viewer search.
 */
export class GhosttyAdapter implements TerminalAdapter {
	readonly engine = 'ghostty' as const;
	readonly supportsSearch = false;
	#term: Terminal;
	#fit = new FitAddon();

	constructor(options: TerminalOptions = {}) {
		this.#term = new Terminal({
			fontFamily: options.fontFamily ?? DEFAULT_FONT,
			fontSize: options.fontSize ?? 13,
			scrollback: options.scrollback ?? 10_000,
			convertEol: options.convertEol ?? false,
			cursorBlink: true,
			theme: options.theme
		});
		this.#term.loadAddon(this.#fit);
	}

	open(parent: HTMLElement): void {
		this.#term.open(parent);
		this.fit();
	}

	write(data: string | Uint8Array): void {
		// ghostty-web 0.4 throws on empty writes (upstream issue #199).
		if (data.length === 0) return;
		this.#term.write(data);
	}

	onData(listener: (data: string) => void): Disposable {
		return this.#term.onData(listener);
	}

	onResize(listener: (size: { cols: number; rows: number }) => void): Disposable {
		return this.#term.onResize(listener);
	}

	fit(): void {
		try {
			this.#fit.fit();
		} catch {
			// not attached or zero-sized: ignore
		}
	}

	focus(): void {
		this.#term.focus();
	}

	clear(): void {
		this.#term.clear();
	}

	setTheme(theme: TerminalTheme): void {
		this.#term.options.theme = theme;
	}

	getSelection(): string {
		return this.#term.getSelection();
	}

	findNext(): boolean {
		return false;
	}

	findPrevious(): boolean {
		return false;
	}

	get cols(): number {
		return this.#term.cols;
	}

	get rows(): number {
		return this.#term.rows;
	}

	dispose(): void {
		this.#term.dispose();
	}
}
