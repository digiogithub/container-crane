# Managing remote hosts and clusters with agents

container-crane reaches a remote Docker host or Kubernetes cluster through the
standard agent of the product it replaces (image `portainer/agent`, tested with
2.27.9). Existing agents keep working after a migration, and new ones are installed the
same way. The protocol and its security trade-offs are described in ADR 0010.

## How the connection works

- The agent listens on port 9001 (HTTPS with a self-signed certificate). The server
  connects to it; the agent never calls the server.
- The server signs every request with its own P-256 key. Without a shared secret the
  agent trusts the first key that reaches it and refuses all others afterwards (trust on
  first use). With `AGENT_SECRET` set on both sides, it accepts any server that knows
  the secret.
- When the environment is created, the server pins the agent's certificate and refuses a
  different one later (a reinstalled agent gets a new certificate: see Troubleshooting).
- `GET /ping` on the agent reports whether it runs on Docker or Kubernetes; the server
  stores the right environment type automatically.

Use a shared secret. The agent's signature does not change between requests and
can be replayed by anyone who captures it. The secret limits which servers an agent
accepts, and a firewall should limit who can reach port 9001 at all.

## 1. Choose a secret (recommended)

```sh
openssl rand -hex 32 > agent-secret
```

Start the server with it: `--agent-secret "$(cat agent-secret)"`, or the `AGENT_SECRET`
environment variable. In the Helm chart, put it in a Secret and reference it from the
server's environment. One secret can serve every agent, or several servers can use
different ones.

## 2. Install the agent

### A Docker host

```sh
docker run -d --name crane-agent --restart always \
  -p 9001:9001 \
  -e AGENT_SECRET="$(cat agent-secret)" \
  -v /var/run/docker.sock:/var/run/docker.sock \
  -v /var/lib/docker/volumes:/var/lib/docker/volumes \
  portainer/agent:2.27.9
```

Publish 9001 only on an address the server can reach, and filter it at the firewall.

### A Kubernetes cluster (Helm chart)

The chart installs the agent without the server (ADR 0011):

```sh
kubectl create namespace crane-agent
kubectl -n crane-agent create secret generic crane-agent --from-file=agentSecret=agent-secret
helm install crane-agent charts/container-crane -n crane-agent \
  --set server.enabled=false \
  --set agent.enabled=true \
  --set agent.secretName=crane-agent
```

It creates a ServiceAccount bound to `cluster-admin`, a Deployment and a NodePort Service
on 30778 (change it with `agent.service.nodePort`, or use `agent.service.type=LoadBalancer`).
The agent talks to the API server with that account. container-crane still applies its
own RBAC (roles, namespace access) to every user before forwarding a request.

Repeat for every cluster, with the same secret or a different one per cluster.

### Docker Swarm

The agent can run as a global service on a Swarm cluster, but Swarm through an agent has
not been verified with container-crane yet. Add Swarm managers directly over TCP+TLS or
the socket for now.

## 3. Add the environment

In the UI: **Environments → Add environment → Docker (agent)**, with the address
`<host>:9001` (Docker) or `<node-ip>:30778` (Kubernetes chart); the server detects a
Kubernetes agent and stores the environment as Kubernetes. The form also shows a
`docker run` command with a fresh secret. Through the API:

```sh
curl -sS https://crane.example.com/api/crane/environments \
  -H "Authorization: Bearer $TOKEN" -H 'content-type: application/json' \
  -d '{"name": "prod-eu", "kind": "docker_agent", "url": "tcp://10.0.0.12:9001"}'
```

The compatible endpoint (`POST /api/endpoints`, `EndpointCreationType=2`) works too, so
scripts and the Terraform provider written for the replaced product need no change.

## Several clusters at a glance

| Cluster | Agent install | Address to add |
|---------|---------------|----------------|
| Docker host | `docker run` above | `tcp://<host>:9001` |
| Kubernetes | chart with `server.enabled=false` | `tcp://<node-ip>:30778` |
| The cluster running container-crane | none needed | in-cluster environment (created at first start) |

Group environments (**Environments → Groups**) and tag them to give teams roles on many
environments at once.

## Troubleshooting

- **403 from the agent right after you add the environment.** The agent has already pinned
  another server's key (trust on first use). Set the same `AGENT_SECRET` on both sides, or
  restart the agent to clear its pin.
- **"certificate does not match the pinned fingerprint".** The agent was reinstalled, or
  something else answers on its address. After checking that the change was expected,
  remove the environment and add it again to pin the new certificate.
- **Kubernetes environment shows as Docker.** The address points at a Docker agent.
  Check the NodePort and the namespace you installed into.
- **Compose `build:` sections fail on agent environments.** Image builds through the agent
  relay are not supported yet (ADR 0010); build in CI and pull instead.
