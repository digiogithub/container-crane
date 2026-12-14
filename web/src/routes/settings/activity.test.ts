import { describe, expect, it } from 'vitest';
import { mergeActivity } from './activity';

const e = (id: number) => ({ id, ts: id, username: 'u', action: 'a', target: 't', environment_id: null, result: 'ok' });

describe('mergeActivity', () => {
	it('appends older entries without duplicates', () => {
		expect(mergeActivity([e(9), e(8)], [e(8), e(7)]).map((x) => x.id)).toEqual([9, 8, 7]);
	});
});
