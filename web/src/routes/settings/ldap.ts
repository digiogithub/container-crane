import type { LdapSettings, LdapSettingsInput } from '#lib/api/types.ts';

/** LDAP settings as edited in the form (one user search, optional group search). */
export interface LdapDraft {
	enabled: boolean;
	/** One server URL per line. */
	urls: string;
	startTls: boolean;
	skipVerify: boolean;
	caCert: string;
	anonymous: boolean;
	readerDn: string;
	/** Empty keeps the stored password. */
	password: string;
	passwordSet: boolean;
	baseDn: string;
	filter: string;
	usernameAttribute: string;
	groupBaseDn: string;
	groupFilter: string;
	groupAttribute: string;
	autoCreate: boolean;
}

export const emptyLdapDraft = (): LdapDraft => ({
	enabled: false,
	urls: '',
	startTls: false,
	skipVerify: false,
	caCert: '',
	anonymous: false,
	readerDn: '',
	password: '',
	passwordSet: false,
	baseDn: '',
	filter: '(objectClass=inetOrgPerson)',
	usernameAttribute: 'uid',
	groupBaseDn: '',
	groupFilter: '(objectClass=groupOfNames)',
	groupAttribute: 'member',
	autoCreate: false
});

/** Draft from `GET /api/settings`. */
export function ldapDraftOf(method: number | undefined, s: LdapSettings | undefined): LdapDraft {
	const d = emptyLdapDraft();
	d.enabled = method === 2;
	if (!s) return d;
	const search = s.SearchSettings?.[0];
	const group = s.GroupSearchSettings?.[0];
	return {
		...d,
		urls: (s.URLs?.length ? s.URLs : s.URL ? [s.URL] : []).join('\n'),
		startTls: s.StartTLS,
		skipVerify: s.TLSConfig?.TLSSkipVerify ?? false,
		caCert: s.TLSConfig?.TLSCACert ?? '',
		anonymous: s.AnonymousMode,
		readerDn: s.ReaderDN,
		passwordSet: s.PasswordSet,
		baseDn: search?.BaseDN ?? '',
		filter: search ? search.Filter : d.filter,
		usernameAttribute: search?.UserNameAttribute || d.usernameAttribute,
		groupBaseDn: group?.GroupBaseDN ?? '',
		groupFilter: group ? group.GroupFilter : d.groupFilter,
		groupAttribute: group?.GroupAttribute || d.groupAttribute,
		autoCreate: s.AutoCreateUsers
	};
}

export const urlList = (urls: string): string[] =>
	urls
		.split(/[\n,]+/)
		.map((u) => u.trim())
		.filter(Boolean);

const ATTRIBUTE = /^[A-Za-z0-9.;-]+$/;

/** Validation mirroring the server: `null` when the draft can be saved (or tested), otherwise the message. */
export function validateLdap(d: LdapDraft): string | null {
	const urls = urlList(d.urls);
	if (!urls.length) return 'Give at least one server URL, e.g. ldap://ldap.example.com:389.';
	for (const u of urls) {
		if (!/^ldaps?:\/\/[^\s/]+/i.test(u)) return `${u}: use ldap://host:port or ldaps://host:port.`;
		if (d.startTls && /^ldaps:/i.test(u)) return 'StartTLS applies to ldap:// URLs, not ldaps://.';
	}
	if (!d.anonymous && !d.readerDn.trim()) return 'Give the reader DN (or use anonymous search).';
	if (!d.anonymous && !d.password && !d.passwordSet) return 'Give the reader password.';
	if (!d.baseDn.trim()) return 'Give the base DN where users are searched.';
	if (!ATTRIBUTE.test(d.usernameAttribute.trim())) return 'The username attribute is an attribute name, e.g. uid or sAMAccountName.';
	if (d.groupBaseDn.trim() && !ATTRIBUTE.test(d.groupAttribute.trim())) return 'The group membership attribute is an attribute name, e.g. member.';
	if (d.caCert.trim() && !d.caCert.includes('-----BEGIN CERTIFICATE-----')) return 'The CA certificate must be PEM text (-----BEGIN CERTIFICATE-----).';
	return null;
}

/** `LDAPSettings` body for `PUT /api/settings` and `POST /api/ldap/check`. */
export function ldapBody(d: LdapDraft): LdapSettingsInput {
	const body: LdapSettingsInput = {
		AnonymousMode: d.anonymous,
		ReaderDN: d.readerDn.trim(),
		URLs: urlList(d.urls),
		TLSConfig: {
			TLS: urlList(d.urls).some((u) => /^ldaps:/i.test(u)),
			TLSSkipVerify: d.skipVerify,
			TLSCACert: d.caCert.trim()
		},
		StartTLS: d.startTls,
		SearchSettings: [
			{
				BaseDN: d.baseDn.trim(),
				Filter: d.filter.trim(),
				UserNameAttribute: d.usernameAttribute.trim()
			}
		],
		GroupSearchSettings: d.groupBaseDn.trim()
			? [
					{
						GroupBaseDN: d.groupBaseDn.trim(),
						GroupFilter: d.groupFilter.trim(),
						GroupAttribute: d.groupAttribute.trim()
					}
				]
			: [],
		AutoCreateUsers: d.autoCreate
	};
	if (d.password) body.Password = d.password;
	return body;
}
