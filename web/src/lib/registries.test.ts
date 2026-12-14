import { describe, expect, it } from 'vitest';
import { imageReference, registryForm, registryPayload, registryProblem, registryTypeLabel, sortTags } from './registries';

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

describe('registry browsing helpers', () => {
	it('sorts tags with latest and the newest versions first', () => {
		expect(sortTags(['edge', 'v1.9', 'latest', 'v1.10', 'alpine', '2'])).toEqual(['latest', 'v1.10', 'v1.9', '2', 'alpine', 'edge']);
	});
	it('builds pull references', () => {
		expect(imageReference('http://127.0.0.1:5000/', 'tools/alpine', '3')).toBe('127.0.0.1:5000/tools/alpine:3');
		expect(imageReference('docker.io', 'library/nginx', 'latest')).toBe('nginx:latest');
		expect(imageReference('ghcr.io', 'org/app', 'sha256:abc')).toBe('ghcr.io/org/app@sha256:abc');
	});
});

describe('ECR registries', () => {
	it('needs an ECR address and an access key', () => {
		const f = { ...registryForm(), name: 'ecr', type: 7 as const, url: 'registry.example.com', auth: true, username: 'AKIA', password: 'x' };
		expect(registryProblem(f, true)).toMatch(/ECR address/);
		expect(registryProblem({ ...f, url: '123456789012.dkr.ecr.eu-west-1.amazonaws.com' }, true)).toBeNull();
		expect(registryProblem({ ...f, url: '123456789012.dkr.ecr.eu-west-1.amazonaws.com', auth: false }, true)).toMatch(/access key/);
	});
});
