import { describe, expect, it } from 'vitest';
import {
	buildContainerCreate,
	emptyContainerForm,
	formatMemory,
	formFromInspect,
	isIP,
	joinCommand,
	parseMemory,
	parsePortRange,
	replacedName,
	splitCommand,
	type ContainerForm,
	type InspectForForm
} from './container-create';

const form = (o: Partial<ContainerForm>): ContainerForm => ({ ...emptyContainerForm(), image: 'alpine:latest', ...o });
const MIB = 1024 * 1024;

describe('command lines', () => {
	it('splits like a shell', () => {
		expect(splitCommand('')).toEqual({ args: [] });
		expect(splitCommand(' sh  -c "echo \\"hi\\" $HOME" ')).toEqual({ args: ['sh', '-c', 'echo "hi" $HOME'] });
		expect(splitCommand("echo 'a b' c\\ d '' x")).toEqual({ args: ['echo', 'a b', 'c d', '', 'x'] });
		expect(splitCommand('["/bin/sh", "-c", "a b"]')).toEqual({ args: ['/bin/sh', '-c', 'a b'] });
		expect(splitCommand('[not json')).toEqual({ args: ['[not', 'json'] });
		expect(splitCommand('echo "open').error).toMatch(/double/);
		expect(splitCommand("echo 'open").error).toMatch(/single/);
	});

	it('round-trips through joinCommand', () => {
		for (const args of [['nginx', '-g', 'daemon off;'], ['sh', '-c', "echo 'q' \"d\" $X `y` \\z"], ['a', ''], ['--flag=value', '/path/x.conf']]) {
			expect(splitCommand(joinCommand(args)).args).toEqual(args);
		}
		expect(joinCommand(['nginx', '-g', 'daemon off;'])).toBe("nginx -g 'daemon off;'");
		expect(joinCommand(null)).toBe('');
	});
});

describe('value parsing', () => {
	it('parses memory', () => {
		expect(parseMemory('')).toBe(0);
		expect(parseMemory('512')).toBe(512 * MIB);
		expect(parseMemory('1.5g')).toBe(1.5 * 1024 * MIB);
		expect(parseMemory('256MB')).toBe(256 * MIB);
		expect(parseMemory('64k')).toBe(64 * 1024);
		expect(parseMemory('100b')).toBe(100);
		expect(parseMemory('12x')).toBeNaN();
		expect(parseMemory('-1')).toBeNaN();
		expect(formatMemory(512 * MIB)).toBe('512');
		expect(formatMemory(100)).toBe('100b');
		expect(formatMemory(0)).toBe('');
		expect(parseMemory(formatMemory(123457))).toBe(123457);
	});

	it('parses port ranges and IPs', () => {
		expect(parsePortRange('80')).toEqual([80, 80]);
		expect(parsePortRange('8000-8002')).toEqual([8000, 8002]);
		expect(parsePortRange('0')).toBeNull();
		expect(parsePortRange('65536')).toBeNull();
		expect(parsePortRange('90-80')).toBeNull();
		expect(parsePortRange('http')).toBeNull();
		expect(isIP('10.0.0.1')).toBe(true);
		expect(isIP('256.0.0.1')).toBe(false);
		expect(isIP('::1')).toBe(true);
		expect(isIP('fd00::10')).toBe(true);
		expect(isIP('2001:db8:0:0:0:0:2:1')).toBe(true);
		expect(isIP('::ffff:10.0.0.1')).toBe(true);
		expect(isIP('1::2::3')).toBe(false);
		expect(isIP('example.com')).toBe(false);
	});
});

