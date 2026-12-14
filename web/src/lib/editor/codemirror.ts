// CodeMirror 6 setup, loaded lazily by CodeEditor.svelte (kept out of the main bundle).
import { EditorState, type Extension } from '@codemirror/state';
import { EditorView, keymap, lineNumbers, highlightActiveLine, highlightActiveLineGutter, drawSelection } from '@codemirror/view';
import { defaultKeymap, history, historyKeymap, indentWithTab } from '@codemirror/commands';
import { bracketMatching, defaultHighlightStyle, foldGutter, indentOnInput, syntaxHighlighting } from '@codemirror/language';
import { yaml } from '@codemirror/lang-yaml';

export interface EditorHandle {
	view: EditorView;
	setValue(text: string): void;
	destroy(): void;
}

const theme = EditorView.theme({
	'&': { height: '100%', fontSize: '12.5px', backgroundColor: 'var(--bg-elevated)', color: 'var(--fg)' },
	'.cm-scroller': { fontFamily: 'var(--font-mono)' },
	'.cm-gutters': { backgroundColor: 'var(--bg-muted)', color: 'var(--fg-muted)', borderRight: '1px solid var(--border)' },
	'.cm-activeLine': { backgroundColor: 'color-mix(in srgb, var(--accent-soft) 35%, transparent)' },
	'.cm-activeLineGutter': { backgroundColor: 'var(--bg-hover)' },
	'&.cm-focused': { outline: 'none' },
	'.cm-cursor': { borderLeftColor: 'var(--fg)' }
});

export function createEditor(parent: HTMLElement, doc: string, options: { readOnly: boolean; onChange: (text: string) => void; label: string; language?: 'yaml' | 'plain' }): EditorHandle {
	const extensions: Extension[] = [
		lineNumbers(),
		foldGutter(),
		highlightActiveLineGutter(),
		highlightActiveLine(),
		drawSelection(),
		history(),
		indentOnInput(),
		bracketMatching(),
		syntaxHighlighting(defaultHighlightStyle, { fallback: true }),
		options.language === 'plain' ? [] : yaml(),
		keymap.of([...defaultKeymap, ...historyKeymap, indentWithTab]),
		EditorState.tabSize.of(2),
		EditorState.readOnly.of(options.readOnly),
		EditorView.editable.of(!options.readOnly),
		EditorView.contentAttributes.of({ 'aria-label': options.label }),
		theme,
		EditorView.updateListener.of((u) => {
			if (u.docChanged) options.onChange(u.state.doc.toString());
		})
	];
	const view = new EditorView({ parent, state: EditorState.create({ doc, extensions }) });
	return {
		view,
		setValue(text) {
			if (text === view.state.doc.toString()) return;
			view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: text } });
		},
		destroy: () => view.destroy()
	};
}
