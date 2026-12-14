import { describe, expect, it } from 'vitest';
import type { ServiceSpec, SwarmNode, Task } from './api/swarm';
import {
	buildServiceSpec,
	clusterCounts,
	emptyServiceForm,
	formatDuration,
	fromBase64,
	nodeName,
	nodeRoleLabel,
	nodeSpecWith,
	objectNameProblem,
	parseDuration,
	runningTasksByService,
	scaledSpec,
	serviceFormFromSpec,
	serviceImage,
	serviceMode,
	servicePorts,
	serviceReplicas,
	serviceStack,
	serviceWebhookUrl,
	sortTasks,
	swarmMembership,
	taskName,
	toBase64,
	unmanagedFields,
	type ServiceForm
} from './swarm';

function node(partial: Partial<SwarmNode> & { role?: 'manager' | 'worker'; state?: string; leader?: boolean; reach?: string }): SwarmNode {
	return {
		ID: partial.ID ?? 'n1abcdefghijklmnop',
		Version: { Index: 1 },
		CreatedAt: '',
		UpdatedAt: '',
		Spec: partial.Spec ?? { Role: partial.role ?? 'worker', Availability: 'active' },
		Description: partial.Description,
		Status: { State: partial.state ?? 'ready' },
		ManagerStatus: partial.role === 'manager' ? { Leader: partial.leader, Reachability: partial.reach ?? 'reachable' } : null
	};
}

function form(overrides: Partial<ServiceForm>): ServiceForm {
	return { ...emptyServiceForm(), name: 'web', image: 'nginx:alpine', ...overrides };
}

describe('swarm membership', () => {
	it('reads manager, worker and inactive nodes from /info', () => {
		expect(swarmMembership({ Swarm: { LocalNodeState: 'active', ControlAvailable: true, Cluster: { ID: 'c1' }, NodeID: 'n1', Managers: 3, Nodes: 5 } })).toEqual({
			active: true,
			manager: true,
			clusterId: 'c1',
			nodeId: 'n1',
			managers: 3,
			nodes: 5
		});
		const worker = swarmMembership({ Swarm: { LocalNodeState: 'active', ControlAvailable: false, Cluster: null } });
		expect(worker.active && !worker.manager).toBe(true);
		expect(swarmMembership({ Swarm: { LocalNodeState: 'inactive', ControlAvailable: false } }).active).toBe(false);
		expect(swarmMembership(null).manager).toBe(false);
	});
});

describe('nodes', () => {
	it('names, roles and counts', () => {
		expect(nodeName(node({ Description: { Hostname: 'h1' } }))).toBe('h1');
		expect(nodeName(node({ ID: 'abcdefghijklmnopqrst' }))).toBe('abcdefghijkl');
		expect(nodeRoleLabel(node({ role: 'manager', leader: true }))).toBe('manager (leader)');
		expect(nodeRoleLabel(node({ role: 'manager' }))).toBe('manager');
		expect(nodeRoleLabel(node({}))).toBe('worker');
		const counts = clusterCounts([node({ role: 'manager', leader: true }), node({ role: 'manager', reach: 'unreachable', state: 'down' }), node({}), node({ state: 'down' })]);
		expect(counts).toEqual({ managers: 2, workers: 2, ready: 2, total: 4, unreachableManagers: 1 });
	});

	it('applies node spec changes without dropping other fields', () => {
		const spec = { Name: 'n', Role: 'worker' as const, Availability: 'active' as const, Labels: { zone: 'a' } };
		expect(nodeSpecWith(spec, { availability: 'drain' })).toEqual({ ...spec, Availability: 'drain' });
		expect(nodeSpecWith(spec, { labels: { zone: 'b', disk: 'ssd' } }).Labels).toEqual({ zone: 'b', disk: 'ssd' });
		expect(nodeSpecWith({ Role: 'worker', Availability: 'active' }, { role: 'manager' })).toEqual({ Role: 'manager', Availability: 'active', Labels: {} });
	});
});

const baseSpec: ServiceSpec = {
	Name: 'shop_web',
	Labels: { 'com.docker.stack.namespace': 'shop' },
	TaskTemplate: { ContainerSpec: { Image: 'nginx:1.27@sha256:0123456789abcdef' } },
	Mode: { Replicated: { Replicas: 3 } },
	EndpointSpec: { Ports: [{ Protocol: 'tcp', TargetPort: 80, PublishedPort: 8080, PublishMode: 'ingress' }] }
};

