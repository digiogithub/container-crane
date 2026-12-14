import { describe, expect, it } from 'vitest';
import type { ResourceControl } from './api/types';
import { accessForm, accessMode, accessPayload, accessProblem, accessRights, ownershipLabel, stackResourceId } from './ownership';

const rc = (p: Partial<ResourceControl>): ResourceControl => ({
	Id: 1,
	ResourceId: '1_web',
	Type: 6,
	UserAccesses: [],
	TeamAccesses: [],
	Public: false,
	AdministratorsOnly: false,
	...p
});

describe('ownership', () => {
	it('describes controls', () => {
		expect(accessMode(null)).toBe('administrators');
		expect(accessMode(rc({ AdministratorsOnly: true }))).toBe('administrators');
		expect(accessMode(rc({ Public: true }))).toBe('public');
		const restricted = rc({ UserAccesses: [{ UserId: 2 }, { UserId: 9 }], TeamAccesses: [{ TeamId: 3 }] });
		expect(ownershipLabel(restricted, { users: new Map([[2, 'alice']]), teams: new Map([[3, 'ops']]) })).toBe('restricted: alice, user #9, team ops');
		expect(ownershipLabel(rc({}))).toBe('restricted');
		expect(stackResourceId(4, 'web')).toBe('4_web');
	});

	it('builds payloads from the form', () => {
		const f = accessForm(rc({ UserAccesses: [{ UserId: 2 }], TeamAccesses: [{ TeamId: 3 }] }));
		expect(f).toEqual({ mode: 'restricted', users: [2], teams: [3] });
		expect(accessPayload({ ...f, users: [2, 2] })).toEqual({ Public: false, AdministratorsOnly: false, Users: [2], Teams: [3] });
		expect(accessPayload({ ...f, mode: 'public' })).toEqual({ Public: true, AdministratorsOnly: false, Users: [2], Teams: [3] });
		expect(accessPayload({ ...f, mode: 'administrators' })).toEqual({ Public: false, AdministratorsOnly: true, Users: [], Teams: [] });
	});

	it('applies the non-administrator rules', () => {
		const admin = { id: 1, admin: true };
		const owner = { id: 2, admin: false };
		const mine = rc({ UserAccesses: [{ UserId: 2 }] });
		expect(accessRights(null, admin)).toEqual({ edit: true, adminsOnly: true, removeSelf: true });
		expect(accessRights(null, owner).edit).toBe(false);
		expect(accessRights(mine, owner)).toEqual({ edit: true, adminsOnly: false, removeSelf: false });
		expect(accessRights(rc({ Public: true }), owner).edit).toBe(false);
		expect(accessProblem({ mode: 'administrators', users: [], teams: [] }, owner)).toMatch(/administrators/);
		expect(accessProblem({ mode: 'restricted', users: [5], teams: [] }, owner)).toMatch(/yourself/);
		expect(accessProblem({ mode: 'restricted', users: [], teams: [] }, admin)).toMatch(/at least one/);
		expect(accessProblem({ mode: 'restricted', users: [2], teams: [] }, owner)).toBeNull();
		expect(accessProblem({ mode: 'public', users: [], teams: [] }, owner)).toBeNull();
	});
});
