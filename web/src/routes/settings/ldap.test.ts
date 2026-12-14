import { describe, expect, it } from 'vitest';
import { emptyLdapDraft, ldapBody, ldapDraftOf, urlList, validateLdap, type LdapDraft } from './ldap';

const ok = (over: Partial<LdapDraft> = {}): LdapDraft => ({
	...emptyLdapDraft(),
	urls: 'ldap://dir:389',
	readerDn: 'cn=reader,dc=example,dc=org',
	password: 'pw',
	baseDn: 'ou=people,dc=example,dc=org',
	...over
});

describe('validateLdap', () => {
	it('accepts a complete draft', () => {
		expect(validateLdap(ok())).toBeNull();
		expect(validateLdap(ok({ password: '', passwordSet: true }))).toBeNull();
		expect(validateLdap(ok({ anonymous: true, readerDn: '', password: '' }))).toBeNull();
	});
	it('rejects what the server rejects', () => {
		expect(validateLdap(ok({ urls: '' }))).toMatch(/server URL/);
		expect(validateLdap(ok({ urls: 'http://dir' }))).toMatch(/ldap:\/\//);
		expect(validateLdap(ok({ urls: 'ldaps://dir:636', startTls: true }))).toMatch(/StartTLS/);
		expect(validateLdap(ok({ readerDn: ' ' }))).toMatch(/reader DN/);
		expect(validateLdap(ok({ password: '' }))).toMatch(/password/);
		expect(validateLdap(ok({ baseDn: '' }))).toMatch(/base DN/);
		expect(validateLdap(ok({ usernameAttribute: 'uid)(x=*' }))).toMatch(/attribute/);
		expect(validateLdap(ok({ caCert: 'junk' }))).toMatch(/PEM/);
	});
});

describe('ldapBody', () => {
	it('sends the password only when typed and the group search only when set', () => {
		const b = ldapBody(
			ok({
				password: '',
				passwordSet: true,
				urls: 'ldaps://a:636\nldaps://b:636'
			})
		);
		expect(b.Password).toBeUndefined();
		expect(b.URLs).toEqual(['ldaps://a:636', 'ldaps://b:636']);
		expect(b.TLSConfig.TLS).toBe(true);
		expect(b.GroupSearchSettings).toEqual([]);
		const g = ldapBody(ok({ groupBaseDn: 'ou=groups,dc=example,dc=org' }));
		expect(g.Password).toBe('pw');
		expect(g.GroupSearchSettings[0]).toEqual({
			GroupBaseDN: 'ou=groups,dc=example,dc=org',
			GroupFilter: '(objectClass=groupOfNames)',
			GroupAttribute: 'member'
		});
	});
	it('round-trips through the settings shape', () => {
		const d = ok({ groupBaseDn: 'ou=g', autoCreate: true, skipVerify: true });
		const b = ldapBody(d);
		const back = ldapDraftOf(2, {
			...b,
			URL: b.URLs[0] ?? '',
			ServerType: 0,
			PasswordSet: true
		});
		expect(back).toEqual({
			...d,
			enabled: true,
			password: '',
			passwordSet: true
		});
	});
	it('splits URLs on lines and commas', () => {
		expect(urlList(' ldap://a:389 ,\n\nldap://b:389 ')).toEqual(['ldap://a:389', 'ldap://b:389']);
	});
});
