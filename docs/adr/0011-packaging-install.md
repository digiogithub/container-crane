# 0011 — Packaging: image, Helm chart for k3s, compose

Status: Accepted (2026-12-14)

## Context

Installs must be easy on k3s (Helm) and on standalone Docker hosts (compose), and a swap
from the reference product should need only an image change plus, at most, a few flags.

## Decision

### Container image
- Multi-stage build: web UI (pnpm) → WASM (wasm-pack) → Rust release binary →
  minimal runtime (distroless/cc or Alpine with musl) containing `container-crane`,
  `docker` compose plugin + CLI and `helm` (ADR 0012), CA certificates.
- Runs as non-root where possible; Docker socket access needs the socket's group (or
  root when the host requires it; documented).
- Ports 9000 (HTTP), 9443 (HTTPS, self-signed by default), 8000 (edge tunnel, only when
  edge is enabled). Volume `/data`.

### Helm chart `charts/container-crane` (k3s defaults)
- `Deployment` with 1 replica, `Recreate` strategy (SQLite is single-writer).
- `PersistentVolumeClaim` (default `storageClassName: local-path`, 10Gi).
- `ServiceAccount` + `ClusterRole`/`ClusterRoleBinding` (cluster-admin by default for
  local cluster management; `rbac.minimal=true` restricts to what we need) — so the local
  cluster is managed in-cluster without a kubeconfig.
- `Service` ClusterIP (optionally NodePort 30777/30779 to mirror the reference chart),
  `Ingress` with `ingressClassName: traefik` enabled by default, TLS optional
  (cert-manager annotations configurable).
- Optional `agent` (ADR 0010) disabled by default. Amended 2026-12-14 (CRANE-US-0061):
  the reference Kubernetes agent runs as a single-replica Deployment (it reaches every
  node through the API, so a DaemonSet is not needed), with a cluster-admin
  ServiceAccount, a NodePort Service (30778) and a headless Service for peer discovery;
  `agent.secretName` sets `AGENT_SECRET`. `server.enabled=false` installs only the agent
  on clusters another instance manages. Verified with `helm install` on k3s and the
  `kube_agent` contract test, with and without the shared secret.
- Values for admin password secret, OAuth secrets (existingSecret), resources, image,
  extra env, `importPortainer` (point at an existing PVC to import from).
- `helm lint` + `helm template` snapshot tests in CI; install test on a throwaway k3s in local Docker (`scripts/chart-install-test.sh`, k3d not required).

### Compose
- `deploy/compose/compose.yaml`: image, ports 9000/9443/8000, `/var/run/docker.sock`
  mount, named volume `crane_data:/data`, restart policy.
- Swap guide: stop the old container, start ours with the old volume mounted at `/data`;
  first start imports (ADR 0009).

### Publishing (2026-12-14)
- Public repository `github.com/digiogithub/container-crane`. A tag `vX.Y.Z` runs
  `.github/workflows/release.yml`: it checks that the tag, the workspace version
  (`Cargo.toml`) and the chart `version`/`appVersion` agree; builds the image natively
  on amd64 and arm64 runners and joins them in one manifest
  `ghcr.io/digiogithub/container-crane:{X.Y.Z, X.Y, latest}`; lints and packages the
  chart and pushes it as `oci://ghcr.io/digiogithub/charts/container-crane:X.Y.Z`; and
  creates a GitHub release with the chart `.tgz` and install notes. Releases are cut
  only when the owner asks.

## Consequences

- Chart and compose are part of every milestone's definition of done when they change.
