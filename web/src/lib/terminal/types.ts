/** Terminal engines (ADR 0005). `xterm` is the default; `ghostty` is experimental. */
export type TerminalEngine = 'xterm' | 'ghostty';

export interface TerminalTheme {
	foreground: string;
	background: string;
	cursor: string;
	selectionBackground: string;
}

export interface TerminalOptions {
	fontFamily?: string;
	fontSize?: number;
	scrollback?: number;
	theme?: TerminalTheme;
	/** Translate `\n` to `\r\n` (handy for log output, off for real PTYs). */
	convertEol?: boolean;
}

export interface Disposable {
	dispose(): void;
}

export interface SearchOptions {
	caseSensitive?: boolean;
	regex?: boolean;
}

/**
 * The engine-neutral surface the UI uses. Transport (websocket bytes, resize control
 * messages) lives outside the adapter.
 */
export interface TerminalAdapter {
	readonly engine: TerminalEngine;
	/** Whether `findNext`/`findPrevious` are supported (xterm only). */
	readonly supportsSearch: boolean;
	open(parent: HTMLElement): void;
	write(data: string | Uint8Array): void;
	onData(listener: (data: string) => void): Disposable;
	onResize(listener: (size: { cols: number; rows: number }) => void): Disposable;
	fit(): void;
	focus(): void;
	clear(): void;
	setTheme(theme: TerminalTheme): void;
	getSelection(): string;
	findNext(term: string, options?: SearchOptions): boolean;
	findPrevious(term: string, options?: SearchOptions): boolean;
	readonly cols: number;
	readonly rows: number;
	dispose(): void;
}

export const DEFAULT_FONT = 'ui-monospace, "JetBrains Mono", "Cascadia Code", Menlo, Consolas, monospace';

export const DARK_TERMINAL_THEME: TerminalTheme = {
	foreground: '#e2e8f0',
	background: '#0b1220',
	cursor: '#5eead4',
	selectionBackground: '#134e4a'
};

export const LIGHT_TERMINAL_THEME: TerminalTheme = {
	foreground: '#1e293b',
	background: '#f8fafc',
	cursor: '#0f766e',
	selectionBackground: '#99f6e4'
};
