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
  port 8000 with credentials AES-GCM-encrypted with a key derived from the EdgeID
  (corrected 2026-12-14: the key is the lowercase hex MD5 of the EdgeID, see below). Async mode posts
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
   Superseded 2026-12-14: the tunnel server is native Rust from the start (see the
   amendment at the end); no chisel binary is shipped.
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
  that property. Accepted by José on 2026-12-14: we keep the fixed-message signature
  as is (changing it would break unmodified agents), document the risk in
  `docs/agents.md` and recommend TLS everywhere: the agent's HTTPS port (pinned), an
  `https://` server URL for edge agents (so polls and the tunnel run over TLS), and
  `EDGE_INSECURE_POLL` only for self-signed test servers.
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
- Edge agents (amended 2026-12-14, CRANE-US-0056, verified against edge agent 2.27.9 in
  local Docker):
  - **Native tunnel instead of the chisel sidecar.** Shipping the upstream binary was
    not approved, and a sidecar means a second process to supervise, configure and
    secure. russh (0.66) was evaluated first and does not fit: its server cannot open
    channels of a custom type (chisel uses type `chisel`, not `direct-tcpip`) and does
    not hand unknown global requests (chisel's `config`, `ping`) to the handler. So
    `crane-server/src/tunnel/` holds a minimal SSH-2 server (curve25519-sha256 with
    strict key exchange, ssh-ed25519 host key, aes128/256-gcm@openssh.com, password
    authentication only, rekeying, per-channel window flow control) behind an axum
    websocket on `--tunnel-addr` (default `0.0.0.0:8000`, `--tunnel-port` overrides the
    port, `--tunnel-disabled`). About 1,700 lines; no new C dependency.
  - **Wire protocol (chisel v1.10, MIT, studied in prose):** websocket subprotocol
    `chisel-v3`, binary frames carry the raw SSH stream; client identification
    `SSH-chisel-v3-client`. After authentication the client sends the global request
    `config` whose payload is raw JSON `{Version, Remotes: [{LocalHost, LocalPort,
    RemoteHost, RemotePort, Reverse, …}]}`; the reply carries an error text on failure.
    For each connection to a reverse remote the server opens a channel of type `chisel`
    whose extra data is the raw `host:port` target (not an SSH string). `ping` → `pong`.
    The edge key's fingerprint is padded standard base64 of SHA-256 of the host key's
    wire blob (older agents compared an MD5 hex fingerprint; we only emit the new form).
    The host key (Ed25519 seed) is generated once and stored encrypted with the other
    secrets, so edge keys survive restarts.
  - **Poll protocol:** the agent sends `X-PortainerAgent-EdgeID`, `Portainer-Agent`
    (version), `Portainer-Agent-Platform` (1 Docker, 2 Kubernetes, 3 Podman) and
    `If-None-Match` (all cached ETags, comma-joined); on 304 it reuses the cached answer.
    Any non-success answer makes it drop its environment id and stacks, so unknown
    edge IDs get 403 without other side effects. The answer is `{status, port,
    checkin, credentials, schedules, stacks, edge_configurations}`; `credentials` is
    `user:password` sealed with AES-256-GCM (12-byte nonce prefixed, base64 without
    padding) under a key that is the 32 ASCII bytes of the lowercase hex MD5 of the
    EdgeID — not SHA-256 as stated above. The reverse remote is
    `R:<port>:<agent API address>`; the agent API behind the tunnel is plain HTTP but
    still requires the usual signature headers.
  - **Tunnel lifecycle:** per edge environment the server binds a loopback listener
    (`127.0.0.1:<random port>`, also the `port` sent to the agent) and points the
    environment's engine client at it. A connection there marks the tunnel wanted: the
    next poll answers `REQUIRED` with fresh credentials, the agent connects, and the
    pending connection is bridged over a `chisel` channel (wait up to
    min(3 × check-in + 20 s, 120 s)). While a session is up the poll says `ACTIVE`;
    after `--edge-tunnel-idle` seconds (default 300) without traffic the server closes
    it. The agent's chisel client does not reconnect and the agent believes its tunnel
    is open until it sees `IDLE`, so after a session ends (and after a server restart)
    the next poll that wants a tunnel answers `IDLE` once before `REQUIRED`, and a
    `REQUIRED` older than two check-ins plus 5 s is reset the same way.
  - **Edge ID pinned at creation (security review, 2026-12-14):** the server fixes the
    EdgeID when the environment is created (a random UUIDv4, or a UUID the
    administrator supplies: native `edge_id`, compatible form field `EdgeID`) and
    shows it with the `docker run` command. Polls must present exactly that ID
    (constant-time comparison); anything else, including a poll before any agent was
    seen, gets the same 403 (`Invalid Edge identifier`) as an unknown or non-edge
    environment. There is no first-poll association: an earlier version let the first
    poller claim an unassociated environment, and since the agent signature is a fixed
    message valid for every agent, the server would then have sent signed Docker
    requests to whoever polled first. The first valid poll only records the agent's
    version and platform (a Kubernetes platform header turns the kind into
    `kubernetes_edge_agent`), with an atomic JSON merge of the environment
    configuration (no read-modify-write).
    De-association (`PUT /api/endpoints/{id}/association`, administrators) therefore
    rotates the EdgeID to a new random UUID instead of freeing the environment for
    the next poller as the reference does: the old agent is refused at once, its
    tunnel is dropped, and an agent started with the new ID (shown in the agent
    command) takes over (2026-12-14).
  - **Status:** Heartbeat = a poll within two check-in intervals plus
    20 s; it drives `Status` and `Heartbeat` in the compatible API. Scheduled snapshots
    do not open tunnels (they keep the last data and refresh the status from the
    heartbeat); an explicit snapshot does. Compose stacks use the existing relay over
    the tunnel client.
  - **Security:** the EdgeID acts as a bearer secret (whoever has it can poll and
    decrypt the tunnel credentials), as in the reference, so only administrators see
    it (native `edge.edge_id`, compatible `EdgeID`; empty for everyone else). Tunnel
    credentials are per environment, single-use (a successful authentication uses them
    up), expire two check-in intervals plus 30 s after they are issued, are compared in
    constant time and never logged. While an environment has an open tunnel, another
    session is refused (at authentication, and again when it would become ready); the
    open one is never replaced. A session can only register the single reverse remote
    matching its environment's port; requests through the tunnel are still signed; the
    loopback listeners never leave 127.0.0.1.
  - **Limits:** at most 256 simultaneous tunnel connections, and 8 per source address
    (IPv6 counted per /64) until the tunnel is open: an open tunnel gives its
    per-address slot back, so many agents behind one NAT still connect. Excess
    connections are closed at accept. A connection must be upgraded (`101`) within the
    handshake time (30 s), whatever it was answered before (a keep-alive `/health`
    does not lift the deadline), and must then complete the SSH handshake,
    authentication and configuration within another 30 s; writes time out after 30 s;
    websocket messages and SSH packets are capped at 64 KiB (plus framing); at most 4
    packets are read ahead; output held back during a re-key is capped (4096 messages,
    4 MiB; while a re-key runs, channel writers wait instead of queueing), the client's
    data on a channel may not exceed the window we granted (2 MiB), and the window it
    grants us may not exceed 2^32 - 1 (RFC 4254 5.2), or the session is dropped. A
    session that ends in any way, a panic included, reports its tunnel closed (a drop
    guard), and a session whose task is gone never counts as open. The key exchange is a strict state machine
    (KEXINIT → ECDH init → NEWKEYS, one at a time); connection-layer messages are
    refused before authentication. Attacker-supplied strings (user names, refusal
    texts) are truncated and escaped before they reach a log line. The limits are
    hidden flags (`--tunnel-handshake-timeout`, `--tunnel-max-connections`,
    `--tunnel-max-per-ip`).
  - **Local host trust:** the loopback port that carries an environment's tunnel is
    reachable by any process on the server host, and its bytes go to the agent API
    unchanged. Checked against agent 2.27.9 (real agent test): the agent verifies the
    signature on requests that arrive through the tunnel (an unsigned request gets
    403); only its unauthenticated `/ping` answers. The signature is the constant
    token described above, so a local process able to observe loopback traffic (root)
    could replay it; that is already full control of the server host. The ports are
    bound to 127.0.0.1 only.
  - **Not supported yet:** edge stacks, edge jobs, edge configurations (their agent
    endpoints answer 404 after the edge-ID check; we never announce any), automatic
    onboarding with a global key (`POST /api/endpoints/global-key` → 400), edge groups
    and the waiting room. Async mode: see below.
- Async edge agents (amended 2026-12-14, CRANE-US-0057, verified against edge agent
  2.27.9 in local Docker). Async mode is not part of the reference CE API; José asked
  for it anyway. The protocol was learned by observing the agent image's requests
  against a capture server and from a prose description of the agent's public
  (zlib) code; nothing was copied.
  - **Wire protocol:** the agent (`EDGE_ASYNC=1`) never opens a tunnel. It posts JSON
    to `POST /api/endpoints/edge/async` with the usual edge headers; the body is
    `{endpointId, metaFields, commandTimestamp?, snapshot?}`, gzip-compressed
    (`Content-Encoding: gzip`) when it carries a snapshot. The answer must be 200 with
    `{pingInterval, snapshotInterval, commandInterval}` (nanoseconds), `endpointID`,
    `commands` and `needFullSnapshot`; a non-200 makes it forget its environment.
    Until it gets non-zero intervals it pings once a minute (its "fail-safe"), so the
    first request arrives about 60 s after start. We answer ping and command interval
    = the check-in interval, snapshot interval = `--edge-async-snapshot-interval`
    (default 60 s).
  - **Snapshots:** the first is a full `docker` object (the reference DockerSnapshot:
    summary counts, `DockerSnapshotRaw` with containers, images, volumes, networks,
    info and version, `DiagnosticsData`); later ones are RFC 6902 `dockerPatch`
    operations against that **same** full snapshot plus `dockerHash`, the 32-bit
    FNV-1a of its exact bytes. We keep those bytes as the baseline (table
    `edge_async_snapshots`) and the patched result as current; a hash that does not
    match (the agent silently moves its baseline after an empty diff) or a patch that
    does not apply answers `needFullSnapshot`, and the agent resends a full one at
    once. The stored environment snapshot is the summary without the raw data. A
    Kubernetes agent sends a full `kubernetes` object each time; only its summary is
    kept (no Kubernetes API for async environments).
  - **Commands:** queued per environment (table `edge_async_commands`) with strictly
    increasing nanosecond timestamps. Command polls carry `commandTimestamp`, the
    timestamp of the last command the agent ran; we drop everything up to it and hand
    out the rest (50 at a time). Pings get no commands. The agent reports no result
    per command; the next snapshot shows the effect.
  - **Docker API of an async environment** (after the usual permission checks): reads
    of `/_ping`, `/version`, `/info`, `/containers/json` (`all`), `/images/json`,
    `/volumes` and `/networks` come from the current snapshot (lists filtered for
    ownership-restricted roles); container start, stop, restart, kill and delete,
    image delete and volume delete become commands (202); anything else answers 501.
    Writes are refused to ownership-restricted roles, since ownership cannot be
    checked without inspecting the engine. Everything that needs the engine (stacks,
    exec, logs, explicit snapshots, Kubernetes) fails fast with a clear error instead
    of waiting for a tunnel.
  - **Mode and authentication:** an environment is async while its agent uses the async
    endpoint (config `edge_async`; a poll of `/edge/status` turns it back); there is no
    creation flag. The caller is matched to an environment by its pinned edge ID
    (constant-time) before the body is read or decompressed (bodies up to 32 MiB,
    64 MiB decompressed), and a body naming another environment is refused.
    Agents started with a global key (no `endpointId`) are matched the same way.
    De-association also clears the queue and the snapshot. Compatible view:
    `Edge {AsyncMode, PingInterval, SnapshotInterval, CommandInterval}` and the list
    filter `edgeAsync`.
  - **Not supported:** edge stacks, jobs, logs and configurations over async commands
    (no edge stacks yet), metaFields (edge groups, tags), container create and
    everything else the agent cannot run.