describe('service summaries', () => {
	it('mode, image, stack and ports', () => {
		expect(serviceMode(baseSpec)).toBe('replicated');
		expect(serviceMode({ Mode: { Global: {} } })).toBe('global');
		expect(serviceMode({ Mode: { ReplicatedJob: {} } })).toBe('replicated job');
		expect(serviceImage(baseSpec)).toBe('nginx:1.27');
		expect(serviceStack(baseSpec)).toBe('shop');
		expect(servicePorts({ Spec: baseSpec })).toBe('8080→80/tcp');
		expect(servicePorts({ Spec: baseSpec, Endpoint: { Ports: [{ TargetPort: 53, PublishedPort: 53, Protocol: 'udp', PublishMode: 'host' }] } })).toBe('53→53/udp (host)');
	});

	it('replica counts from status, tasks or spec', () => {
		expect(serviceReplicas({ Spec: baseSpec, ServiceStatus: { RunningTasks: 3, DesiredTasks: 3 } })).toMatchObject({ text: '3 / 3', tone: 'ok' });
		expect(serviceReplicas({ Spec: baseSpec, ServiceStatus: { RunningTasks: 1, DesiredTasks: 3 } }).tone).toBe('warn');
		expect(serviceReplicas({ Spec: baseSpec }, 0)).toMatchObject({ text: '0 / 3', tone: 'danger' });
		expect(serviceReplicas({ Spec: { ...baseSpec, Mode: { Global: {} } } }, 2)).toMatchObject({ text: '2', desired: null });
		expect(serviceReplicas({ Spec: { ...baseSpec, Mode: { Replicated: { Replicas: 0 } } } }).tone).toBe('muted');
	});

	it('scales a copy of the spec', () => {
		const scaled = scaledSpec(baseSpec, 5);
		expect(scaled.Mode).toEqual({ Replicated: { Replicas: 5 } });
		expect(baseSpec.Mode.Replicated?.Replicas).toBe(3);
	});
});

describe('tasks', () => {
	const task = (id: string, svc: string, state: string, desired: string, slot: number, ts: string): Task => ({
		ID: id,
		Version: { Index: 1 },
		CreatedAt: ts,
		UpdatedAt: ts,
		ServiceID: svc,
		Slot: slot,
		NodeID: 'node1',
		Status: { State: state, Timestamp: ts },
		DesiredState: desired
	});

	it('counts running tasks and sorts current ones first', () => {
		const tasks = [
			task('a', 's1', 'shutdown', 'shutdown', 1, '2026-01-01T00:00:00Z'),
			task('b', 's1', 'running', 'running', 2, '2026-01-02T00:00:00Z'),
			task('c', 's1', 'running', 'running', 1, '2026-01-02T00:00:00Z'),
			task('d', 's2', 'running', 'shutdown', 1, '2026-01-02T00:00:00Z'),
			task('e', 's1', 'failed', 'shutdown', 1, '2026-01-03T00:00:00Z')
		];
		expect(runningTasksByService(tasks)).toEqual(new Map([['s1', 2]]));
		expect(sortTasks(tasks).map((t) => t.ID)).toEqual(['c', 'b', 'e', 'd', 'a']);
		expect(taskName(tasks[1]!, 'web')).toBe('web.2');
		expect(taskName({ ID: 'x', NodeID: 'node1234567890abc' }, 'agent')).toBe('agent.node12345678');
	});
});

describe('durations', () => {
	it('parses and formats nanoseconds', () => {
		expect(parseDuration('5s')).toBe(5e9);
		expect(parseDuration('1m30s')).toBe(90e9);
		expect(parseDuration('500ms')).toBe(5e8);
		expect(parseDuration('10')).toBe(10e9);
		expect(parseDuration('')).toBe(0);
		expect(parseDuration('5 minutes')).toBeNaN();
		expect(formatDuration(90e9)).toBe('1m30s');
		expect(formatDuration(3600e9)).toBe('1h');
		expect(formatDuration(5e8)).toBe('500ms');
		expect(formatDuration(0)).toBe('');
	});
});