describe('container create body', () => {
	it('builds a minimal body', () => {
		const r = buildContainerCreate(form({}));
		expect(r.problems).toEqual([]);
		expect(r.name).toBe('');
		expect(r.body).toEqual({ Image: 'alpine:latest', HostConfig: { RestartPolicy: { Name: 'no' } } });
	});

	it('maps every field', () => {
		const r = buildContainerCreate(
			form({
				name: 'crane-ui-test-web',
				command: 'sh -c "sleep 1000"',
				entrypoint: '/entry.sh',
				workingDir: '/app',
				user: '1000:1000',
				env: [
					{ name: 'A', value: 'x=y' },
					{ name: '', value: '' }
				],
				labels: [{ key: 'team', value: 'core' }],
				ports: [
					{ hostIp: '', hostPort: '8080', containerPort: '80', protocol: 'tcp' },
					{ hostIp: '127.0.0.1', hostPort: '', containerPort: '53', protocol: 'udp' },
					{ hostIp: '', hostPort: '9000-9001', containerPort: '7000-7001', protocol: 'tcp' },
					{ hostIp: '', hostPort: '', containerPort: '', protocol: 'tcp' }
				],
				publishAll: true,
				mounts: [
					{ type: 'volume', source: 'data', target: '/data', readOnly: false },
					{ type: 'bind', source: '/etc/hosts', target: '/host-hosts', readOnly: true },
					{ type: 'volume', source: '', target: '/cache', readOnly: false }
				],
				network: 'crane-ui-test-net',
				ipAddress: '172.30.0.10',
				aliases: 'web, www',
				restart: 'on-failure',
				maxRetries: '3',
				memory: '512',
				memoryReservation: '256m',
				cpus: '0.5',
				cpuShares: '512',
				privileged: true,
				init: true,
				tty: true,
				interactive: true,
				hostname: 'web',
				domainname: 'example.local',
				dns: '1.1.1.1, 8.8.8.8',
				extraHosts: 'db:10.0.0.5\nhost.docker.internal=host-gateway',
				capAdd: 'net_admin, SYS_TIME',
				capDrop: 'MKNOD',
				devices: '/dev/fuse\n/dev/snd:/dev/sound:rw\n/dev/null:r',
				logDriver: 'json-file',
				logOptions: [{ key: 'max-size', value: '10m' }]
			})
		);
		expect(r.problems).toEqual([]);
		expect(r.name).toBe('crane-ui-test-web');
		expect(r.body).toEqual({
			Image: 'alpine:latest',
			Cmd: ['sh', '-c', 'sleep 1000'],
			Entrypoint: ['/entry.sh'],
			WorkingDir: '/app',
			User: '1000:1000',
			Env: ['A=x=y'],
			Labels: { team: 'core' },
			Tty: true,
			OpenStdin: true,
			Hostname: 'web',
			Domainname: 'example.local',
			ExposedPorts: { '80/tcp': {}, '53/udp': {}, '7000/tcp': {}, '7001/tcp': {} },
			Volumes: { '/cache': {} },
			HostConfig: {
				Binds: ['data:/data', '/etc/hosts:/host-hosts:ro'],
				PortBindings: {
					'80/tcp': [{ HostIp: '', HostPort: '8080' }],
					'53/udp': [{ HostIp: '127.0.0.1', HostPort: '' }],
					'7000/tcp': [{ HostIp: '', HostPort: '9000' }],
					'7001/tcp': [{ HostIp: '', HostPort: '9001' }]
				},
				PublishAllPorts: true,
				NetworkMode: 'crane-ui-test-net',
				RestartPolicy: { Name: 'on-failure', MaximumRetryCount: 3 },
				Memory: 512 * MIB,
				MemoryReservation: 256 * MIB,
				NanoCpus: 500_000_000,
				CpuShares: 512,
				Privileged: true,
				Init: true,
				Dns: ['1.1.1.1', '8.8.8.8'],
				ExtraHosts: ['db:10.0.0.5', 'host.docker.internal:host-gateway'],
				CapAdd: ['NET_ADMIN', 'SYS_TIME'],
				CapDrop: ['MKNOD'],
				Devices: [
					{ PathOnHost: '/dev/fuse', PathInContainer: '/dev/fuse', CgroupPermissions: 'rwm' },
					{ PathOnHost: '/dev/snd', PathInContainer: '/dev/sound', CgroupPermissions: 'rw' },
					{ PathOnHost: '/dev/null', PathInContainer: '/dev/null', CgroupPermissions: 'r' }
				],
				LogConfig: { Type: 'json-file', Config: { 'max-size': '10m' } }
			},
			NetworkingConfig: { EndpointsConfig: { 'crane-ui-test-net': { IPAMConfig: { IPv4Address: '172.30.0.10' }, Aliases: ['web', 'www'] } } }
		});
	});

	it('keeps a single container port with a host range as one binding', () => {
		const r = buildContainerCreate(form({ ports: [{ hostIp: '', hostPort: '8000-8010', containerPort: '80', protocol: 'tcp' }] }));
		expect(r.body?.HostConfig.PortBindings).toEqual({ '80/tcp': [{ HostIp: '', HostPort: '8000-8010' }] });
	});

	it('uses no endpoint config on built-in networks', () => {
		const r = buildContainerCreate(form({ network: 'host', restart: 'unless-stopped', maxRetries: '5' }));
		expect(r.body?.HostConfig.NetworkMode).toBe('host');
		expect(r.body?.HostConfig.RestartPolicy).toEqual({ Name: 'unless-stopped' });
		expect(r.body?.NetworkingConfig).toBeUndefined();
		const user = buildContainerCreate(form({ network: 'mynet' }));
		expect(user.body?.NetworkingConfig).toEqual({ EndpointsConfig: { mynet: {} } });
	});

	it('reports problems', () => {
		const problems = (o: Partial<ContainerForm>) => buildContainerCreate(form(o)).problems;
		expect(problems({ name: 'a' })[0]).toMatch(/name/);
		expect(problems({ name: '-bad' })[0]).toMatch(/name/);
		expect(problems({ name: 'ok_name.1-x' })).toEqual([]);
		expect(problems({ image: '' })[0]).toMatch(/image/);
		expect(problems({ image: 'Bad' })[0]).toMatch(/lowercase/);
		expect(problems({ image: 'sha256:' + 'a'.repeat(64) })).toEqual([]);
		expect(problems({ image: 'abcdef012345', alwaysPull: true })[0]).toMatch(/cannot be pulled/);
		expect(problems({ command: 'sh -c "x' })[0]).toMatch(/Command/);
		expect(problems({ env: [{ name: '1A', value: '' }] })[0]).toMatch(/valid variable/);
		expect(problems({ labels: [{ key: '', value: 'v' }] })[0]).toMatch(/no name/);
		expect(problems({ ports: [{ hostIp: '', hostPort: '80', containerPort: '70000', protocol: 'tcp' }] })[0]).toMatch(/container port/);
		expect(problems({ ports: [{ hostIp: '', hostPort: 'x', containerPort: '80', protocol: 'tcp' }] })[0]).toMatch(/host port/);
		expect(problems({ ports: [{ hostIp: 'localhost', hostPort: '80', containerPort: '80', protocol: 'tcp' }] })[0]).toMatch(/IP/);
		expect(problems({ ports: [{ hostIp: '', hostPort: '9000-9005', containerPort: '80-81', protocol: 'tcp' }] })[0]).toMatch(/same size/);
		expect(problems({ ports: [{ hostIp: '', hostPort: '80', containerPort: '80', protocol: 'tcp' }], network: 'host' })[0]).toMatch(/host or container networking/);
		expect(problems({ mounts: [{ type: 'bind', source: 'rel', target: '/x', readOnly: false }] })[0]).toMatch(/host path must be absolute/);
		expect(problems({ mounts: [{ type: 'volume', source: 'v', target: 'x', readOnly: false }] })[0]).toMatch(/container path/);
		expect(problems({ mounts: [{ type: 'volume', source: '-v', target: '/x', readOnly: false }] })[0]).toMatch(/volume name/);
		expect(problems({ mounts: [{ type: 'volume', source: '', target: '/x', readOnly: true }] })[0]).toMatch(/anonymous/);
		expect(
			problems({
				mounts: [
					{ type: 'volume', source: 'va', target: '/x', readOnly: false },
					{ type: 'volume', source: 'vb', target: '/x', readOnly: false }
				]
			})[0]
		).toMatch(/twice/);
		expect(problems({ ipAddress: '10.0.0.2' })[0]).toMatch(/user-defined network/);
		expect(problems({ network: 'n', ipAddress: '10.0.0.300' })[0]).toMatch(/not an IP/);
		expect(problems({ restart: 'on-failure', maxRetries: '-1' })[0]).toMatch(/retries/);
		expect(problems({ memory: 'lots' })[0]).toMatch(/Memory limit/);
		expect(problems({ memory: '4' })[0]).toMatch(/minimum/);
		expect(problems({ memory: '256', memoryReservation: '512' })[0]).toMatch(/reservation/);
		expect(problems({ cpus: '0' })[0]).toMatch(/CPU limit/);
		expect(problems({ cpuShares: '1' })[0]).toMatch(/CPU shares/);
		expect(problems({ hostname: 'bad_host' })[0]).toMatch(/hostname/);
		expect(problems({ dns: 'dns.google' })[0]).toMatch(/DNS/);
		expect(problems({ extraHosts: 'db' })[0]).toMatch(/Extra host/);
		expect(problems({ capAdd: 'net-admin' })[0]).toMatch(/capability/);
		expect(problems({ devices: 'dev/fuse' })[0]).toMatch(/Device/);
		expect(problems({ devices: '/dev/a:/dev/b:xyz' })[0]).toMatch(/Device/);
		expect(problems({ logOptions: [{ key: 'max-size', value: '1m' }] })[0]).toMatch(/logging driver/);
		expect(buildContainerCreate(form({ memory: 'x' })).body).toBeUndefined();
	});
});

