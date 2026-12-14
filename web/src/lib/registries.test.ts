import { describe, expect, it } from 'vitest';
import { registryForm, registryPayload, registryProblem, registryTypeLabel } from './registries';

describe('registry helpers', () => {
	it('labels types', () => {
		expect(registryTypeLabel(6)).toBe('Docker Hub');
		expect(registryTypeLabel(99)).toBe('type 99');
	});

	it('validates the form', () => {
		const f = { ...registryForm(), name: 'r', url: 'registry.local:5000' };
		expect(registryProblem(f, true)).toBeNull();
		expect(registryProblem({ ...f, name: ' ' }, true)).toMatch(/name/);
		expect(registryProblem({ ...f, url: '' }, true)).toMatch(/address/);
		expect(registryProblem({ ...f, url: '', type: 6 }, true)).toBeNull();
		expect(registryProblem({ ...f, url: 'a b' }, true)).toMatch(/spaces/);
		expect(registryProblem({ ...f, auth: true, username: 'u' }, true)).toMatch(/password/);
		expect(registryProblem({ ...f, auth: true, username: 'u' }, false, true)).toBeNull();
		expect(registryProblem({ ...f, auth: true, username: 'u' }, false, false)).toMatch(/password/);
	});

	it('omits an empty password and credentials without authentication', () => {
		const f = {
			name: ' r ',
			type: 8 as const,
			url: 'ghcr.io',
			auth: true,
			username: 'u',
			password: ''
		};
		expect(registryPayload(f)).toEqual({
			Name: 'r',
			Type: 8,
			URL: 'ghcr.io',
			Authentication: true,
			Username: 'u'
		});
		expect(registryPayload({ ...f, password: 'p' }).Password).toBe('p');
		expect(registryPayload({ ...f, auth: false })).toEqual({
			Name: 'r',
			Type: 8,
			URL: 'ghcr.io',
			Authentication: false
		});
	});

	it('fills the form from a registry without the password', () => {
		expect(
			registryForm({
				Id: 1,
				Type: 6,
				Name: 'hub',
				URL: 'docker.io',
				BaseURL: '',
				Authentication: true,
				Username: 'me'
			})
		).toEqual({
			name: 'hub',
			type: 6,
			url: 'docker.io',
			auth: true,
			username: 'me',
			password: ''
		});
	});
});
