import { describe, expect, it } from 'vitest';
import { clearStackDraft, readStackDraft, setStackDraft } from './stack-draft';

function memoryStore() {
	const map = new Map<string, string>();
	return {
		getItem: (k: string) => map.get(k) ?? null,
		setItem: (k: string, v: string) => void map.set(k, v),
		removeItem: (k: string) => void map.delete(k)
	};
}

describe('stack drafts', () => {
	it('keeps the Swarm flag of Docker drafts only', () => {
		const store = memoryStore();
		setStackDraft({ family: 'docker', swarm: true, name: 'app', file: 'services: {}', env: [], source: 'From template' }, store);
		expect(readStackDraft(store)).toMatchObject({ family: 'docker', swarm: true, name: 'app' });
		store.setItem('crane.stack-draft', JSON.stringify({ family: 'kubernetes', swarm: true, file: 'x' }));
		expect(readStackDraft(store)?.swarm).toBe(false);
		clearStackDraft(store);
		expect(readStackDraft(store)).toBeNull();
	});
});
