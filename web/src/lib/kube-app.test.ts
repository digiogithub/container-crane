import { describe, expect, it } from 'vitest';
import {
	APP_LABEL,
	appProblems,
	buildManifests,
	formFromLive,
	ingressWriteBody,
	manifestText,
	newApp,
	objectApiPath,
	planApp,
	volumeName,
	type AppForm,
	type KubeObject
} from './kube-app.ts';

/** Element `i`, failing the test when it is missing. */
function at<T>(list: readonly T[], i: number): T {
	const v = list[i];
	if (v === undefined) throw new Error(`no element ${i}`);
	return v;
}

function app(over: Partial<AppForm> = {}): AppForm {
	return { ...newApp('shop'), name: 'web', image: 'nginx:1.27', ...over };
}

function full(): AppForm {
	const f = app({ replicas: 3, labels: [{ key: 'tier', value: 'front' }] });
	f.ports = [
		{ name: '', containerPort: 8080, servicePort: 80, nodePort: null, protocol: 'TCP' },
		{ name: 'metrics', containerPort: 9090, servicePort: null, nodePort: null, protocol: 'TCP' }
	];
	f.service = { enabled: true, name: '', type: 'NodePort' };
	at(f.ports, 0).nodePort = 30080;
	f.ingress = { enabled: true, name: '', className: 'traefik', host: 'web.example.com', path: '/', pathType: 'Prefix', servicePort: 80, tlsSecret: 'web-tls' };
	f.env = [
		{ name: 'MODE', source: 'value', value: 'prod', ref: '', key: '' },
		{ name: 'DB_HOST', source: 'configMap', value: '', ref: 'db', key: 'host' },
		{ name: 'DB_PASS', source: 'secret', value: '', ref: 'db-creds', key: 'password' }
	];
	f.resources = { cpuRequest: '250m', cpuLimit: '1', memoryRequest: '128Mi', memoryLimit: '512Mi' };
	f.volumes = [
		{ source: 'pvc', ref: 'web-data', mountPath: '/data', subPath: '', readOnly: false },
		{ source: 'configMap', ref: 'web-conf', mountPath: '/etc/web', subPath: '', readOnly: true }
	];
	f.liveness = { type: 'http', path: '/healthz', port: 8080, command: '', initialDelaySeconds: 5, periodSeconds: 10 };
	f.readiness = { type: 'tcp', path: '/', port: 8080, command: '', initialDelaySeconds: 0, periodSeconds: 5 };
	return f;
}

