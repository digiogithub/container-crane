# 0010 — Agent and Edge Agent strategy

Status: Accepted (2026-12-14)

## Context

Existing installations often manage remote Docker/Swarm hosts and Kubernetes clusters
through the reference **Agent** (port 9001) or **Edge Agent** (agent polls the server and
opens a reverse tunnel to port 8000). A drop-in replacement must keep those environments
working without redeploying agents on day one. Findings from the agent's public
repository (zlib, `develop`, 2.45.0):

- **Standard agent**: HTTPS on 9001 with a self-signed cert. The server authenticates
  with `X-PortainerAgent-PublicKey` (hex DER PKIX of an ECDSA P-256 key) and
  `X-PortainerAgent-Signature` (raw r||s, base64 no padding) over the MD5 of a constant
  (`"Portainer-App"` or `AGENT_SECRET`). Without a secret the agent pins the first key it
  sees (TOFU). It proxies the Docker API at `/`, plus `/v2/ping`, `/v2/agents`,
  `/v2/host`, `/v2/browse/*`, `/v2/websocket/{attach,exec,pod}`, `/v2/kubernetes/*`;
  `X-PortainerAgent-Target` routes to a Swarm node. Server 2.45 added per-request
  signatures (`X-PortainerAgent-Request-Signature`, `-Request-Timestamp`,
  `-Privileged-Reason`) for privileged Kubernetes operations.
- **Edge agent**: edge key = base64 (no padding) of
  `server_url|tunnel_addr|tunnel_fingerprint|endpoint_id`; polls
  `GET /api/endpoints/{id}/edge/status` (header `X-PortainerAgent-EdgeID`, ETag), reads
  stacks/jobs endpoints, and opens a **chisel** (SSH over websocket) reverse tunnel to
  port 8000 with credentials AES-GCM-encrypted with SHA-256(EdgeID). Async mode posts
  gzip snapshots to `/api/endpoints/edge/async` instead.
- The protocol is internal and changes between releases.

## Decision

1. **M2 — reuse unmodified standard agents.** Implement the client side of the
   standard agent protocol in `crane-docker`/`crane-kube` (`AgentConnector`): P-256 key
   pair generated once and stored encrypted, the constant-token signature, optional
   `AGENT_SECRET`, TLS without verification but **with certificate pinning** on first
   contact (better than the reference behaviour). Supported agent versions pinned and
   covered by contract tests against agent containers in local Docker. For an imported
   environment, we import the source's private key (`/data/portainer.key`) so agents that pinned the old key keep
   trusting us (no TOFU reset needed). The per-request signing (2.45+) is implemented
   when we target the Kubernetes agent features that require it.
2. **M4 — edge agents.** Implement the polling/stack endpoints in `crane-compat` and the
   tunnel server. Start with the upstream `chisel` server as a sidecar process managed by
   us (MIT-licensed Go binary, shipped in the image); replace with a native Rust
   implementation (russh + tokio-tungstenite) later if worth it. Async mode after that.
3. **Own agent (`crane-agent`) — later, conditional.** Build it only when we need
   features the reference agent cannot provide (e.g. native metrics streaming, a richer
   file browser, mTLS with rotation, a documented protocol). It would speak a documented
   protocol: outbound mTLS websocket/HTTP2 to the server (no inbound port), multiplexed
   streams. The Helm chart's optional agent (ADR 0011) installs whichever agent the user picks.

## Alternatives

- Own agent from day one: forces every user to redeploy agents during migration, which
  defeats the drop-in goal.
- Never support the reference agents: same problem.

## Consequences

- Contract tests against pinned agent images (local Docker only) guard against protocol
  drift; release notes state supported agent versions.
- We keep a security note: the reference agent's constant-token signature is replayable;
  we recommend `AGENT_SECRET` and network restrictions, and our own agent will not have
  that property.
- Compose stacks on agent environments (amended 2026-12-14): the `docker` CLI cannot
  sign requests or pin the agent certificate, so each compose operation gets a local
  relay (unix socket in a fresh 0700 temporary directory) that forwards through our
  signed, pinned client and is removed when the operation ends. Upgrades (attach,
  BuildKit sessions) are not relayed, so compose `build:` sections do not work on
  agents yet.
- Kubernetes agents (amended 2026-12-14, verified against agent 2.27.9 on k3s): the
  unauthenticated `GET /ping` answers 204 with `Portainer-Agent` (version) and
  `Portainer-Agent-Platform` (`1` Docker, `2` Kubernetes); creation (native kinds
  `docker_agent`/`kubernetes_agent` and compatible `EndpointCreationType` 2) pins the
  certificate, pings over the pinned connection and stores the kind the agent reports
  (and its version). The agent proxies the Kubernetes API under `/kubernetes/*` with the
  usual signature headers and authenticates to the API server with its own service
  account (cluster-admin in the documented manifest); without `X-PortainerAgent-SA-Token`
  it does not impersonate anyone, so we send none and keep enforcing RBAC ourselves, as
  for kubeconfig environments. The agent also passes the Kubernetes exec upgrade
  (`v4.channel.k8s.io`) through `/kubernetes`, so pod exec and the kubectl shell use the
  same kube-rs client instead of the agent's own `/websocket/pod` (pod exec verified; the
  kubectl shell was not run, its image is not available offline). 2.27 needs no
  per-request signature for any of this. Our `kube::Client` for these environments is
  the signed, pinned engine client under kube's base-URI layer. Not supported: Helm (the
  `helm` CLI would need direct API access or a relay that signs, not built), and
  `X-PortainerAgent-Target` routing. The agent pins the first public key it sees, so an
  agent already used by another server must be restarted (or share `AGENT_SECRET`, or
  the imported key) before we can use it.