const inspect: InspectForForm = {
	Id: 'abcdef0123456789' + '0'.repeat(48),
	Name: '/web',
	Config: {
		Image: 'nginx:1.27',
		Cmd: ['nginx', '-g', 'daemon off;'],
		Entrypoint: ['/docker-entrypoint.sh'],
		WorkingDir: '',
		User: '',
		Env: ['PATH=/usr/bin', 'NGINX_VERSION=1.27', 'MODE=prod'],
		Labels: { maintainer: 'NGINX', team: 'web', 'com.docker.compose.project': 'shop' },
		Tty: false,
		OpenStdin: false,
		Hostname: 'abcdef012345',
		Domainname: ''
	},
	HostConfig: {
		PortBindings: { '80/tcp': [{ HostIp: '', HostPort: '8080' }], '443/tcp': [{ HostIp: '127.0.0.1', HostPort: '8443' }] },
		NetworkMode: 'shop_default',
		RestartPolicy: { Name: 'on-failure', MaximumRetryCount: 2 },
		Memory: 256 * MIB,
		NanoCpus: 1_500_000_000,
		CpuShares: 0,
		Init: null,
		Dns: [],
		ExtraHosts: ['db:10.0.0.5'],
		CapAdd: ['NET_ADMIN'],
		CapDrop: null,
		Devices: [{ PathOnHost: '/dev/fuse', PathInContainer: '/dev/fuse', CgroupPermissions: 'rwm' }],
		LogConfig: { Type: 'json-file', Config: { 'max-size': '10m' } }
	},
	NetworkSettings: {
		Networks: {
			shop_default: { IPAMConfig: { IPv4Address: '172.30.0.9' }, Aliases: ['web', 'nginx', 'abcdef012345'] },
			other: { IPAMConfig: null, Aliases: null }
		}
	},
	Mounts: [
		{ Type: 'volume', Name: 'shop_data', Source: '/var/lib/docker/volumes/shop_data/_data', Destination: '/data', RW: true },
		{ Type: 'volume', Name: 'f'.repeat(64), Source: '/x', Destination: '/cache', RW: true },
		{ Type: 'bind', Source: '/srv/conf', Destination: '/etc/nginx/conf.d', RW: false },
		{ Type: 'tmpfs', Source: '', Destination: '/run', RW: true }
	]
};
const imageDefaults = { Cmd: ['nginx', '-g', 'daemon off;'], Entrypoint: ['/docker-entrypoint.sh'], Env: ['PATH=/usr/bin', 'NGINX_VERSION=1.27'], Labels: { maintainer: 'NGINX' }, Volumes: { '/cache': {} } };