describe('manifest generation', () => {
	it('generates a minimal Deployment', () => {
		const [d, ...rest] = buildManifests(app());
		expect(rest).toEqual([]);
		expect(d).toEqual({
			apiVersion: 'apps/v1',
			kind: 'Deployment',
			metadata: { name: 'web', namespace: 'shop', labels: { [APP_LABEL]: 'web' } },
			spec: {
				replicas: 1,
				selector: { matchLabels: { [APP_LABEL]: 'web' } },
				template: { metadata: { labels: { [APP_LABEL]: 'web' } }, spec: { containers: [{ name: 'web', image: 'nginx:1.27' }] } }
			}
		});
	});

	it('generates the workload, Service and Ingress of a full form', () => {
		const f = full();
		expect(appProblems(f)).toEqual([]);
		const [d, s, i] = buildManifests(f) as [KubeObject, KubeObject, KubeObject];
		const spec = d.spec as { replicas: number; template: { spec: { containers: Record<string, unknown>[]; volumes: unknown[] } } };
		expect(spec.replicas).toBe(3);
		const c = at(spec.template.spec.containers, 0);
		expect(c.ports).toEqual([
			{ name: 'tcp-8080', containerPort: 8080, protocol: 'TCP' },
			{ name: 'metrics', containerPort: 9090, protocol: 'TCP' }
		]);
		expect(c.env).toEqual([
			{ name: 'MODE', value: 'prod' },
			{ name: 'DB_HOST', valueFrom: { configMapKeyRef: { name: 'db', key: 'host' } } },
			{ name: 'DB_PASS', valueFrom: { secretKeyRef: { name: 'db-creds', key: 'password' } } }
		]);
		expect(c.resources).toEqual({ requests: { cpu: '250m', memory: '128Mi' }, limits: { cpu: '1', memory: '512Mi' } });
		expect(c.volumeMounts).toEqual([
			{ name: 'pvc-web-data', mountPath: '/data' },
			{ name: 'cm-web-conf', mountPath: '/etc/web', readOnly: true }
		]);
		expect(spec.template.spec.volumes).toEqual([
			{ name: 'pvc-web-data', persistentVolumeClaim: { claimName: 'web-data' } },
			{ name: 'cm-web-conf', configMap: { name: 'web-conf' } }
		]);
		expect(c.livenessProbe).toEqual({ httpGet: { path: '/healthz', port: 8080 }, initialDelaySeconds: 5 });
		expect(c.readinessProbe).toEqual({ tcpSocket: { port: 8080 }, periodSeconds: 5 });
		expect(d.metadata.labels).toEqual({ tier: 'front', [APP_LABEL]: 'web' });

		expect(s.kind).toBe('Service');
		expect(s.spec).toEqual({
			type: 'NodePort',
			selector: { [APP_LABEL]: 'web' },
			ports: [
				{ name: 'tcp-8080', port: 80, targetPort: 'tcp-8080', protocol: 'TCP', nodePort: 30080 },
				{ name: 'metrics', port: 9090, targetPort: 'metrics', protocol: 'TCP' }
			]
		});

		expect(i.apiVersion).toBe('networking.k8s.io/v1');
		expect(i.spec).toEqual({
			ingressClassName: 'traefik',
			rules: [{ host: 'web.example.com', http: { paths: [{ path: '/', pathType: 'Prefix', backend: { service: { name: 'web', port: { number: 80 } } } }] } }],
			tls: [{ hosts: ['web.example.com'], secretName: 'web-tls' }]
		});
	});

	it('handles StatefulSets and DaemonSets', () => {
		const st = at(buildManifests(app({ kind: 'StatefulSet' })), 0);
		expect(st.kind).toBe('StatefulSet');
		expect((st.spec as { serviceName: string }).serviceName).toBe('web');
		const ds = at(buildManifests(app({ kind: 'DaemonSet', replicas: 5 })), 0);
		expect(ds.kind).toBe('DaemonSet');
		expect(ds.spec).not.toHaveProperty('replicas');
	});

	it('keeps an existing selector', () => {
		const d = at(buildManifests(app({ selector: { app: 'legacy' } })), 0);
		const spec = d.spec as { selector: unknown; template: { metadata: { labels: Record<string, string> } } };
		expect(spec.selector).toEqual({ matchLabels: { app: 'legacy' } });
		expect(spec.template.metadata.labels).toEqual({ [APP_LABEL]: 'web', app: 'legacy' });
	});

	it('shares one volume between mounts of the same source', () => {
		const f = app();
		f.volumes = [
			{ source: 'secret', ref: 'Certs', mountPath: '/a', subPath: 'tls.crt', readOnly: true },
			{ source: 'secret', ref: 'Certs', mountPath: '/b', subPath: 'tls.key', readOnly: true }
		];
		const spec = at(buildManifests(f), 0).spec as { template: { spec: { volumes: unknown[] } } };
		expect(spec.template.spec.volumes).toEqual([{ name: 'secret-certs', secret: { secretName: 'Certs' } }]);
		expect(volumeName({ source: 'pvc', ref: 'a_b.c' })).toBe('pvc-a-b-c');
	});

	it('renders multi-document text', () => {
		const text = manifestText(buildManifests(full()));
		expect(text.split('\n---\n')).toHaveLength(3);
		expect(JSON.parse(at(text.split('\n---\n'), 1)).kind).toBe('Service');
	});

	it('builds the helper API ingress body', () => {
		expect(ingressWriteBody(full(), { 'a/b': 'c' })).toEqual({
			Name: 'web',
			Namespace: 'shop',
			ClassName: 'traefik',
			Annotations: { 'a/b': 'c' },
			Labels: { tier: 'front', [APP_LABEL]: 'web' },
			Hosts: ['web.example.com'],
			Paths: [{ Host: 'web.example.com', Path: '/', PathType: 'Prefix', ServiceName: 'web', Port: 80 }],
			TLS: [{ Hosts: ['web.example.com'], SecretName: 'web-tls' }]
		});
	});
});

