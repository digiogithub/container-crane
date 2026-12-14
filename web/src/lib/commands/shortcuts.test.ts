import { describe, expect, it, vi } from 'vitest';
import { formatKeys, ShortcutRegistry, type KeyLike } from './shortcuts';

function key(k: string, mods: Partial<KeyLike> = {}): KeyLike {
	return { key: k, ctrlKey: false, metaKey: false, altKey: false, shiftKey: false, preventDefault: vi.fn(), ...mods };
}

describe('ShortcutRegistry', () => {
	it('fires mod shortcuts with Ctrl on Linux and Cmd on macOS', () => {
		const linux = new ShortcutRegistry({ mac: false });
		const mac = new ShortcutRegistry({ mac: true });
		const a = vi.fn();
		const b = vi.fn();
		linux.register({ id: 'p', keys: 'mod+k', description: 'palette', handler: a });
		mac.register({ id: 'p', keys: 'mod+k', description: 'palette', handler: b });
		expect(linux.handle(key('k', { ctrlKey: true }))).toBe(true);
		expect(linux.handle(key('k', { metaKey: true }))).toBe(false);
		expect(mac.handle(key('k', { metaKey: true }))).toBe(true);
		expect(a).toHaveBeenCalledOnce();
		expect(b).toHaveBeenCalledOnce();
	});

	it('handles `?` regardless of shift', () => {
		const r = new ShortcutRegistry({ mac: false });
		const help = vi.fn();
		r.register({ id: 'help', keys: '?', description: 'help', handler: help });
		expect(r.handle(key('?', { shiftKey: true }))).toBe(true);
		expect(help).toHaveBeenCalledOnce();
	});

	it('supports two-step sequences within a timeout', () => {
		let now = 0;
		const r = new ShortcutRegistry({ mac: false, now: () => now });
		const go = vi.fn();
		r.register({ id: 'gd', keys: 'g d', description: 'dashboard', handler: go });
		expect(r.handle(key('g'))).toBe(true); // consumed as a sequence prefix
		now = 500;
		expect(r.handle(key('d'))).toBe(true);
		r.handle(key('g'));
		now = 5000;
		// timed out: `d` alone is not a shortcut
		expect(r.handle(key('d'))).toBe(false);
		expect(go).toHaveBeenCalledOnce();
	});

	it('falls back to single keys after an unfinished sequence', () => {
		const r = new ShortcutRegistry({ mac: false });
		const help = vi.fn();
		r.register({ id: 'gd', keys: 'g d', description: 'dashboard', handler: vi.fn() });
		r.register({ id: 'help', keys: '?', description: 'help', handler: help });
		r.handle(key('g'));
		expect(r.handle(key('?', { shiftKey: true }))).toBe(true);
		expect(help).toHaveBeenCalledOnce();
	});

	it('ignores shortcuts while typing unless allowed', () => {
		const r = new ShortcutRegistry({ mac: false });
		const plain = vi.fn();
		const global = vi.fn();
		r.register({ id: 'a', keys: '/', description: 'filter', handler: plain });
		r.register({ id: 'b', keys: 'mod+k', description: 'palette', allowInInput: true, handler: global });
		const input = { tagName: 'INPUT' } as unknown as EventTarget;
		r.handle(key('/', { target: input }));
		r.handle(key('k', { ctrlKey: true, target: input }));
		expect(plain).not.toHaveBeenCalled();
		expect(global).toHaveBeenCalledOnce();
	});

	it('unregisters', () => {
		const r = new ShortcutRegistry({ mac: false });
		const off = r.register({ id: 'x', keys: 'x', description: 'x', handler: vi.fn() });
		off();
		expect(r.list()).toHaveLength(0);
	});
});

describe('formatKeys', () => {
	it('renders platform labels', () => {
		expect(formatKeys('mod+k', false)).toBe('Ctrl K');
		expect(formatKeys('mod+k', true)).toBe('⌘ K');
		expect(formatKeys('g d', false)).toBe('G then D');
	});
});
