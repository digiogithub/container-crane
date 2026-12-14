import { Terminal } from '@xterm/xterm';
import { FitAddon } from '@xterm/addon-fit';
import { SearchAddon } from '@xterm/addon-search';
import { WebLinksAddon } from '@xterm/addon-web-links';
import '@xterm/xterm/css/xterm.css';
import { DEFAULT_FONT, type Disposable, type SearchOptions, type TerminalAdapter, type TerminalOptions, type TerminalTheme } from './types';

/** xterm.js 6 implementation (default engine). */
export class XtermAdapter implements TerminalAdapter {
	readonly engine = 'xterm' as const;
	readonly supportsSearch = true;
	#term: Terminal;
	#fit = new FitAddon();
	#search = new SearchAddon();

	constructor(options: TerminalOptions = {}) {
		this.#term = new Terminal({
			fontFamily: options.fontFamily ?? DEFAULT_FONT,
			fontSize: options.fontSize ?? 13,
			scrollback: options.scrollback ?? 10_000,
			convertEol: options.convertEol ?? false,
			allowProposedApi: true,
			cursorBlink: true,
			theme: options.theme
		});
		this.#term.loadAddon(this.#fit);
		this.#term.loadAddon(this.#search);
		this.#term.loadAddon(new WebLinksAddon((_event, uri) => window.open(uri, '_blank', 'noopener,noreferrer')));
	}

	open(parent: HTMLElement): void {
		this.#term.open(parent);
		this.fit();
	}

	write(data: string | Uint8Array): void {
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

	findNext(term: string, options: SearchOptions = {}): boolean {
		return this.#search.findNext(term, options);
	}

	findPrevious(term: string, options: SearchOptions = {}): boolean {
		return this.#search.findPrevious(term, options);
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
