import { describe, expect, it } from 'vitest';
import { cleanTarget, draftOf, emptyDraft, pendingBadge, pendingRuleLabel, providerLabel, providerNames, ruleBody, ruleLabel, validateRule, type RuleDraft } from './sso';

const d = (over: Partial<RuleDraft>): RuleDraft => ({ ...emptyDraft(), ...over });

describe('validateRule', () => {
	it('accepts domains and GitHub organisations', () => {
		expect(validateRule(d({ value: 'corp.com' }))).toBeNull();
		expect(validateRule(d({ value: ' @Corp.COM ' }))).toBeNull();
		expect(validateRule(d({ provider: 'github', value: 'corp.com' }))).toBeNull();
		expect(validateRule(d({ provider: 'github', kind: 'org', value: 'acme-inc' }))).toBeNull();
	});
	it('rejects what the server rejects', () => {
		expect(validateRule(d({ value: '' }))).toMatch(/domain/);
		expect(validateRule(d({ value: 'localhost' }))).toMatch(/domain/);
		expect(validateRule(d({ value: 'bad domain.com' }))).toMatch(/domain/);
		expect(validateRule(d({ value: 'a'.repeat(250) + '.com' }))).toMatch(/domain/);
		expect(validateRule(d({ provider: 'google', kind: 'org', value: 'acme' }))).toMatch(/GitHub only/);
		expect(validateRule(d({ provider: 'oidc', kind: 'org', value: 'acme' }))).toMatch(/GitHub only/);
		expect(validateRule(d({ provider: 'oidc', value: 'corp.com' }))).toBeNull();
		expect(validateRule(d({ provider: 'github', kind: 'org', value: '' }))).toMatch(/organisation/);
		expect(validateRule(d({ provider: 'github', kind: 'org', value: 'ac me' }))).toMatch(/letters/);
	});
});

describe('ruleBody', () => {
	it('sends exactly one of domain and org, cleaned', () => {
		expect(ruleBody(d({ value: '@Corp.com', teamId: 3, enabled: true }))).toEqual({ provider: 'google', domain: 'corp.com', org: null, team_id: 3, enabled: true });
		expect(ruleBody(d({ provider: 'github', kind: 'org', value: 'Acme' }))).toEqual({ provider: 'github', domain: null, org: 'acme', team_id: null, enabled: false });
	});
	it('round-trips through draftOf', () => {
		const rule = { id: 1, provider: 'github' as const, org: 'acme', domain: null, team_id: 2, enabled: true };
		expect(ruleBody(draftOf(rule))).toEqual({ provider: 'github', domain: null, org: 'acme', team_id: 2, enabled: true });
		expect(draftOf({ id: 2, provider: 'google', domain: 'x.io', enabled: false })).toEqual({ provider: 'google', kind: 'domain', value: 'x.io', teamId: null, enabled: false });
	});
});

describe('labels', () => {
	it('names providers and rules', () => {
		expect(providerLabel('github')).toBe('GitHub');
		expect(providerLabel('google')).toBe('Google');
		expect(providerLabel(null)).toBe('any');
		expect(providerLabel('oidc')).toBe('OpenID Connect');
		const names = providerNames([{ id: 'oidc', name: 'Keycloak' }, { id: 'github', name: null }]);
		expect(names).toEqual({ oidc: 'Keycloak' });
		expect(providerLabel('oidc', names)).toBe('Keycloak');
		expect(ruleLabel({ provider: 'oidc', domain: 'corp.com' }, names)).toBe('Keycloak, verified emails @corp.com');
		expect(ruleLabel({ provider: 'google', domain: 'corp.com' })).toBe('Google, verified emails @corp.com');
		expect(ruleLabel({ provider: 'github', org: 'acme' })).toBe('GitHub, members of the acme organisation');
	});
	it('falls back to the rule id for deleted rules', () => {
		expect(pendingRuleLabel([{ id: 1, provider: 'google', domain: 'a.com', enabled: true }], 1)).toBe('Google, verified emails @a.com');
		expect(pendingRuleLabel([], 7)).toBe('rule #7');
	});
	it('formats the tab badge', () => {
		expect(pendingBadge(0)).toBe('');
		expect(pendingBadge(3)).toBe('3');
		expect(pendingBadge(150)).toBe('99+');
	});
	it('cleans targets like the server', () => {
		expect(cleanTarget('  @@Acme ')).toBe('acme');
	});
});
