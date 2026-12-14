import { describe, expect, it } from 'vitest';
import { guardRedirect, isPublic, loginUrl, safeNext, ssoErrorMessage } from './guard';

const url = (s: string) => new URL(s, 'http://crane.test');

describe('guardRedirect', () => {
	it('waits while the session is loading', () => {
		expect(guardRedirect('loading', url('/docker/containers'))).toBeNull();
	});

	it('sends anonymous users to /login with the page to return to', () => {
		expect(guardRedirect('anonymous', url('/docker/containers?tab=logs'))).toBe('/login?next=%2Fdocker%2Fcontainers%3Ftab%3Dlogs');
		expect(guardRedirect('anonymous', url('/'))).toBe('/login');
		expect(guardRedirect('anonymous', url('/login?error=sso_denied'))).toBeNull();
	});

	it('sends signed-in users away from /login', () => {
		expect(guardRedirect('authenticated', url('/login'))).toBe('/');
		expect(guardRedirect('authenticated', url('/login?next=%2Fsettings%3Ftab%3Dkeys'))).toBe('/settings?tab=keys');
		expect(guardRedirect('authenticated', url('/environments'))).toBeNull();
	});
});

describe('safeNext', () => {
	it('only accepts same-origin paths', () => {
		expect(safeNext('/docker')).toBe('/docker');
		expect(safeNext('//evil.example')).toBe('/');
		expect(safeNext('/\\evil.example')).toBe('/');
		expect(safeNext('https://evil.example')).toBe('/');
		expect(safeNext('/login?next=/x')).toBe('/');
		expect(safeNext(null)).toBe('/');
	});
});

describe('helpers', () => {
	it('recognises public paths', () => {
		expect(isPublic('/login')).toBe(true);
		expect(isPublic('/loginx')).toBe(false);
		expect(loginUrl(url('/login'))).toBe('/login');
	});

	it('explains SSO errors', () => {
		expect(ssoErrorMessage(null)).toBeNull();
		expect(ssoErrorMessage('sso_denied')).toMatch(/allow-list/);
		expect(ssoErrorMessage('sso_pending')).toMatch(/approve/);
		expect(ssoErrorMessage('sso_failed')).toMatch(/failed/);
		expect(ssoErrorMessage('other')).toBeTruthy();
	});
});