describe('form from inspect', () => {
	it('duplicates without the original identity', () => {
		const { form: f, notes } = formFromInspect(inspect, 'duplicate', imageDefaults);
		expect(f.name).toBe('web-copy');
		expect(f.image).toBe('nginx:1.27');
		expect(f.command).toBe('');
		expect(f.entrypoint).toBe('');
		expect(f.env).toEqual([{ name: 'MODE', value: 'prod' }]);
		expect(f.labels).toEqual([{ key: 'team', value: 'web' }]);
		expect(f.hostname).toBe('');
		expect(f.ports).toEqual([
			{ hostIp: '', hostPort: '8080', containerPort: '80', protocol: 'tcp' },
			{ hostIp: '127.0.0.1', hostPort: '8443', containerPort: '443', protocol: 'tcp' }
		]);
		expect(f.mounts).toEqual([
			{ type: 'volume', source: 'shop_data', target: '/data', readOnly: false },
			{ type: 'bind', source: '/srv/conf', target: '/etc/nginx/conf.d', readOnly: true }
		]);
		expect(f.network).toBe('shop_default');
		expect(f.ipAddress).toBe('');
		expect(f.aliases).toBe('nginx');
		expect(f.restart).toBe('on-failure');
		expect(f.maxRetries).toBe('2');
		expect(f.memory).toBe('256');
		expect(f.cpus).toBe('1.5');
		expect(f.cpuShares).toBe('');
		expect(f.extraHosts).toBe('db:10.0.0.5');
		expect(f.capAdd).toBe('NET_ADMIN');
		expect(f.devices).toBe('/dev/fuse');
		expect(f.logDriver).toBe('json-file');
		expect(f.logOptions).toEqual([{ key: 'max-size', value: '10m' }]);
		expect(notes.join(' ')).toMatch(/Compose/);
		expect(notes.join(' ')).toMatch(/fixed IP/);
		expect(notes.join(' ')).toMatch(/other/);
		expect(notes.join(' ')).toMatch(/tmpfs/);
		// the result is a valid request
		expect(buildContainerCreate(f).problems).toEqual([]);
	});

	it('edits keeping identity, anonymous volumes and the fixed IP', () => {
		const { form: f } = formFromInspect(inspect, 'edit', imageDefaults);
		expect(f.name).toBe('web');
		expect(f.ipAddress).toBe('172.30.0.9');
		expect(f.labels.map((l) => l.key)).toEqual(['team', 'com.docker.compose.project']);
		expect(f.mounts.map((m) => m.source)).toEqual(['shop_data', 'f'.repeat(64), '/srv/conf']);
		expect(buildContainerCreate(f).problems).toEqual([]);
	});

	it('keeps the command when the image is unknown', () => {
		const { form: f } = formFromInspect({ ...inspect, HostConfig: { NetworkMode: 'default' } }, 'duplicate');
		expect(f.command).toBe("nginx -g 'daemon off;'");
		expect(f.entrypoint).toBe('/docker-entrypoint.sh');
		expect(f.env).toHaveLength(3);
		expect(f.network).toBe('bridge');
		expect(f.restart).toBe('no');
	});

	it('names the replaced original', () => {
		expect(replacedName('web', new Date(2026, 11, 14, 9, 5, 7))).toBe('web-replaced-20261214090507');
	});
});
