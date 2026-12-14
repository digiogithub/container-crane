import type { TerminalAdapter, TerminalEngine, TerminalOptions } from './types';

export * from './types';

/**
 * Creates a terminal with the chosen engine. Both engines are code-split so neither
 * lands in the main bundle; ghostty-web also loads its WASM here.
 */
export async function createTerminal(engine: TerminalEngine, options: TerminalOptions = {}): Promise<TerminalAdapter> {
	if (engine === 'ghostty') {
		const { GhosttyAdapter, initGhostty } = await import('./ghostty');
		await initGhostty();
		return new GhosttyAdapter(options);
	}
	const { XtermAdapter } = await import('./xterm');
	return new XtermAdapter(options);
}
