import { describe, expect, it } from 'vitest';
import { filenameFromDisposition, observeRestart } from './backup';
import { clearStackDraft, readStackDraft, setStackDraft, stackNameFrom } from './stack-draft';

describe('backup helpers', () => {
	it('reads the file name from Content-Disposition', () => {
		expect(filenameFromDisposition('attachment; filename=crane-backup-2026-12-14_10-00-00.tar.gz.enc', 'x')).toBe('crane-backup-2026-12-14_10-00-00.tar.gz.enc');
		expect(filenameFromDisposition('attachment; filename="a b.tar.gz"', 'x')).toBe('a b.tar.gz');
		expect(filenameFromDisposition("attachment; filename*=UTF-8''caf%C3%A9.tgz; filename=cafe.tgz", 'x')).toBe('café.tgz');
		expect(filenameFromDisposition('attachment; filename="../../etc/passwd"', 'x')).toBe('passwd');
		expect(filenameFromDisposition(null, 'backup.tar.gz')).toBe('backup.tar.gz');
		expect(filenameFromDisposition('attachment', 'backup.tar.gz')).toBe('backup.tar.gz');
	});

	it('detects that the server came back after a restart', () => {
		let w = { before: 'a', sawDown: false };
		let r = observeRestart(w, { ok: true, instanceId: 'a' });
		expect(r.back).toBe(false);
		r = observeRestart(r.watch, { ok: false });
		expect(r.back).toBe(false);
		r = observeRestart(r.watch, { ok: true, instanceId: 'a' });
		expect(r.back).toBe(true);
		w = { before: 'a', sawDown: false };
		expect(observeRestart(w, { ok: true, instanceId: 'b' }).back).toBe(true);
		expect(observeRestart({ before: null, sawDown: false }, { ok: true, instanceId: 'b' }).back).toBe(false);
	});
});

describe('stack drafts', () => {
	it('round-trips through storage and memory', () => {
		const map = new Map<string, string>();
		const store = { getItem: (k: string) => map.get(k) ?? null, setItem: (k: string, v: string) => void map.set(k, v), removeItem: (k: string) => void map.delete(k) };
		setStackDraft({ family: 'docker', name: 'web', file: 'services: {}', env: [{ name: 'A', value: '1' }], source: 'T' }, store);
		expect(readStackDraft(store)?.file).toBe('services: {}');
		expect(readStackDraft(undefined)?.name).toBe('web');
		clearStackDraft(store);
		expect(readStackDraft(store)).toBeNull();
		expect(stackNameFrom('My WordPress!')).toBe('my-wordpress');
	});
});