describe('service spec builder', () => {
	it('builds a complete spec from the form', () => {
		const { spec, problems } = buildServiceSpec(
			form({
				replicas: '2',
				command: 'nginx -g "daemon off;"',
				env: [{ name: 'A', value: '1' }],
				labels: [{ key: 'team', value: 'web' }],
				ports: [{ published: '8080', target: '80', protocol: 'tcp', mode: 'ingress' }],
				mounts: [
					{ type: 'volume', source: 'data', target: '/data', readOnly: false },
					{ type: 'bind', source: '/etc/app', target: '/etc/app', readOnly: true }
				],
				networks: ['backend'],
				constraints: 'node.role==worker\nnode.labels.zone != b',
				restartCondition: 'on-failure',
				restartDelay: '10s',
				restartMaxAttempts: '3',
				updateParallelism: '2',
				updateDelay: '5s',
				updateOrder: 'start-first',
				limitCpus: '0.5',
				limitMemory: '256m',
				reserveMemory: '128'
			})
		);
		expect(problems).toEqual([]);
		expect(spec).toEqual({
			Name: 'web',
			Labels: { team: 'web' },
			Mode: { Replicated: { Replicas: 2 } },
			TaskTemplate: {
				ContainerSpec: {
					Image: 'nginx:alpine',
					Args: ['nginx', '-g', 'daemon off;'],
					Env: ['A=1'],
					Mounts: [
						{ Type: 'volume', Source: 'data', Target: '/data' },
						{ Type: 'bind', Source: '/etc/app', Target: '/etc/app', ReadOnly: true }
					]
				},
				Placement: { Constraints: ['node.role==worker', 'node.labels.zone != b'] },
				RestartPolicy: { Condition: 'on-failure', Delay: 10e9, MaxAttempts: 3 },
				Resources: { Limits: { NanoCPUs: 5e8, MemoryBytes: 256 * 1024 * 1024 }, Reservations: { MemoryBytes: 128 * 1024 * 1024 } },
				Networks: [{ Target: 'backend' }]
			},
			UpdateConfig: { Parallelism: 2, Delay: 5e9, FailureAction: 'pause', Order: 'start-first' },
			EndpointSpec: { Ports: [{ Protocol: 'tcp', TargetPort: 80, PublishedPort: 8080, PublishMode: 'ingress' }] }
		});
	});

	it('global mode and assigned published ports', () => {
		const { spec, problems } = buildServiceSpec(form({ mode: 'global', ports: [{ published: '', target: '9100', protocol: 'tcp', mode: 'host' }] }));
		expect(problems).toEqual([]);
		expect(spec.Mode).toEqual({ Global: {} });
		expect(spec.EndpointSpec?.Ports).toEqual([{ Protocol: 'tcp', TargetPort: 9100, PublishMode: 'host' }]);
	});

	it('reports problems', () => {
		const { problems } = buildServiceSpec(
			form({
				name: '-bad',
				image: 'Nginx',
				replicas: 'two',
				ports: [
					{ published: '80', target: '0', protocol: 'tcp', mode: 'ingress' },
					{ published: '81', target: '80', protocol: 'tcp', mode: 'ingress' },
					{ published: '81', target: '81', protocol: 'tcp', mode: 'ingress' }
				],
				mounts: [
					{ type: 'bind', source: 'relative', target: '/x', readOnly: false },
					{ type: 'volume', source: 'v', target: 'nope', readOnly: false }
				],
				constraints: 'role worker',
				restartDelay: 'soon',
				limitCpus: '-1',
				limitMemory: 'lots',
				command: '"unterminated'
			})
		);
		expect(problems.join('\n')).toMatch(/name/);
		expect(problems.join('\n')).toMatch(/lowercase/);
		expect(problems.join('\n')).toMatch(/Replicas/);
		expect(problems.join('\n')).toMatch(/Port 1/);
		expect(problems.join('\n')).toMatch(/81\/tcp is used twice/);
		expect(problems.join('\n')).toMatch(/Mount 1.*absolute host path/);
		expect(problems.join('\n')).toMatch(/Mount 2.*container path/);
		expect(problems.join('\n')).toMatch(/Constraint/);
		expect(problems.join('\n')).toMatch(/Restart delay/);
		expect(problems.join('\n')).toMatch(/CPU limit/);
		expect(problems.join('\n')).toMatch(/Memory limit/);
		expect(problems.join('\n')).toMatch(/Command: Unterminated/);
	});

	it('round-trips an existing spec and keeps unmanaged fields', () => {
		const existing: ServiceSpec = {
			Name: 'api',
			Labels: { 'com.docker.stack.namespace': 'shop' },
			TaskTemplate: {
				ContainerSpec: {
					Image: 'registry.local/api:1.0@sha256:abc123',
					Command: ['/entry.sh'],
					Args: ['serve', '--port', '8080'],
					Env: ['MODE=prod', 'EMPTY='],
					Secrets: [{ SecretName: 'db' }],
					Healthcheck: { Test: ['CMD', 'true'] },
					Mounts: [
						{ Type: 'tmpfs', Target: '/tmp' },
						{ Type: 'volume', Source: 'data', Target: '/data' }
					]
				},
				LogDriver: { Name: 'json-file' },
				Placement: { Constraints: ['node.role==worker'], Preferences: [{ Spread: { SpreadDescriptor: 'node.labels.zone' } }] },
				RestartPolicy: { Condition: 'any', Delay: 5e9 },
				Resources: { Limits: { MemoryBytes: 512 * 1024 * 1024 } },
				ForceUpdate: 2
			},
			Mode: { Replicated: { Replicas: 2 } },
			UpdateConfig: { Parallelism: 1, Delay: 10e9, FailureAction: 'rollback', Monitor: 5e9, Order: 'start-first' },
			RollbackConfig: { Parallelism: 1 },
			Networks: [{ Target: 'net1', Aliases: ['api'] }],
			EndpointSpec: { Mode: 'vip', Ports: [{ Protocol: 'tcp', TargetPort: 8080, PublishedPort: 80, PublishMode: 'ingress' }] }
		};
		const f = serviceFormFromSpec(existing);
		expect(f).toMatchObject({
			name: 'api',
			image: 'registry.local/api:1.0',
			mode: 'replicated',
			replicas: '2',
			command: 'serve --port 8080',
			entrypoint: '/entry.sh',
			env: [
				{ name: 'MODE', value: 'prod' },
				{ name: 'EMPTY', value: '' }
			],
			networks: ['net1'],
			constraints: 'node.role==worker',
			restartDelay: '5s',
			updateDelay: '10s',
			updateFailureAction: 'rollback',
			limitMemory: '512',
			mounts: [{ type: 'volume', source: 'data', target: '/data', readOnly: false }]
		});
		expect(unmanagedFields(existing)).toEqual(['secrets', 'health check', 'log driver', 'tmpfs and other mounts', 'placement preferences', 'rollback settings']);

		f.replicas = '4';
		const { spec, problems } = buildServiceSpec(f, existing);
		expect(problems).toEqual([]);
		expect(spec.Mode).toEqual({ Replicated: { Replicas: 4 } });
		expect(spec.TaskTemplate.ContainerSpec.Image).toBe('registry.local/api:1.0');
		expect(spec.TaskTemplate.ContainerSpec.Secrets).toEqual([{ SecretName: 'db' }]);
		expect(spec.TaskTemplate.ContainerSpec.Healthcheck).toEqual({ Test: ['CMD', 'true'] });
		expect(spec.TaskTemplate.ContainerSpec.Mounts).toEqual([
			{ Type: 'tmpfs', Target: '/tmp' },
			{ Type: 'volume', Source: 'data', Target: '/data' }
		]);
		expect(spec.TaskTemplate.LogDriver).toEqual({ Name: 'json-file' });
		expect(spec.TaskTemplate.ForceUpdate).toBe(2);
		expect(spec.TaskTemplate.Placement).toEqual(existing.TaskTemplate.Placement);
		// Networks move to the task template with their aliases.
		expect(spec.Networks).toBeUndefined();
		expect(spec.TaskTemplate.Networks).toEqual([{ Target: 'net1', Aliases: ['api'] }]);
		expect(spec.UpdateConfig).toEqual({ Parallelism: 1, Delay: 10e9, FailureAction: 'rollback', Monitor: 5e9, Order: 'start-first' });
		expect(spec.EndpointSpec).toEqual(existing.EndpointSpec);
		expect(spec.Labels).toEqual(existing.Labels);
		// The base is not modified.
		expect(existing.Mode.Replicated?.Replicas).toBe(2);
	});

	it('keeps job modes when editing', () => {
		const job: ServiceSpec = { Name: 'migrate', TaskTemplate: { ContainerSpec: { Image: 'app:1' } }, Mode: { ReplicatedJob: { TotalCompletions: 1 } } };
		const f = serviceFormFromSpec(job);
		expect(f.mode).toBe('other');
		expect(buildServiceSpec(f, job).spec.Mode).toEqual({ ReplicatedJob: { TotalCompletions: 1 } });
		expect(unmanagedFields(job)).toEqual(['mode (replicated job)']);
	});

	it('clears removed fields when editing', () => {
		const existing = buildServiceSpec(form({ ports: [{ published: '80', target: '80', protocol: 'tcp', mode: 'ingress' }], constraints: 'node.role==worker' })).spec;
		const { spec } = buildServiceSpec(form({}), existing);
		expect(spec.EndpointSpec).toBeUndefined();
		expect(spec.TaskTemplate.Placement).toBeUndefined();
	});
});

describe('configs, secrets and webhooks', () => {
	it('encodes UTF-8 content as base64 and back', () => {
		expect(toBase64('hello')).toBe('aGVsbG8=');
		expect(fromBase64(toBase64('ñandú: ✓\n'))).toBe('ñandú: ✓\n');
		expect(toBase64('')).toBe('');
	});

	it('validates object names', () => {
		expect(objectNameProblem('app.conf')).toBeNull();
		expect(objectNameProblem('')).toMatch(/name/);
		expect(objectNameProblem('bad name')).toMatch(/letters/);
	});

	it('builds webhook URLs', () => {
		expect(serviceWebhookUrl('https://crane.example.com/', 'tok')).toBe('https://crane.example.com/api/webhooks/tok');
		expect(serviceWebhookUrl('https://crane.example.com', 'tok', ' 1.2 ')).toBe('https://crane.example.com/api/webhooks/tok?tag=1.2');
	});
});
