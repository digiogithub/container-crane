import { describe, expect, it } from 'vitest';
import {
	containerPrefillQuery,
	customTemplateFamily,
	filterTemplates,
	missingVariables,
	normalizeVariables,
	substituteVariables,
	templateCategories,
	templateEnvVars,
	variableDefaults,
	variableDefinitionProblems,
	variablesInContent
} from './templates';
import { applyQueryPrefill, emptyContainerForm, parsePortSpec, parseVolumeSpec } from './container-create';
import type { AppTemplate } from './api/templates';

const T = (t: Partial<AppTemplate>): AppTemplate => ({ id: 1, type: 1, title: 'x', ...t });

describe('template variables', () => {
	it('substitutes {{ name }} with any spacing and leaves the rest', () => {
		const file = 'image: app:{{ TAG }}\nport: {{PORT}}\nkeep: {{ OTHER }} {{  TAG  }}\nliteral: ${TAG}';
		expect(variablesInContent(file)).toEqual(['TAG', 'PORT', 'OTHER']);
		expect(substituteVariables(file, { TAG: '1.$&2', PORT: '80' })).toBe('image: app:1.$&2\nport: 80\nkeep: {{ OTHER }} 1.$&2\nliteral: ${TAG}');
	});

	it('normalizes and checks variables', () => {
		const vars = normalizeVariables([{ name: 'TAG', label: 'Tag', defaultValue: 'latest' }, { name: 'PORT' }, null, { label: 'no name' }]);
		expect(vars).toEqual([
			{ name: 'TAG', label: 'Tag', description: '', defaultValue: 'latest' },
			{ name: 'PORT', label: 'PORT', description: '', defaultValue: '' }
		]);
		expect(normalizeVariables(null)).toEqual([]);
		const values = variableDefaults(vars);
		expect(values).toEqual({ TAG: 'latest', PORT: '' });
		expect(missingVariables(vars, values)).toEqual(['PORT']);
		expect(variableDefinitionProblems([{ name: 'a b', label: 'x' }, { name: 'A', label: '' }, { name: 'A', label: 'y' }])).toEqual([
			'“a b” is not a valid variable name (letters, digits and “_”).',
			'Variable “A” needs a label.',
			'“A” is defined twice.'
		]);
	});
});

describe('app templates', () => {
	it('filters by words and category', () => {
		const list = [T({ title: 'Nginx', categories: ['webserver'], image: 'nginx:alpine' }), T({ title: 'Redis', description: 'cache', categories: ['database', ' cache '] })];
		expect(templateCategories(list)).toEqual(['cache', 'database', 'webserver']);
		expect(filterTemplates(list, 'alpine', '').map((t) => t.title)).toEqual(['Nginx']);
		expect(filterTemplates(list, '', 'cache').map((t) => t.title)).toEqual(['Redis']);
		expect(filterTemplates(list, 'nginx', 'cache')).toEqual([]);
	});

	it('maps custom template types to stack forms', () => {
		expect(customTemplateFamily(2)).toBe('docker');
		expect(customTemplateFamily(3)).toBe('kubernetes');
		expect(customTemplateFamily(1)).toBe('docker');
		expect(customTemplateFamily(9)).toBeNull();
	});

	it('pre-fills the container form through the query string', () => {
		const t = T({
			image: 'nginx:alpine',
			name: 'web',
			env: [
				{ name: 'MODE', default: 'prod' },
				{ name: 'SIZE', select: [{ text: 'S', value: 's' }, { text: 'M', value: 'm', default: true }] },
				{ name: 'EMPTY' }
			],
			ports: ['8080:80/tcp', '443/tcp', 'bad:port'],
			volumes: [{ container: '/data' }, { container: '/etc/conf', bind: '/srv/conf', readonly: true }],
			labels: [{ name: 'tier', value: 'front' }],
			restart_policy: 'unless-stopped',
			privileged: true
		});
		const params = new URLSearchParams(containerPrefillQuery(t));
		const form = emptyContainerForm();
		const ignored = applyQueryPrefill(form, params);
		expect(ignored).toEqual(['port bad:port']);
		expect(form.image).toBe('nginx:alpine');
		expect(form.name).toBe('web');
		expect(form.env).toEqual([
			{ name: 'MODE', value: 'prod' },
			{ name: 'SIZE', value: 'm' },
			{ name: 'EMPTY', value: '' }
		]);
		expect(form.ports).toEqual([
			{ hostIp: '', hostPort: '8080', containerPort: '80', protocol: 'tcp' },
			{ hostIp: '', hostPort: '', containerPort: '443', protocol: 'tcp' }
		]);
		expect(form.mounts).toEqual([
			{ type: 'volume', source: '', target: '/data', readOnly: false },
			{ type: 'bind', source: '/srv/conf', target: '/etc/conf', readOnly: true }
		]);
		expect(form.labels).toEqual([{ key: 'tier', value: 'front' }]);
		expect(form.restart).toBe('unless-stopped');
		expect(form.privileged).toBe(true);
		expect(templateEnvVars(t)).toHaveLength(3);
	});

	it('parses port and volume specs', () => {
		expect(parsePortSpec('127.0.0.1:53:53/udp')).toEqual({ hostIp: '127.0.0.1', hostPort: '53', containerPort: '53', protocol: 'udp' });
		expect(parsePortSpec('80/http')).toBeNull();
		expect(parseVolumeSpec('data:/var/lib/x:rw')).toEqual({ type: 'volume', source: 'data', target: '/var/lib/x', readOnly: false });
		expect(parseVolumeSpec('relative')).toBeNull();
	});
});

describe('template notes', async () => {
	const { noteText, safeLogo } = await import('./templates');
	it('turns HTML notes into text', () => {
		expect(noteText('<p>Default login: <b>admin</b> &amp; <code>&lt;secret&gt;</code></p><p>Second</p><script>alert(1)</script>')).toBe(
			'Default login: admin & <secret>\nSecond\nalert(1)'
		);
		expect(noteText(null)).toBe('');
		expect(safeLogo('javascript:alert(1)')).toBeNull();
		expect(safeLogo(' https://x.example/logo.png ')).toBe('https://x.example/logo.png');
	});
});
