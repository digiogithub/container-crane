import { describe, expect, it } from 'vitest';
import { envFamily, envStatus, kindLabel, latestSnapshot, pickSelected, readSelected } from './environments';
import type { Endpoint } from '#lib/api/types.ts';

describe('environments helpers', () => {
	it('keeps a valid selection or falls back to the first environment', () => {
		const list = [{ id: 3 }, { id: 7 }];
		expect(pickSelected(list, 7)).toBe(7);
		expect(pickSelected(list, 9)).toBe(3);
		expect(pickSelected(list, null)).toBe(3);
		expect(pickSelected([], 3)).toBeNull();
	});

	it('groups kinds into families', () => {
		expect(envFamily('docker')).toBe('docker');
		expect(envFamily('kubernetes_kubeconfig')).toBe('kubernetes');
		expect(envFamily('kubernetes_local')).toBe('kubernetes');
		expect(envFamily('swarm_something')).toBe('other');
		expect(kindLabel('kubernetes_local')).toBe('Kubernetes (in-cluster)');
	});

	it('reads status and snapshots', () => {
		const ep = { Id: 1, Name: 'a', Type: 1, URL: '', Status: 2, Snapshots: [{ ImageCount: 1 }, { ImageCount: 2 }] } as Endpoint;
		expect(envStatus(ep)).toBe('down');
		expect(envStatus(undefined)).toBe('unknown');
		expect(latestSnapshot(ep)?.ImageCount).toBe(2);
		expect(latestSnapshot({ ...ep, Snapshots: [] })).toBeUndefined();
	});

	it('parses the persisted selection defensively', () => {
		expect(readSelected({ getItem: () => '4' })).toBe(4);
		expect(readSelected({ getItem: () => 'x' })).toBeNull();
		expect(readSelected({ getItem: () => null })).toBeNull();
		expect(
			readSelected({
				getItem: () => {
					throw new Error('denied');
				}
			})
		).toBeNull();
	});
});
