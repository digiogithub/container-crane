import { describe, expect, it } from 'vitest';
import { buildEvent, buildProblems, buildQuery, builtIdFromLog, emptyBuildOptions, imageRefProblem, type BuildOptions } from './image-build';
import { kvFromRecord, kvProblems, kvRecord, splitList } from './key-values';

const opts = (o: Partial<BuildOptions>): BuildOptions => ({ ...emptyBuildOptions(), ...o });

describe('image references', () => {
	it('accepts valid references', () => {
		for (const r of [
			'app',
			'app:1.0',
			'team/app:latest',
			'my_org/app',
			'registry.local:5000/team/app:v2.1-rc_1',
			'localhost/app',
			'localhost:5000/a/b/c',
			'ghcr.io/Org-Name/app'.toLowerCase(),
			'a.b-c__d/e'
		]) {
			expect(imageRefProblem(r), r).toBeNull();
		}
		expect(imageRefProblem('alpine@sha256:' + 'a'.repeat(64), { allowDigest: true })).toBeNull();
	});

	it('rejects invalid references', () => {
		expect(imageRefProblem('')).toMatch(/name/);
		expect(imageRefProblem('App:1')).toMatch(/lowercase/);
		expect(imageRefProblem('Team/app')).toMatch(/lowercase/);
		expect(imageRefProblem('app:')).toMatch(/not a valid/);
		expect(imageRefProblem('app:-bad')).toMatch(/not a valid/);
		expect(imageRefProblem('app:' + 'x'.repeat(129))).toMatch(/not a valid/);
		expect(imageRefProblem('-app')).toMatch(/not a valid/);
		expect(imageRefProblem('app name')).toMatch(/not a valid/);
		expect(imageRefProblem('app@sha256:' + 'a'.repeat(64))).toMatch(/digest/);
		expect(imageRefProblem('a'.repeat(256))).toMatch(/255/);
	});
});

describe('build options', () => {
	it('builds the query with repeated tags and JSON maps', () => {
		const q = new URLSearchParams(
			buildQuery(
				opts({
					tags: ['crane-ui-test/app:1', ' crane-ui-test/app:latest ', ''],
					buildArgs: [
						{ key: 'VERSION', value: '1.2' },
						{ key: '', value: '' }
					],
					labels: [{ key: 'org.example.team', value: 'core' }],
					target: 'runtime',
					noCache: true,
					pull: true,
					platform: 'linux/amd64',
					dockerfile: 'ignored/Dockerfile'
				}),
				'editor'
			)
		);
		expect(q.getAll('t')).toEqual(['crane-ui-test/app:1', 'crane-ui-test/app:latest']);
		expect(JSON.parse(q.get('buildargs')!)).toEqual({ VERSION: '1.2' });
		expect(JSON.parse(q.get('labels')!)).toEqual({ 'org.example.team': 'core' });
		expect(q.get('dockerfile')).toBe('Dockerfile');
		expect(q.get('target')).toBe('runtime');
		expect(q.get('nocache')).toBe('1');
		expect(q.get('pull')).toBe('1');
		expect(q.get('platform')).toBe('linux/amd64');
		expect(q.get('rm')).toBe('1');
		expect(q.get('forcerm')).toBe('1');
		expect(q.has('remote')).toBe(false);
	});

	it('omits empty options and passes remote and dockerfile path', () => {
		const q = new URLSearchParams(buildQuery(opts({ tags: ['x'], remote: ' https://github.com/org/repo.git#main:dir ', dockerfile: 'build/Dockerfile' }), 'url'));
		expect([...q.keys()].sort()).toEqual(['dockerfile', 'forcerm', 'remote', 'rm', 't']);
		expect(q.get('remote')).toBe('https://github.com/org/repo.git#main:dir');
		expect(q.get('dockerfile')).toBe('build/Dockerfile');
		const upload = new URLSearchParams(buildQuery(opts({ tags: [''] }), 'upload'));
		expect([...upload.keys()]).toEqual(['rm', 'forcerm']);
	});

	it('validates options', () => {
		expect(buildProblems(opts({ tags: ['ok:1'] }), 'editor')).toEqual([]);
		expect(buildProblems(opts({ tags: ['', ''] }), 'upload')).toEqual([]); // untagged build is allowed
		const p = buildProblems(
			opts({
				tags: ['Bad', 'ok', 'ok'],
				buildArgs: [{ key: '1X', value: '' }],
				labels: [
					{ key: 'a', value: '1' },
					{ key: 'a', value: '2' }
				],
				platform: 'amd64',
				target: 'two words',
				dockerfile: '../Dockerfile'
			}),
			'upload'
		);
		expect(p).toHaveLength(7);
		expect(buildProblems(opts({ remote: '' }), 'url')).toEqual(['Give the URL of a Git repository or a tar archive.']);
		expect(buildProblems(opts({ remote: 'ftp://x' }), 'url')[0]).toMatch(/must start/);
		expect(buildProblems(opts({ remote: 'git@github.com:org/repo.git' }), 'url')).toEqual([]);
	});
});

describe('build stream', () => {
	it('classifies messages', () => {
		expect(buildEvent({ stream: 'Step 1/2 : FROM alpine\n' })).toEqual({ kind: 'log', text: 'Step 1/2 : FROM alpine\n' });
		expect(buildEvent({ stream: '' })).toBeNull();
		expect(buildEvent({ aux: { ID: 'sha256:abc' } })).toEqual({ kind: 'image', id: 'sha256:abc' });
		expect(buildEvent({ aux: 'other' })).toBeNull();
		expect(buildEvent({ error: 'x', errorDetail: { message: 'The command returned a non-zero code: 1' } })).toEqual({
			kind: 'error',
			text: 'The command returned a non-zero code: 1'
		});
		expect(buildEvent({ status: 'Downloading', id: 'abc', progress: '[==> ]' })).toEqual({ kind: 'progress', id: 'abc', text: 'Downloading [==> ]' });
		expect(buildEvent({ status: 'Pulling from library/alpine' })).toEqual({ kind: 'log', text: 'Pulling from library/alpine\n' });
		expect(buildEvent({})).toBeNull();
		expect(builtIdFromLog('Step 3/3\nSuccessfully built 0123456789ab\n')).toBe('0123456789ab');
		expect(builtIdFromLog('nothing')).toBeNull();
	});
});

describe('key/value lists', () => {
	it('converts and validates', () => {
		expect(kvRecord([{ key: ' a ', value: '1' }, { key: '', value: 'x' }])).toEqual({ a: '1' });
		expect(kvFromRecord({ a: '1' })).toEqual([{ key: 'a', value: '1' }]);
		expect(kvFromRecord(null)).toEqual([]);
		expect(kvProblems([{ key: '', value: 'v' }, { key: 'a b', value: '' }, { key: 'k', value: '' }, { key: 'k', value: '' }, { key: '', value: '' }], 'Label')).toHaveLength(3);
		expect(splitList(' a, b\nc  d,,')).toEqual(['a', 'b', 'c', 'd']);
	});
});