describe('validation', () => {
	it('requires name and image', () => {
		expect(appProblems(newApp())).toEqual(expect.arrayContaining(['Enter a name.', 'Enter an image.']));
	});

	it('reports invalid values', () => {
		const f = full();
		f.name = 'Web_1';
		f.resources.cpuLimit = 'lots';
		f.env.push({ name: 'MODE', source: 'value', value: 'x', ref: '', key: '' });
		f.ports.push({ name: '', containerPort: 70000, servicePort: null, nodePort: null, protocol: 'TCP' });
		f.ingress.path = 'no-slash';
		at(f.volumes, 1).mountPath = 'relative';
		f.liveness.port = null;
		f.labels.push({ key: APP_LABEL, value: 'x' });
		const p = appProblems(f).join('\n');
		expect(p).toContain('The name must be lowercase');
		expect(p).toContain('CPU limit “lots”');
		expect(p).toContain('“MODE” is defined twice');
		expect(p).toContain('Port 3: the container port');
		expect(p).toContain('must start with “/”');
		expect(p).toContain('mount path must be absolute');
		expect(p).toContain('Liveness probe: enter a port');
		expect(p).toContain(`The label ${APP_LABEL} is set from the application name.`);
	});

	it('needs a Service for an Ingress and ports for a Service', () => {
		const f = app();
		f.service.enabled = true;
		f.ingress.enabled = true;
		expect(appProblems(f)).toContain('A Service needs at least one port.');
		f.service.enabled = false;
		expect(appProblems(f)).toContain('An Ingress needs the Service.');
	});
});

describe('loading an existing app', () => {
	it('round-trips the generated manifests', () => {
		const f = full();
		const [d, s, i] = buildManifests(f);
		const { form, warnings } = formFromLive(d as never, s as never, i as never);
		expect(warnings).toEqual([]);
		expect(buildManifests(form)).toEqual(buildManifests({ ...f, selector: { [APP_LABEL]: 'web' }, containerName: 'web' }));
		expect(at(form.ports, 0).servicePort).toBe(80);
		expect(at(form.ports, 1).servicePort).toBeNull();
		expect(at(form.ports, 0).nodePort).toBe(30080);
	});

	it('warns about what the form cannot show', () => {
		const { form, warnings } = formFromLive({
			kind: 'Deployment',
			metadata: { name: 'x', namespace: 'n' },
			spec: {
				template: {
					spec: {
						containers: [
							{ name: 'a', image: 'i', env: [{ name: 'POD', valueFrom: { fieldRef: { fieldPath: 'metadata.name' } } }], volumeMounts: [{ name: 'tmp', mountPath: '/tmp' }] },
							{ name: 'b', image: 'j' }
						],
						volumes: [{ name: 'tmp' }]
					}
				}
			}
		});
		expect(form.containerName).toBe('a');
		expect(form.env).toEqual([]);
		expect(warnings).toHaveLength(3);
	});
});

describe('apply plan', () => {
	it('creates everything for a new app', () => {
		const plan = planApp(full());
		expect(plan.map((p) => [p.action, p.kind, p.name])).toEqual([
			['apply', 'Deployment', 'web'],
			['apply', 'Service', 'web'],
			['ingress-create', 'Ingress', 'web']
		]);
		expect(at(plan, 0).path).toBe('/apis/apps/v1/namespaces/shop/deployments/web');
		expect(at(plan, 1).path).toBe('/api/v1/namespaces/shop/services/web');
	});

	it('updates the existing Ingress, keeping its annotations', () => {
		const plan = planApp(full(), { service: { metadata: { name: 'web' } }, ingress: { metadata: { name: 'web', annotations: { x: 'y' } } } });
		expect(at(plan, 2).action).toBe('ingress-update');
		expect((at(plan, 2).body as { Annotations: unknown }).Annotations).toEqual({ x: 'y' });
	});

	it('deletes the Service and Ingress the form turned off', () => {
		const f = full();
		f.service.enabled = false;
		const plan = planApp(f, { service: { metadata: { name: 'web' } }, ingress: { metadata: { name: 'web' } } });
		expect(plan.map((p) => [p.action, p.kind])).toEqual([
			['apply', 'Deployment'],
			['delete', 'Ingress'],
			['delete', 'Service']
		]);
		expect(at(plan, 1).object).toBeUndefined();
		expect(at(plan, 1).path).toBe('/apis/networking.k8s.io/v1/namespaces/shop/ingresses/web');
	});

	it('builds API paths', () => {
		expect(objectApiPath({ apiVersion: 'apps/v1', kind: 'StatefulSet', metadata: { name: 'db', namespace: 'a b' } })).toBe('/apis/apps/v1/namespaces/a%20b/statefulsets/db');
		expect(objectApiPath({ apiVersion: 'v1', kind: 'Namespace', metadata: { name: 'x' } })).toBe('/api/v1/namespaces/x');
	});
});
