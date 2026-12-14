# Portainer feature analysis (clean-room reference)

Status: research document, Phase 1. Written 2026-12-14.

This document inventories the behaviour, public API and on-disk formats of Portainer so that
container-crane can be built as a drop-in replacement. It is a clean-room study: everything
here comes from public documentation, the published OpenAPI specification, public READMEs,
Terraform provider documentation and observable behaviour. No Portainer source code or assets
are copied into container-crane; where this document quotes a constant (bucket names, header
names, enum values, default paths) it does so because those values are part of the external
interface an importer or API-compatible server must honour.

Anything marked **(unverified)** is an inference or recollection that was not confirmed against
a primary source during this research and must be checked against a live instance before we
rely on it.

---

## 1. Summary and scope

### 1.1 Editions

| Edition | Licence | Notes |
|---|---|---|
| Community Edition (CE) | zlib | Image `portainer/portainer-ce`. Our baseline for parity. |
| Business Edition (BE, internally "EE") | Commercial (free tier "3/5 nodes free" historically) | Image `portainer/portainer-ee`. Adds RBAC roles, audit logs, registry browsing, S3/Azure backup, policies, GitOps extras, etc. The documentation site now mixes BE and CE pages and marks BE-only features inline. |

Internally Portainer distinguishes three edition values (`1` CE, `2` BE, `3` EE) in its version
record; an importer will see `Edition: 1` for CE databases.

### 1.2 Versions considered

- **Current LTS line: 2.45.x** (2.45.0 released 2026-08-27, 2.45.5 on 2026-12-09). The API spec
  used for this document is the official CE OpenAPI 3.0 spec for **2.45.5**, published at
  `https://api-docs.portainer.io/?edition=ce` (the SwaggerHub page is no longer maintained).
- **Previous LTS: 2.39.x** (still receiving security backports, 2.39.9 on 2026-11-18).
- A **3.x STS line** exists (docs reference "3.1 STS" alongside 2.45.4 LTS, and the Terraform
  provider has attributes documented as "Portainer 3.0 or later"). Its feature set and API delta
  were not analysed here **(unverified: scope of 3.x changes)**.
- The OpenAPI history on api-docs goes back to 2.27.9; anything older is covered only via docs.

### 1.3 Headline findings that shape our architecture

1. The API is mostly a **reverse proxy**: Docker Engine API under `/api/endpoints/{id}/docker/*`
   and Kubernetes API under `/api/endpoints/{id}/kubernetes/*`, plus a Portainer-specific API
   for its own objects (environments, stacks, users, teams, registries, settings...) and a
   growing set of Kubernetes "helper" endpoints under `/api/kubernetes/{id}/...`.
2. Auth: `POST /api/auth` returns `{"jwt": "..."}`; clients send `Authorization: Bearer <jwt>`
   **or** `X-API-Key: ptr_...` (never both). The browser UI uses an HttpOnly cookie
   `portainer_api_key` plus origin-based CSRF checks.
3. JSON fields are **PascalCase** for most domain objects (`Id`, `Name`, `Type`, `URL`,
   `GroupId`, `TagIds`, `Status`), with notable camelCase/snake_case exceptions. Because Go's
   JSON decoder is case-insensitive, real clients send mixed casing (`stackFileContent`,
   `swarmID`); **our decoder must accept field names case-insensitively**.
4. Integer enums everywhere (endpoint types 1..7, stack types 1..3, user roles 1/2, resource
   control types 1..9, registry types 1..8, stack status 1..4).
5. Data store is a single **bbolt** file `/data/portainer.db` (or `/data/portainer.edb` when
   encrypted), JSON values, 8-byte big-endian integer keys; optional AES-256-GCM per-value
   encryption with key = SHA-256 of the secret file contents.
6. Agents authenticate Portainer by an **ECDSA P-256 signature** over a fixed message, with the
   server key pair persisted at `/data/portainer.key` / `/data/portainer.pub`. Reusing existing
   agents after a migration requires importing that key pair (and the chisel tunnel key for
   Edge agents).
7. Since 2.41.0, Docker stack create/update/redeploy are **asynchronous**: the API returns
   after persisting and sets `Status = 3 (Deploying)`; concurrent operations get `409`.

---

## 2. Feature inventory

Priority legend for container-crane: **MVP** (first usable release: Docker + Kubernetes core +
auth/SSO + Helm chart), **M2** (second milestone), **Later**, **Skip**.

### 2.1 Environments (endpoints), groups, tags, environment settings, snapshots

| Feature | CE/BE | Notes | Priority |
|---|---|---|---|
| Local Docker via socket (`/var/run/docker.sock`, `//./pipe/docker_engine`) | CE | `EndpointType=1`, created with `EndpointCreationType=1` and empty `URL`. | MVP |
| Docker API over TCP, optional TLS (CA / client cert / key, skip verify) | CE | `EndpointType=1`, `URL=tcp://host:2375`; TLS files uploaded via multipart or `/api/upload/tls/{certificate}`; stored under `/data/tls/{endpointId}/`. | MVP |
| Portainer Agent on Docker / Swarm | CE | `EndpointType=2`; agent listens on 9001 (HTTPS, self-signed); Portainer signs each request. Enables volume browsing, host file browsing, multi-node Swarm aggregation. | M2 (own agent) |
| Edge Agent standard (Docker/Swarm, Kubernetes) | CE | `EndpointType=4` (Docker) / `7` (Kubernetes). Agent polls Portainer over HTTPS; reverse tunnel on 8000 opened on demand. | M4 — done (2026-12-14): polling, association, heartbeat, native chisel-compatible tunnel (ADR 0010); edge stacks/jobs not yet |
| Edge Agent async | CE (basic) / BE (extras) | Agent never opens a tunnel; it pushes snapshots and pulls commands at intervals (`PingInterval`, `SnapshotInterval`, `CommandInterval`). UI is read-only snapshot browsing. | Later |
| Local Kubernetes (Portainer running in-cluster with ServiceAccount) | CE | `EndpointType=5`, `EndpointCreationType=5`. Uses in-cluster config. | MVP |
| Kubernetes via Agent | CE | `EndpointType=6`; agent deployed in `portainer` namespace, NodePort 30778 or LoadBalancer 9001. | M2 |
| Kubernetes via kubeconfig import | BE | "Import existing Kubernetes environment" from kubeconfig is BE-only. For us this is the natural way to add a remote cluster without an agent. | MVP (as OSS feature) |
| Kubernetes cluster provisioning (KaaS, MicroK8s, Omni/Talos, KubeSolo) | BE | KaaS removed 2.43, MicroK8s removed 2.41; Omni and KubeSolo current BE. | Skip |
| Podman environments | CE | `ContainerEngine: "podman"` with socket/agent/edge; Docker-compatible API. | M2 |
| Azure ACI | CE (legacy) | `EndpointType=3`; Azure credentials fields still in API. | Skip |
| Nomad | removed | Deprecated and removed in 2.20.0. | Skip |
| Environment groups | CE | Default group `Id=1` "Unassigned". Groups carry tags and user/team access policies inherited by member environments. | MVP |
| Tags | CE | Free-form tags (`org/acme` style). Assigned to environments and groups; used by Edge groups (dynamic membership) and home page filters. | MVP |
| Environment access (users/teams per environment or group) | CE (simple), BE (role per assignment) | `UserAccessPolicies` / `TeamAccessPolicies` maps `{id: {RoleId}}`. In CE the RoleId is effectively ignored (standard access). | MVP |
| Environment security settings (Docker) | CE | Per-environment toggles for non-admins: bind mounts, privileged, host namespaces (pid), device mapping, capabilities, sysctl, security-opt, stack management, volume browser, host management features; GPU management. | MVP |
| Snapshots | CE | Periodic (default `5m`) snapshot of every environment (counts, containers, images, volumes, Swarm info, k8s nodes) stored in the `snapshots` bucket; drives the home page and offline browsing. `POST /api/endpoints/snapshot` (all) or `/{id}/snapshot`. | MVP (cheaper design: on-demand + cache) |
| Snapshot browsing for offline / async Edge | CE | Browse last-known state when environment is down. | Later |
| Home page with grouping/sorting by group, platform, health | CE (2.45) | Filters, search, status, agent version, "outdated" agents. | MVP |
| Environment wizard (guided add) | CE | Docker/Swarm/Podman/K8s/ACI with copy-paste install commands. | MVP (simpler) |
| Auto Edge environment creation (AEEC) | BE | Agents self-register with a shared key. | Later |
| Edge "waiting room" / trust on first connect | CE | Untrusted edge agents wait for approval unless `--edge-trust-on-first-connect`. | Later |
| Edge groups (static and dynamic by tag) | CE | Used to target Edge stacks/jobs. | Later |
| Edge jobs (cron scripts on hosts) | CE | Scripts run on Edge hosts, logs collected. | Later |
| Edge configurations, update schedules, stagger | BE | Remote agent updates, config file push. | Skip |
| Fleet governance policies (security, RBAC, registry, setup, cleanup, PSS, network, observability, banner/change confirmation) | BE | Templated settings applied to environment groups. | Later (selected: setup + cleanup) |
| Recommendations view | BE (2.45) | Lints environment configuration. | Later |
| Alerting (rules, Slack/email/Teams) | BE | GA in 2.39. | Later |
| SSRF allowlist for proxy destinations | CE+BE (2.45) | Enforce/audit modes; added after security fixes. | M2 (design in from day one) |

### 2.2 Docker standalone

| Feature | CE/BE | Notes | Priority |
|---|---|---|---|
| Dashboard | CE | Counters: stacks, containers (running/stopped/healthy/unhealthy), images (+size), volumes, networks, GPUs. Helper `GET /api/docker/{environmentId}/dashboard`. | MVP |
| Container list | CE | Filters, quick actions (start, stop, kill, restart, pause, resume, remove), ownership column, stack column, published ports as links using `PublicURL`, "image up to date" indicator (optional, per environment). | MVP |
| Create container (form) | CE | Image + registry selection, "always pull", ports, access control, command/entrypoint, env (with file import), labels, restart policy, volumes (bind/named), network (mode, hostname, DNS, MAC, IPv4/IPv6), runtime & resources (privileged, init, devices, sysctls, shm, GPU, CPU/mem limits, capabilities). | MVP |
| Edit / duplicate container | CE | Recreate with changed settings (Portainer has `POST /api/docker/{id}/containers/{cid}/recreate` with optional pull). | MVP |
| Logs | CE | Follow, timestamps, since, tail lines, wrap, search filter (client side), download. | MVP (much better: virtualised, regex, multi-container) |
| Stats | CE | Live CPU/memory/network/IO charts and process list (top). | MVP |
| Inspect | CE | Raw JSON tree. | MVP |
| Exec console | CE | Choose command (`/bin/sh`, `/bin/bash`, custom), user; xterm via websocket `/api/websocket/exec`. | MVP |
| Attach console | CE | `/api/websocket/attach`. | MVP |
| Container ownership change | CE | Resource control on container. | MVP |
| Container webhooks (redeploy/pull on POST) | BE | | M2 |
| Images: list, pull (with registry), remove, tag, inspect with layers/history | CE | | MVP |
| Images: build (web editor, upload tarball, URL) | CE | Uses Docker build API via proxy. | M2 |
| Images: import (tar upload) / export (download tar) | CE | | M2 |
| Images: prune dangling/unused, cleanup policies | CE (manual) / BE (policies, 2.45) | | MVP (manual prune) |
| Networks: list, create (bridge, overlay, macvlan, ipvlan; IPAM; labels; access control), remove, connect/disconnect container | CE | | MVP |
| Volumes: list, create (driver, options, NFS/CIFS helpers), remove, "unused" filter | CE | | MVP |
| Volume browse (list/download/upload/rename/delete files) | CE (requires Agent or Swarm) | Agent `/browse/*` endpoints; proxied as `/api/endpoints/{id}/docker/v2/browse/*`. | M2 (via our agent or a helper container) |
| Events | CE | Docker events list. | MVP (live stream) |
| Host info / engine details | CE | Engine version, OS, CPU, memory, storage driver, plugins; host filesystem browser (agent). | MVP |
| Host setup / environment settings | CE | Security toggles, GPU, image-indicator. | MVP |
| Registry usage on pulls | CE | UI picks a registry; server injects `X-Registry-Auth` based on stored credentials. Clients may send `X-Registry-Auth: base64({"registryId": N})`. | MVP |
| Per-environment registry access | CE | `PUT /api/endpoints/{id}/registries/{registryId}` (which users/teams may use a registry on that environment). | M2 |
| Docker Hub pull-limit indicator | CE | `GET /api/endpoints/{id}/dockerhub/{registryId}`. | Later |
| Hidden containers by label | CE | `--hide-label` / settings `BlackListedLabels`. | M2 |
| Templates (app templates, custom templates) | CE | See 2.6. | M2 |
| GPU management | CE (toggle) / BE (k8s GPU view) | | Later |

### 2.3 Docker Swarm

| Feature | CE/BE | Notes | Priority |
|---|---|---|---|
| Cluster overview | CE | Swarm ID, nodes, managers, leader. | M2 |
| Cluster visualizer | CE | Node x task matrix. | M2 |
| Nodes: list, inspect, availability (active/pause/drain), role (promote/demote), labels | CE | | M2 |
| Services: list, create (form: image, scheduling mode replicated/global, replicas, ports ingress/host, env, labels, mounts, networks, secrets, configs, resources, placement constraints & preferences, restart, update/rollback config, logging driver), update | CE | | M2 |
| Services: scale, force update (redeploy), rollback | CE | `PUT /api/endpoints/{id}/forceupdateservice` is Portainer-specific (pull + force update). | M2 |
| Service logs, tasks list and status | CE | | M2 |
| Service webhooks (CI redeploy) | CE | `POST /api/webhooks` (`WebhookType=1`), public trigger `POST /api/webhooks/{token}`; BE adds env var overrides via query. | M2 |
| Configs (create, inspect, clone, remove) | CE | | M2 |
| Secrets (create, remove; values write-only) | CE | | M2 |
| Swarm stacks (compose v3 deploy) | CE | `StackType=1`; requires `SwarmID`. | M2 |
| Agent-based multi-node aggregation | CE | Agent merges `containers/json`, `images/json`, `volumes`, `networks` from every node; `X-PortainerAgent-Target` header targets a node. | M2 |

### 2.4 Kubernetes (in depth)

Portainer's Kubernetes UI is built around its own "Application" abstraction (a workload plus
its services, ingresses, config and volumes) on top of native objects. Since 2.45 there are
also native resource views (Deployments, Pods, Jobs, CRDs, storage classes) and native helper
APIs. Kubernetes is the area where container-crane must be strongest.

#### 2.4.1 Cluster setup and configuration (per-environment settings)

Stored in `Endpoint.Kubernetes.Configuration`.

| Feature | CE/BE | Notes | Priority |
|---|---|---|---|
| Allow external load balancer (Service type LoadBalancer) | CE | `UseLoadBalancer`. | MVP |
| Ingress controllers: auto-detect ingress classes, allow/block each | CE | `IngressClasses[] {Name, Type, Blocked, BlockedNamespaces}`; `GET/PUT /api/kubernetes/{id}/ingresscontrollers`. | MVP |
| Allow ingress class "none" | CE | `AllowNoneIngressClass`. | MVP |
| Ingress availability per namespace | CE | `IngressAvailabilityPerNamespace`; `/namespaces/{ns}/ingresscontrollers`. | M2 |
| Only admins may deploy ingresses | CE | Affects generated RBAC (portainer-edit drops ingress verbs). | M2 |
| Restrict default namespace to admins | CE | `RestrictDefaultNamespace`. | MVP |
| Restrict secret contents for non-admins (UI only) | CE | | M2 |
| Resource over-commit + percentage | CE | `EnableResourceOverCommit`, `ResourceOverCommitPercentage`; governs namespace quota limits vs cluster capacity. | M2 |
| Use metrics API (metrics-server) | CE | `UseServerMetrics`; enables CPU/memory graphs. | MVP |
| Storage classes enabled for users, access modes, volume expansion | CE | `StorageClasses[] {Name, AccessModes, Provisioner, AllowVolumeExpansion}`. 2.45: set default storage class, delete storage classes. | MVP |
| Change window for GitOps updates | BE | | Later |
| Deployment options: enforce code-based deployment (hide forms), allow web editor/custom templates, allow URL manifests; global + per-env override | CE (global), BE (per-env override) | `Settings.GlobalDeploymentOptions`. | M2 |
| Node shell (root shell on node host OS), admin-only, disabled by default | BE? (2.45) **(unverified edition)** | Runs a privileged pod on the node. | Later |
| Service account image pull secrets management | CE (2.45) | `PUT .../service_accounts/{name}/image_pull_secrets`. | M2 |
| Pod Security Standards / network policy / k8s RBAC policies | BE | | Later |

#### 2.4.2 Namespaces

| Feature | CE/BE | Notes | Priority |
|---|---|---|---|
| List namespaces (system namespaces flagged, toggle "show system") | CE | `GET /api/kubernetes/{id}/namespaces`; system flag via `PUT .../namespaces/{ns}/system`. | MVP |
| Create namespace with resource quota (CPU/memory limits), load balancer quota, storage quotas per storage class, registries allowed | CE | `POST /api/kubernetes/{id}/namespaces`. Portainer creates a ResourceQuota named `portainer-rq-<ns>` **(unverified name)**. | MVP |
| Edit / delete namespace | CE | `PUT /api/kubernetes/{id}/namespaces/{ns}`, `DELETE /api/kubernetes/{id}/namespaces` (body = list). | MVP |
| Namespace access (users/teams) | CE | Portainer creates per-user ServiceAccounts and RoleBindings in the namespace; requires cluster RBAC enabled. | MVP |
| Namespace YAML view, events, applications in namespace | CE | | MVP |

#### 2.4.3 Applications

| Feature | CE/BE | Notes | Priority |
|---|---|---|---|
| Applications list (all namespaces; status, image, type, published ports, stack, owner) | CE | `GET /api/kubernetes/{id}/applications`. | MVP |
| Form-based create: name, image (+registry), namespace, stack name, env vars, ConfigMaps/Secrets as env or files, persisted folders (PVCs with storage class/size, or shared), resource reservations (CPU/mem), deployment type (replicated -> Deployment, or StatefulSet when persisting per-instance, global -> DaemonSet), replicas, auto-scaling (HPA), placement (node affinity/labels), publishing (ClusterIP / NodePort / LoadBalancer services; ingress rules) | CE | The form hides kind selection behind "replicated/global" and persistence choices. | MVP (form for Deployment/StatefulSet/DaemonSet with explicit kind choice) |
| Form-based edit, redeploy, rollback to previous revision | CE | 2.45 adds native deployment rollback/scale APIs. | MVP |
| Application details: pods/containers, events, YAML, logs, console, stats (metrics-server), resource placement, services and ingresses | CE | | MVP |
| Manifest-based create: web editor, upload, URL, custom template, Git repository | CE | Creates a Portainer "stack" of `StackType=3`. Compose-format conversion (Kompose) removed in 2.17. | MVP |
| GitOps for manifests: polling interval, webhook, force redeploy, re-pull images, change window (BE) | CE (polling/webhook), BE (extras) | Same machinery as Docker git stacks. | M2 |
| Application webhooks (redeploy on POST) | BE | | M2 |
| Helm-installed apps shown with chart/version, upgrade/rollback, values edit | CE | | MVP |
| Remove application | CE | | MVP |
| Jobs / CronJobs lists and delete | CE | `/api/kubernetes/{id}/jobs`, `/cron_jobs`. | M2 |
| Custom resources / CRDs (list, inspect) | CE (2.39+) | | M2 |
| GPU view for nodes and workloads | BE | | Later |

#### 2.4.4 Services, ingresses, configurations, volumes

| Feature | CE/BE | Notes | Priority |
|---|---|---|---|
| Services list (cluster-wide and per namespace), create/update/delete | CE | Helper endpoints under `/api/kubernetes/{id}/services` and `/namespaces/{ns}/services`. | MVP |
| Ingresses list, create via form (host, path, TLS secret, ingress class, annotations), via manifest, delete | CE | | MVP |
| Gateway API (gateways, HTTPRoutes) | BE/2.45+ **(unverified edition)** | Terraform has `portainer_kubernetes_gateway`. | Later |
| ConfigMaps: list, create (key/value, file upload), edit, delete | CE | | MVP |
| Secrets: list, create (Opaque, TLS, dockerconfigjson, etc.), edit, delete; usage by applications | CE | | MVP |
| Volumes view: PVCs with owning application, storage class, size; resize; delete | CE | 2.45 restructured into separate PV, PVC and StorageClass views. | MVP |
| PersistentVolumes: list, inspect, reclaim policy change, delete | CE (2.45) | | M2 |
| Storage classes: list, set default, delete | CE (2.45) | | M2 |

#### 2.4.5 Helm

| Feature | CE/BE | Notes | Priority |
|---|---|---|---|
| Global Helm repository (default `https://charts.bitnami.com/bitnami`) | CE | `Settings.HelmRepositoryURL`. | MVP |
| User Helm repositories | CE | `GET/POST/DELETE /api/users/{id}/helm/repositories`. | MVP |
| Search charts, show chart info (values, readme) | CE | `GET /api/templates/helm?repo=`, `GET /api/templates/helm/{command}` (command = values/readme/chart). | MVP |
| Install chart (name, namespace, values YAML, version, atomic, dry-run) | CE | `POST /api/endpoints/{id}/kubernetes/helm`. | MVP |
| List releases, inspect release, history, rollback, uninstall | CE | `/api/endpoints/{id}/kubernetes/helm/{release}[/history|/rollback]`. | MVP |
| Upgrade release (edit values, change version) | CE | Via install endpoint with existing name **(unverified exact semantics)**. | MVP |
| Helm charts from Git repository, sync tracking | BE (2.39) | | M2 |
| OCI Helm registries | **(unverified)** | | M2 |
| CA file for Helm repos | BE | | M2 |

#### 2.4.6 Nodes and cluster

| Feature | CE/BE | Notes | Priority |
|---|---|---|---|
| Cluster overview: nodes, CPU/memory reservation vs capacity, live usage | CE | `/api/kubernetes/{id}/dashboard`, `/nodes_limits`, `/max_resource_limits`, `/metrics/nodes`. | MVP |
| Node details: labels, taints, conditions, capacity, allocations, events, YAML, applications on node | CE (YAML edit is BE) | | MVP |
| Cordon / uncordon, drain (with options in 2.45) | CE | `POST /api/kubernetes/{id}/nodes/{name}/drain`; cordon via proxy patch. | MVP |
| Node labels/taints editing | CE | | M2 |
| Cluster version and capabilities | CE | `GET /api/kubernetes/{id}/version`. | MVP |

#### 2.4.7 RBAC and access

| Feature | CE/BE | Notes | Priority |
|---|---|---|---|
| Portainer roles mapped to k8s RBAC | BE (roles), CE (admin vs standard user) | See role mapping table below. | MVP (our own RBAC design, mapped similarly) |
| View cluster roles, cluster role bindings, roles, role bindings, service accounts; delete | CE (2.2x+) | `/api/kubernetes/{id}/clusterroles`, `/clusterrolebindings`, `/roles`, `/rolebindings`, `/serviceaccounts` plus `.../delete`. | MVP |
| Native k8s RBAC policies (create roles/bindings by policy) | BE (2.45) | | Later |
| Scoped kubeconfig | BE **(unverified)** | Terraform `portainer_kubernetes_scoped_kubeconfig`. | M2 |

Portainer BE role-to-Kubernetes mapping (from public docs). Portainer creates cluster roles
`portainer-basic`, `portainer-view`, `portainer-edit`, `portainer-helpdesk`,
`portainer-cluster-operator`, `portainer-namespace-operator` and binds per-user ServiceAccounts:

| Portainer role | ClusterRoleBinding | Namespace RoleBindings |
|---|---|---|
| Environment Administrator | `cluster-admin` | n/a |
| Operator | `portainer-basic` | `portainer-view`, `portainer-helpdesk`, `portainer-cluster-operator` (all non-system namespaces) |
| Namespace Operator | `portainer-basic` | `portainer-view`, `portainer-helpdesk`, `portainer-namespace-operator` (assigned namespaces) |
| Standard User | `portainer-basic` | `portainer-edit`, `portainer-view` (assigned namespaces) |
| Helpdesk | `portainer-basic` | `portainer-view`, `portainer-helpdesk` (all non-system namespaces) |
| Read-only | `portainer-basic` | `portainer-view` (assigned namespaces) |

`portainer-basic` grants get/list on namespaces and nodes, list on storageclasses and
ingressclasses, and node metrics. `portainer-edit` grants create/delete/patch/update on core
workload objects (pods/exec, configmaps, secrets, services, PVCs, apps/*, batch/*, HPA, PDB,
ingresses unless "admins only ingress" is set). In CE, non-admin users behave like the
"Standard User" row **(unverified for CE)**.

#### 2.4.8 Shell, kubeconfig, logs, events, exec

| Feature | CE/BE | Notes | Priority |
|---|---|---|---|
| kubectl shell in the browser | CE | `GET /api/websocket/kubernetes-shell?endpointId=`. Portainer starts a pod from `portainer/kubectl-shell:<version>` (override `--kubectl-shell-image` / `KUBECTL_SHELL_IMAGE` / settings) preloaded with a kubeconfig for the user's permissions; includes kubectl, helm, bash completion, jq, wget (curl removed 2.45.4). | MVP |
| Kubeconfig download | CE | `GET /api/kubernetes/config?ids=&excludeIds=`. Server URL is Portainer itself (`https://<portainer>:9443/api/endpoints/{id}/kubernetes`), one context and one token per environment, token only valid for the k8s proxy of that environment (403 "The token scope is not allowed on this route" elsewhere). Only offered over HTTPS. Expiry from `Settings.KubeconfigExpiry` (default `"0"` = never). | MVP |
| Pod logs (container picker, follow, previous) | CE | Via k8s proxy or `GET /api/kubernetes/{id}/namespaces/{ns}/pods/{name}/log`. | MVP |
| Pod exec console | CE | `GET /api/websocket/pod?endpointId=&namespace=&podName=&containerName=&command=`. | MVP |
| Events (cluster, namespace, object) | CE | `/api/kubernetes/{id}/events`, `/namespaces/{ns}/events`. | MVP |
| Describe (kubectl describe equivalent) | CE (2.4x) | `GET /api/kubernetes/{id}/describe`. | M2 |
| Pod restart, delete | CE | `POST .../pods/{name}/restart`. | MVP |
| Manifest dry-run validation | CE (2.45) | `POST /api/kubernetes/{id}/manifests/dry_run`. | M2 |

### 2.5 Stacks

| Feature | CE/BE | Notes | Priority |
|---|---|---|---|
| Compose stacks (standalone) from web editor | CE | `StackType=2`. Files stored under `/data/compose/{stackId}/docker-compose.yml`. Compose project name = stack name. | MVP |
| Compose stacks from upload | CE | multipart `file`. | MVP |
| Compose stacks from Git (URL, ref, compose path, additional files, auth by username/token or shared credential) | CE | Multiple compose files supported (`AdditionalFiles`). 2.45 moves Git URL/credentials into "GitOps Sources" (`SourceID`). | MVP |
| GitOps auto-update: polling interval, webhook, force redeploy, re-pull images | CE | `AutoUpdate {Interval, Webhook (UUID), ForceUpdate, ForcePullImage, JobID}`; webhook `POST /api/stacks/webhooks/{uuid}` (public). | MVP (polling + webhook) |
| Relative path volumes (clone repo to host path) | BE | | M2 |
| Environment variables (list, `.env` upload, `stack.env` file convention) | CE | `Env: [{name, value}]`. Portainer writes `stack.env` into the project dir for `env_file` usage **(unverified detail)**. | MVP |
| Edit stack (editor, update env, prune, re-pull & redeploy) | CE | `PUT /api/stacks/{id}?endpointId=`. | MVP |
| Start / stop stack | CE | `POST /api/stacks/{id}/start|stop?endpointId=`. | MVP |
| Duplicate / migrate / rename stack to another environment | CE | `POST /api/stacks/{id}/migrate`. | M2 |
| Associate orphaned stack to environment | CE | `PUT /api/stacks/{id}/associate`. | Later |
| "External" stacks (deployed outside Portainer, limited control) | CE | Detected via compose labels. | MVP (read-only + adopt) |
| Create template from stack | CE | | M2 |
| Stack webhooks for non-git stacks (re-pull images) | BE | | M2 |
| Swarm stacks | CE | `StackType=1` with `SwarmID`. | M2 |
| Kubernetes manifest stacks | CE | `StackType=3` with `Namespace`; from string, repository, URL. | MVP |
| Edge stacks (compose or k8s to Edge groups, status per environment, rollback BE) | CE | `/api/edge_stacks/*`. | Later |
| Async deployment status | CE (2.41+) | `Status`: 1 active, 2 inactive, 3 deploying, 4 error; `DeploymentStatus[]` history with messages; 409 on concurrent operations. | MVP |

### 2.6 App templates and custom templates

| Feature | CE/BE | Notes | Priority |
|---|---|---|---|
| App templates from a JSON URL | CE | Default `https://raw.githubusercontent.com/portainer/templates/v3/templates.json`; settings `TemplatesURL`, CLI `--templates`. | M2 |
| Format v2/v3 | CE | Document `{"version": "3", "templates": [...]}`. Template `type`: 1 container, 2 Swarm stack, 3 Compose stack (Kubernetes/edge variants appear in newer schemas). Fields (snake_case): `title`, `description`, `image`, `administrator_only`, `name`, `logo`, `registry`, `command`, `env[] {name,label,description,default,preset,select[]}`, `network`, `volumes[] {container,bind,readonly}`, `ports[]` (`"8080:80/tcp"`), `labels[] {name,value}`, `privileged`, `interactive`, `restart_policy`, `hostname`, `note`, `platform`, `categories[]`, `repository {url, stackfile}`. v3 mainly differs by putting stacks in Git repositories **(unverified exact v2->v3 diff)**. | M2 |
| Deploy template as container or stack | CE | Server-side `POST /api/templates/{id}/file` fetches the stack file. | M2 |
| Custom templates (string, file, Git) for Docker, Swarm, Kubernetes, Edge | CE | `/api/custom_templates/*`; stored under `/data/custom_templates/{id}`; ownership via resource control type 8. | M2 |
| Template variables (`{{ VAR }}` mustache-style fields with label/default) | BE | | M2 |
| Kubernetes templates | CE | Custom templates with `Type=3`. | M2 |

### 2.7 Registries

| Feature | CE/BE | Notes | Priority |
|---|---|---|---|
| Docker Hub (authenticated, rate-limit display) | CE | `Type=6`. | MVP |
| AWS ECR (access key/secret + region; token refresh) | CE | `Type=7`, `Ecr {Region}`; `AccessToken`, `AccessTokenExpiry` cached. | M2 |
| Quay.io (with organisation) | CE | `Type=1`, `Quay {UseOrganisation, OrganisationName}`. | M2 |
| GitLab (with project/instance URL) | CE | `Type=4`, `Gitlab {ProjectId, InstanceURL, ProjectPath}`. | M2 |
| GitHub (ghcr.io, with org) | CE | `Type=8`, `Github {UseOrganisation, OrganisationName}`. | MVP |
| Azure ACR | CE | `Type=2`. | M2 |
| ProGet | CE | `Type=5`, `BaseURL`. | Later |
| Custom registry (URL, optional auth) | CE | `Type=3`. | MVP |
| Registry access per environment (users/teams) | CE | `RegistryAccesses {endpointId: {UserAccessPolicies, TeamAccessPolicies, Namespaces}}`; on k8s Portainer creates imagePullSecrets `registry-<id>` in allowed namespaces **(unverified name)**. | MVP |
| Registry connection test | CE | `POST /api/registries/ping`. | MVP |
| Registry browsing (repositories, tags, retag, delete) | BE | Requires Registry API v2. | M2 (OSS) |

### 2.8 Users, teams, roles, access control, authentication

| Feature | CE/BE | Notes | Priority |
|---|---|---|---|
| Users (create, delete, change password, promote to admin) | CE | `Role`: 1 administrator, 2 standard user. Passwords bcrypt. Password minimum length setting (`InternalAuthSettings.RequiredPasswordLength`). | MVP |
| Initial admin setup (first run) | CE | `GET /api/users/admin/check` (404 if none), `POST /api/users/admin/init`. Since 2.43 / 2.39.4 requires a **setup token** printed to logs (`setup_token=`), sent as `X-Setup-Token`; must be done within 5 minutes or the instance locks itself ("timed out for security purposes"). | MVP |
| Teams with leaders and members | CE | Membership `Role`: 1 leader, 2 member. Leaders can manage their team's membership (internal auth only). | MVP |
| RBAC roles: Environment Administrator, Edge Administrator, Operator, Namespace Operator, Helpdesk, Standard User, Read-only User | BE | Role assigned per user/team per environment or group. `GET /api/roles` exists in CE but roles are not assignable in CE UI **(unverified)**. | MVP (OSS: we ship real RBAC) |
| Effective access viewer | CE API / BE UI **(unverified)** | `GET /api/users/{id}/effective-access`. | M2 |
| Resource ownership (access control) | CE | Per Docker resource: public, administrators only, restricted to users/teams. Resources created by a stack/service inherit. Labels on external resources: `io.portainer.accesscontrol.public`, `io.portainer.accesscontrol.teams=a,b`, `io.portainer.accesscontrol.users=x,y`. | MVP |
| Internal authentication | CE | | MVP |
| LDAP (StartTLS/TLS, reader DN, search settings, group search, auto-create users, test) | CE | `AuthenticationMethod=2`. | M2 |
| Microsoft Active Directory (preset LDAP) | BE | | M2 |
| OAuth 2.0 / OIDC (Microsoft, Google, GitHub, custom; SSO; auto-create users; default team; logout URI) | CE (basic), BE (team/group sync claims) | `AuthenticationMethod=3`; `POST /api/auth/oauth/validate` exchanges code for JWT. | MVP (our model: allow-list per email, no auto-provisioning) |
| Access tokens (API keys) | CE | Created by the user for themselves (password re-entry for internal auth); shown once; format `ptr_<base64(32 random bytes)>`; stored as base64(SHA-256(raw key)) with a 7-char prefix. Sent in `X-API-Key`. | MVP |
| Session timeout | CE | `UserSessionTimeout` default `8h`. | MVP |
| Login banner, custom logo | CE (logo), BE (banner) | | Later |
| Shared Git credentials / per-user Git credentials | BE (2.39) | | M2 |
| Portainer MCP server | CE/BE (docs) **(unverified scope)** | Docs mention an MCP server for Portainer. | Later |

### 2.9 Audit and activity logs

| Feature | CE/BE | Notes | Priority |
|---|---|---|---|
| Activity log (all mutating API actions incl. exec, kubectl exec, node shell, pod exec sessions; payload inspect; CSV export) | BE | | M2 (OSS: yes) |
| Authentication log (time, origin IP, context, user, result; CSV) | BE | `--trusted-proxies` used for real client IP. | M2 |
| SIEM / syslog streaming (`--syslog-*` flags) | BE | | Later |
| In-app notifications history (last 50 toasts) | CE | Client-side. | MVP (client-side) |

### 2.10 Settings

| Feature | CE/BE | Notes | Priority |
|---|---|---|---|
| Snapshot interval | CE | `SnapshotInterval` default `5m`. | MVP |
| Edge agent default poll frequency | CE | `EdgeAgentCheckinInterval` default 5 s. | Done: `--edge-checkin-interval` (default 5), per environment `checkin_interval` |
| Custom logo | CE | `LogoURL`. | Later |
| App templates URL | CE | `TemplatesURL`. | M2 |
| Automatic patch updates of Portainer | BE (2.4x) | | Skip |
| Helm repository URL, kubeconfig expiry, kubectl shell image, deployment options | CE | | MVP |
| SSL certificate upload, force HTTPS only, force Secure cookies | CE | `GET/PUT /api/ssl` (`certPath`, `keyPath`, `httpEnabled`, `selfSigned`). Self-signed cert auto-generated into `/data/certs`. | MVP |
| Backup: download (optionally password-encrypted tar.gz) | CE | `POST /api/backup {Password}`; includes DB and stack files. | MVP (our own format) + import of theirs |
| Backup: scheduled local, S3, Azure Blob | BE | Scheduled local writes to `/data/scheduled-backups/` (`PORTAINER_BACKUP_PATH`). | M2 |
| Restore from file (on fresh instance) | CE | `POST /api/restore` (needs setup token on uninitialised instance). | MVP (import path) |
| Restore from S3 | BE | | Later |
| Hidden containers (labels) | CE | | M2 |
| Experimental features / feature flags | CE | `FeatureFlagSettings`, `--feat` / `FEATURE_FLAG`. | Later |
| Edge compute settings (enable, Portainer URL for agents, tunnel address, mTLS, trust on first connect, AEEC) | CE/BE | | Later |
| Service webhooks | CE | See 2.3. | M2 |
| SSRF allowlist | CE/BE (2.45) | | M2 |
| Support bundle, debug log toggle | CE/BE | | Later |
| Message of the day | CE | `GET /api/motd` fetched from Portainer's asset server. | Skip (ours: none, or local) |
| Version/update check | CE | `GET /api/system/version` compares with GitHub releases. | M2 |
| Upgrade CE to BE in-app | CE | `POST /api/system/upgrade`. | Skip |

### 2.11 Agent and Edge Agent

| Aspect | Agent (standard) | Edge Agent |
|---|---|---|
| Direction | Portainer connects to agent (port **9001**, HTTPS with self-signed cert, scheme-less URL `host:9001`) | Agent calls home to Portainer (HTTPS **9443**), Portainer reaches back through reverse tunnel on **8000** |
| Deployment (Docker) | `docker run -d -p 9001:9001 --name portainer_agent --restart=always -v /var/run/docker.sock:/var/run/docker.sock -v /var/lib/docker/volumes:/var/lib/docker/volumes -v /:/host portainer/agent:<ver>` | Same mounts plus `-v portainer_agent_data:/data -e EDGE=1 -e EDGE_ID=<uuid> -e EDGE_KEY=<key> [-e EDGE_INSECURE_POLL=1] [-e EDGE_ASYNC=1]` |
| Deployment (Swarm) | Global service on an overlay network, `AGENT_CLUSTER_ADDR=tasks.<service>`; ports in host mode, never on ingress | Global service as above |
| Deployment (Kubernetes) | Manifest in `portainer` namespace: ServiceAccount + ClusterRoleBinding (cluster-admin), Deployment, Service `portainer-agent` (NodePort **30778** -> 9001, or LoadBalancer 9001) and headless service | Edge manifest / script with the same values as env |
| Authentication | Every request carries `X-PortainerAgent-PublicKey` (hex-encoded public key) and `X-PortainerAgent-Signature` (base64 raw-std, no padding). The signature is ECDSA P-256 over the MD5 hash of a fixed message (`Portainer-App`) or, when `AGENT_SECRET` is set, of the secret. Without a secret the agent pins the first public key it sees; it shuts down after `AGENT_SECRET_TIMEOUT` (default 72h) if never claimed. | Same signature scheme over the tunnel; additionally the Edge ID/key pairing and optional mTLS client certificates (BE) |
| Server key material | `/data/portainer.key`, `/data/portainer.pub` (ECDSA P-256) | Chisel tunnel server key `/data/chisel/private-key.pem`; its fingerprint is embedded in the Edge key |
| Routing headers | `X-PortainerAgent-Target: <node>` (proxy to a specific Swarm node), `X-PortainerAgent-ManagerOperation` (force a manager). Response headers `Portainer-Agent` (version), `Portainer-Agent-API-Version`, `Portainer-Agent-Platform`. k8s: `X-PortainerAgent-SA-Token` passes the user's ServiceAccount token. | Same plus `X-PortainerAgent-EdgeID` on polls |
| Agent-specific API | `GET /ping` (204, unauthenticated), `GET /agents` (cluster members), `/browse/{ls,get,put,rename,delete}` (v2 under `/v2/browse/*`), `GET /host/info`, `/websocket/{exec,attach}`, Docker API passthrough with aggregation of list endpoints, Kubernetes API passthrough | `GET/POST /key` (set Edge key), setup UI on port 80 when started without key (15 min timeout) |
| Edge key format | n/a | base64 (no padding) of `portainer_api_url|tunnel_server_addr|tunnel_server_fingerprint|endpoint_id`; persisted by agent at `/data/agent_edge_key` |
| Polling | n/a | `GET /api/endpoints/{id}/edge/status` with `X-PortainerAgent-EdgeID` every `EdgeCheckinInterval` (default 5 s). Response contains tunnel status (`IDLE`/`REQUIRED`/`ACTIVE`), poll interval, tunnel port, credentials encrypted with the Edge ID, edge stacks and job schedules. Tunnel (chisel over WebSocket/SSH) closes after `EDGE_INACTIVITY_TIMEOUT` (default 5m). |
| Clustering | Serf membership; advertise address = first Docker network IP of the agent container | Same |

Strategic note: implementing a **compatible server side** for existing agents is feasible for
the standard agent (signature scheme is simple and documented in the agent README), and makes
migration seamless if we import `portainer.key`. The Edge protocol (chisel tunnel, poll
response schema, encrypted credentials) is more involved and evolves per release. Decision is
left to the architecture ADR.

### 2.12 BE features worth having in our OSS product

- Real RBAC with environment-scoped roles (Environment admin, Operator, Helpdesk, Standard,
  Read-only, Namespace operator) and Kubernetes RBAC mapping.
- Activity (audit) log and authentication log, with export and optional syslog/OTLP stream.
- Import an existing Kubernetes cluster from a kubeconfig (no agent required).
- Registry browsing (list repos/tags, retag, delete) for Registry v2 APIs.
- Scheduled backups to local disk and S3-compatible storage.
- Stack and container webhooks for non-git stacks (image re-pull redeploy).
- Relative path volumes for Git stacks.
- Template variables in custom templates.
- Helm charts from Git, OCI registries, custom CA for Helm repositories.
- Shared Git credentials and a central "GitOps sources" view.
- Node YAML editing, node shell (opt-in), GPU visibility.
- Docker image cleanup policies.
- Login banner / change-confirmation prompts for production environments.
- OAuth group/team sync (but under our pre-authorised email rule: sync only for allowed users).

---

## 3. API surface needed for replacement

### 3.1 Conventions

**Base path.** Everything is under `/api` (also behind `--base-url`, e.g. `/portainer/api`).
The UI is served from `/` on the same port.

**Authentication.**

| Mechanism | Details |
|---|---|
| JWT | `POST /api/auth {"Username","Password"}` -> `200 {"jwt": "<token>"}`. Send `Authorization: Bearer <jwt>`. Default lifetime 8h (`UserSessionTimeout`). Claims include user id, username, role and scope **(claim names unverified)**; signing moved to HMAC-SHA384 in 2.45.5 (was HS256). Logout: `POST /api/auth/logout` (revokes by bumping `TokenIssueAt` **(unverified mechanism)**). |
| Auth cookie | The web UI receives an HttpOnly cookie `portainer_api_key` holding the JWT; `Settings.ForceSecureCookies` forces `Secure`. Mutating cookie-authenticated requests without `Origin`/`Sec-Fetch-Site` headers are rejected (CSRF protection); `--trusted-origins` / `TRUSTED_ORIGINS` lists allowed origins behind reverse proxies. |
| API key | Header `X-API-Key` (spec declares `X-API-KEY`; headers are case-insensitive). Value `ptr_...`. Current releases reject requests carrying both `Authorization` and `X-API-Key` **(reported by third-party guide, unverified)**. |
| Kubeconfig token | Bearer token only valid on `/api/endpoints/{id}/kubernetes/*` for its environment. |
| Setup token | `X-Setup-Token` header for `POST /api/users/admin/init` and `POST /api/restore` on an uninitialised instance (2.43+/2.39.4+), unless `--no-setup-token` or `--admin-password[-file]`. |
| Public endpoints | `POST /api/auth`, `GET /api/system/status` (and deprecated `/api/status`), `GET /api/settings/public`, `GET /api/users/admin/check`, `POST /api/users/admin/init`, `POST /api/restore`, `POST /api/webhooks/{token}`, `POST /api/stacks/webhooks/{uuid}`, Edge agent poll endpoints (authenticated by Edge ID). |

Access policies documented per endpoint: *public*, *authenticated*, *restricted* (filtered by
ownership), *administrator*.

**JSON naming.** Domain models use PascalCase: `Id`, `Name`, `Type`, `URL`, `PublicURL`,
`GroupId`, `TagIds`, `Status`, `EndpointId`, `SwarmId`, `ResourceControl`, `CreationDate`
(Unix seconds), `Env: [{"name","value"}]` (lowercase inside). Exceptions an implementation must
reproduce byte-for-byte:

- `POST /api/auth` response: `jwt`.
- Tag model uses `ID` (not `Id`) and `Endpoints` / `EndpointGroups` as sets (`{"1": true}`).
- API key model: `id`, `userId`, `description`, `prefix`, `dateCreated`, `lastUsed`, `digest`;
  create response `{"rawAPIKey": "...", "apiKey": {...}}`; create payload
  `{"description","password"}`.
- SSL settings: `certPath`, `keyPath`, `httpEnabled`, `selfSigned`.
- Endpoint security settings: camelCase `allowBindMountsForRegularUsers`, etc.
- App templates: snake_case (`administrator_only`, `restart_policy`) and lowercase.
- Helm install payload: `name`, `namespace`, `chart`, `repo`, `version`, `values`, `atomic`.
- `/api/system/info`: `platform`, `agents`, `edgeAgents`.
- Create payloads use `GroupID`, `TagIDs`, `EndpointID`, `ResourceID`, `SubResourceIDs`,
  while read models return `GroupId`, `TagIds`, `EndpointId`, `ResourceId`, `SubResourceIds`.
- **Decoding is case-insensitive** (Go `encoding/json`): `carlrygart/portainer-stack-deploy`
  posts `{"name","stackFileContent","swarmID"}` and `{"env","stackFileContent"}`. Our server must
  accept any casing on input and emit Portainer's casing on output.

**Errors.** JSON `{"message": "...", "details": "..."}` with HTTP status (400, 401, 403
"Access denied", 404, 409 conflict, 500). Agent-only operations on non-agent environments
return 400/501 **(unverified codes)**.

**Lists.** Most list endpoints return a bare JSON array. `GET /api/endpoints` supports
`start`, `limit`, `sort` (`Name|Group|Status|LastCheckIn|EdgeID|PlatformType|Health|Id`),
`order`, `search`, `groupIds`, `status`, `types`, `platformTypes`, `tagIds`,
`tagsPartialMatch`, `endpointIds`, `excludeIds`, `name`, `edgeAsync`, `excludeSnapshots`, etc.
and returns the total in the `X-Total-Count` header **(unverified header name;
`X-Total-Available` also seen)**. `GET /api/stacks?filters={"SwarmID":"...","EndpointID":1}`
uses a JSON-encoded filter map.

### 3.2 Enumerations

| Enum | Values |
|---|---|
| `EndpointType` (read model `Type`) | 1 Docker (socket/TCP), 2 Agent on Docker, 3 Azure ACI, 4 Edge Agent on Docker, 5 Kubernetes local, 6 Agent on Kubernetes, 7 Edge Agent on Kubernetes |
| `EndpointCreationType` (create form) | 1 local Docker or Docker API, 2 Agent (Docker or Kubernetes, detected), 3 Azure, 4 Edge agent, 5 local Kubernetes. Higher values for kubeconfig import exist in BE **(unverified)**. |
| `EndpointStatus` | 1 up, 2 down (docs mention 3 provisioning, 4 error for BE-provisioned clusters) |
| `ContainerEngine` | `"docker"`, `"podman"` |
| `StackType` | 1 Swarm, 2 Compose, 3 Kubernetes |
| `StackStatus` | 1 active, 2 inactive (stopped), 3 deploying, 4 error |
| `UserRole` | 1 administrator, 2 standard user |
| `MembershipRole` | 1 team leader, 2 team member |
| `ResourceControlType` | 1 container, 2 service, 3 volume, 4 network, 5 secret, 6 stack, 7 config, 8 custom template, 9 container group (ACI) |
| `ResourceAccessLevel` | 1 read/write (only value used) **(unverified)** |
| `RegistryType` | 1 Quay, 2 Azure, 3 Custom, 4 GitLab, 5 ProGet, 6 Docker Hub, 7 ECR, 8 GitHub |
| `AuthenticationMethod` | 1 internal, 2 LDAP, 3 OAuth |
| `WebhookType` | 1 service (BE adds container/stack types **(unverified values)**) |
| `TemplateType` (app templates) | 1 container, 2 Swarm stack, 3 Compose stack |
| `CustomTemplatePlatform` | 1 linux, 2 windows |
| `EdgeStackDeploymentType` | 0 compose, 1 kubernetes |
| `EdgeStackStatusType` | 0 pending ... 13 completed (14 values) |
| `SoftwareEdition` | 1 CE, 2 BE, 3 EE |

Resource control IDs: for containers/services/volumes/networks/secrets/configs the Docker ID or
name; for stacks the string `"<endpointId>_<stackName>"` **(unverified format)**.

### 3.3 Endpoint tables

Priority: **P0** = MVP compatibility (UI + Terraform core + common scripts), **P1** = M2,
**P2** = later. "Used by": UI, TF (official Terraform provider), Scripts (CI actions, curl).

#### Auth and system

| Method | Path | Purpose | Used by | Prio |
|---|---|---|---|---|
| POST | `/api/auth` | Username/password login -> `{"jwt"}` | UI, TF (api_user/api_password), Scripts | P0 |
| POST | `/api/auth/logout` | Logout / invalidate session | UI, Scripts | P0 |
| POST | `/api/auth/oauth/validate` | Exchange OAuth code for JWT (`{"code"}`) | UI | P0 (for our SSO, own flow behind it) |
| GET | `/api/system/status` | `{"Version","InstanceID"}` health probe | UI, Scripts, monitoring | P0 |
| GET | `/api/status` | Deprecated alias of the above | Old scripts | P0 |
| GET | `/api/system/version` | `{ServerVersion, DatabaseVersion, ServerEdition, VersionSupport, UpdateAvailable, LatestVersion, Build{...}, Dependencies{...}, Runtime{...}}` | UI, TF (provider probes it), cssnr action | P0 |
| GET | `/api/system/info` | `{platform, agents, edgeAgents}` | UI | P1 |
| GET | `/api/system/nodes` | Node count (licensing) | UI | P2 |
| POST | `/api/system/upgrade` | Upgrade CE->BE | UI | Skip |
| GET | `/api/motd` | Message of the day | UI | P2 (return empty) |
| GET | `/api/settings/public` | Login page settings (auth method, OAuth login URI, logo, feature flags, required password length) | UI | P0 |

#### Users, tokens, teams, memberships, roles

| Method | Path | Purpose | Used by | Prio |
|---|---|---|---|---|
| GET | `/api/users/admin/check` | 204 if admin exists, 404 otherwise | UI, install scripts | P0 |
| POST | `/api/users/admin/init` | Create first admin (`{"Username","Password"}`, `X-Setup-Token`) | UI, install scripts | P0 |
| GET | `/api/users` | List users | UI, TF | P0 |
| POST | `/api/users` | Create user `{"Username","Password","Role"}` | UI, TF `portainer_user` | P0 |
| GET/PUT/DELETE | `/api/users/{id}` | Inspect / update (`Username`, `Password`, `Role`, `Theme`, `UseCache`) / delete | UI, TF | P0 |
| GET | `/api/users/me` | Current user | UI, Scripts | P0 |
| PUT | `/api/users/{id}/passwd` | Change own password `{"Password","NewPassword"}` | UI, TF | P0 |
| GET | `/api/users/{id}/memberships` | Team memberships of a user | UI | P0 |
| GET | `/api/users/{id}/tokens` | List API keys | UI, TF | P0 |
| POST | `/api/users/{id}/tokens` | Create API key `{"description","password"}` -> `{"rawAPIKey","apiKey"}`; only for oneself; JWT-only | UI, TF `portainer_user_api_key`, `portainer_user` | P0 |
| DELETE | `/api/users/{id}/tokens/{keyID}` | Revoke API key | UI, TF | P0 |
| GET | `/api/users/{id}/effective-access` | Effective access per environment | UI | P1 |
| GET/POST/DELETE | `/api/users/{id}/helm/repositories[/{repositoryID}]` | User Helm repos | UI, TF `portainer_helm_user_repository` | P0 |
| GET/POST | `/api/teams` | List / create `{"Name","TeamLeaders"}` | UI, TF `portainer_team` | P0 |
| GET/PUT/DELETE | `/api/teams/{id}` | Inspect / rename / delete | UI, TF | P0 |
| GET | `/api/teams/{id}/memberships` | Members of a team | UI | P0 |
| GET/POST | `/api/team_memberships` | List / create `{"UserID","TeamID","Role"}` | UI, TF `portainer_team_membership` | P0 |
| PUT/DELETE | `/api/team_memberships/{id}` | Update role / delete | UI, TF | P0 |
| GET | `/api/roles` | List roles (`Id, Name, Description, Authorizations, Priority`) | UI, TF data source | P1 |

#### Environments, groups, tags

| Method | Path | Purpose | Used by | Prio |
|---|---|---|---|---|
| GET | `/api/endpoints` | List (filters, paging) | UI, TF, Scripts (cssnr action) | P0 |
| POST | `/api/endpoints` | Create, **multipart/form-data**: `Name`*, `EndpointCreationType`*, `ContainerEngine`, `URL`, `PublicURL`, `GroupID`, `TLS`, `TLSSkipVerify`, `TLSSkipClientVerify`, `TLSCACertFile`, `TLSCertFile`, `TLSKeyFile` (file parts), `AzureApplicationID`, `AzureTenantID`, `AzureAuthenticationKey`, `TagIds` (JSON array string), `EdgeCheckinInterval`, `EdgeTunnelServerAddress`, `Gpus` (JSON string). Agent requires `TLS=true`, `TLSSkipVerify=true`, `TLSSkipClientVerify=true`. | UI, TF `portainer_environment` | P0 |
| GET | `/api/endpoints/{id}` | Inspect (`?excludeSnapshot=true` used by TF) | UI, TF | P0 |
| PUT | `/api/endpoints/{id}` | Update (JSON: `Name`, `URL`, `PublicURL`, `GroupID`, `TagIDs`, `TLS*`, `UserAccessPolicies`, `TeamAccessPolicies`, `Kubernetes`, `EdgeCheckinInterval`, `Status`, `Gpus`) | UI, TF | P0 |
| DELETE | `/api/endpoints/{id}` | Remove | UI, TF | P0 |
| DELETE / POST | `/api/endpoints` / `/api/endpoints/delete` | Batch delete | UI | P1 |
| PUT | `/api/endpoints/{id}/settings` | Security settings for non-admins, GPU | UI, TF `portainer_endpoint_settings` | P0 |
| POST | `/api/endpoints/{id}/snapshot` | Snapshot one | UI, TF `portainer_endpoint_snapshot` | P0 |
| POST | `/api/endpoints/snapshot` | Snapshot all | UI, TF | P0 |
| GET | `/api/endpoints/summary` | Counts by health/platform/group (home page) | UI | P1 |
| GET | `/api/endpoints/{id}/registries` | Registries usable on environment | UI | P0 |
| PUT | `/api/endpoints/{id}/registries/{registryId}` | Registry access on environment | UI, TF `portainer_registry_access` | P1 |
| PUT | `/api/endpoints/{id}/forceupdateservice` | Pull + force-update a Swarm service | UI, TF `portainer_deploy` | P1 |
| GET | `/api/endpoints/{id}/dockerhub/{registryId}` | Docker Hub pull limits | UI | P2 |
| PUT | `/api/endpoints/{id}/association` | De-associate Edge environment | UI, TF | P2 |
| PUT | `/api/endpoints/relations` | Edge stack relations | UI | P2 |
| POST | `/api/endpoints/global-key` | Edge global key (AEEC) | Edge agent | P2 |
| GET | `/api/endpoints/{id}/edge/status` | Edge agent poll | Edge agent | P2 |
| GET | `/api/endpoints/{id}/edge/stacks/{stackId}` | Edge stack for agent | Edge agent | P2 |
| POST | `/api/endpoints/{id}/edge/jobs/{jobID}/logs` | Edge job logs upload | Edge agent | P2 |
| POST | `/api/upload/tls/{certificate}` | Upload `ca`/`cert`/`key` for an environment (`?folder=`) | UI, TF `portainer_environment` | P0 |
| GET/POST | `/api/endpoint_groups` | List / create `{"Name","Description","AssociatedEndpoints","TagIDs"}` | UI, TF `portainer_endpoint_group` | P0 |
| GET/PUT/DELETE | `/api/endpoint_groups/{id}` | Inspect / update (incl. access policies) / delete | UI, TF | P0 |
| PUT/DELETE | `/api/endpoint_groups/{id}/endpoints/{endpointId}` | Add / remove member | UI, TF `portainer_endpoint_group_membership` | P0 |
| GET/POST | `/api/tags` | List / create `{"Name"}` | UI, TF `portainer_tag` | P0 |
| DELETE | `/api/tags/{id}` | Delete | UI, TF | P0 |

#### Docker proxy and Docker helpers

| Method | Path | Purpose | Used by | Prio |
|---|---|---|---|---|
| ANY | `/api/endpoints/{id}/docker/*` | Transparent proxy to Docker Engine API (request/response identical to Docker docs, any API version prefix). Portainer filters list responses by resource control, injects `X-Registry-Auth`, applies non-admin security restrictions (bind mounts, privileged...) on `containers/create`, and decorates objects with `Portainer.ResourceControl` **(unverified decoration key)**. Agent environments are proxied to the agent. | UI, TF (`portainer_docker_*`, `portainer_resource_control`, `portainer_deploy`), Scripts | P0 |
| ANY | `/api/endpoints/{id}/docker/v2/browse/*` | Agent volume/host browser (`ls`, `get`, `put`, `rename`, `delete`; `?volumeID=&path=`) | UI | P1 |
| GET | `/api/docker/{environmentId}/dashboard` | Dashboard counters | UI | P0 |
| GET | `/api/docker/{environmentId}/images` | Images with usage info | UI | P1 |
| POST | `/api/docker/{environmentId}/containers/{containerId}/recreate` | Recreate (`{"PullImage"}`) | UI | P0 |
| GET | `/api/docker/{environmentId}/containers/{containerId}/gpus` | GPU info | UI | P2 |

Common script calls through the proxy: `containers/json?all=1`, `containers/create`,
`containers/{id}/start|stop|restart`, `DELETE containers/{id}?force=true`,
`images/create?fromImage=` (with `X-Registry-Auth: base64({"registryId":N})`), `swarm`
(to read `ID` for Swarm stacks), `services?filters=`, `services/{id}/update?version=`.

#### Kubernetes proxy and Portainer Kubernetes helpers

| Method | Path | Purpose | Used by | Prio |
|---|---|---|---|---|
| ANY | `/api/endpoints/{id}/kubernetes/*` | Transparent proxy to the Kubernetes API (`/api/v1/...`, `/apis/...`), impersonating the user's Portainer ServiceAccount; also the server URL in downloaded kubeconfigs | UI, kubectl via kubeconfig, TF (`portainer_kubernetes_manifest`, ingresses) | P0 |
| GET | `/api/kubernetes/config` | Kubeconfig for selected environments | UI, Scripts | P0 |
| GET | `/api/kubernetes/{id}/dashboard` | Cluster summary counts | UI | P0 |
| GET | `/api/kubernetes/{id}/version` | Cluster version + capabilities | UI | P0 |
| GET | `/api/kubernetes/{id}/rbac_enabled` | RBAC check | UI | P0 |
| GET/POST/PUT/DELETE | `/api/kubernetes/{id}/namespaces` | List (`?withResourceQuota=true`), create, update (deprecated), batch delete | UI, TF `portainer_kubernetes_namespace` | P0 |
| GET/PUT | `/api/kubernetes/{id}/namespaces/{namespace}` | Namespace details / update (quota, access) | UI, TF | P0 |
| GET | `/api/kubernetes/{id}/namespaces/count` | Count | UI | P1 |
| PUT | `/api/kubernetes/{id}/namespaces/{namespace}/system` | Mark system namespace | UI, TF | P1 |
| GET | `/api/kubernetes/{id}/applications[/count]` | Applications across namespaces (`?namespace=&nodeName=&withDependencies=`) | UI | P0 |
| GET | `/api/kubernetes/{id}/deployments`, `/namespaces/{ns}/deployments[/{name}]` | Deployments | UI, TF data sources | P1 |
| POST/PUT/PATCH/DELETE | `/api/kubernetes/{id}/namespaces/{ns}/deployments[/{name}]` | Native create/update/annotate/delete (2.45) | UI, TF | P1 |
| PUT | `.../deployments/{name}/scale` | Scale | UI, TF `portainer_kubernetes_deployment_scale` | P1 |
| POST | `.../deployments/{name}/rollback` | Roll back | UI, TF `portainer_kubernetes_deployment_rollback` | P1 |
| GET | `/api/kubernetes/{id}/pods`, `/namespaces/{ns}/pods` | Pods | UI | P0 |
| DELETE | `/api/kubernetes/{id}/namespaces/{ns}/pods/{name}` | Delete pod | UI | P0 |
| POST | `.../pods/{name}/restart` | Restart pod containers | UI | P1 |
| GET | `.../pods/{name}/log` | Pod logs | UI, TF data source | P0 |
| GET | `/api/kubernetes/{id}/namespaces/{ns}/replicasets` | ReplicaSets | UI | P1 |
| GET | `/api/kubernetes/{id}/services[/count]`, POST `/services/delete` | Services cluster-wide | UI | P0 |
| GET/POST/PUT | `/api/kubernetes/{id}/namespaces/{ns}/services` | Services per namespace | UI, TF `portainer_kubernetes_service` | P0 |
| GET | `/api/kubernetes/{id}/ingresses[/count]`, POST `/ingresses/delete` | Ingresses cluster-wide | UI, TF | P0 |
| GET/POST/PUT | `/api/kubernetes/{id}/namespaces/{ns}/ingresses[/{ingress}]` | Ingresses per namespace | UI, TF `portainer_kubernetes_ingresses` | P0 |
| GET | `/api/kubernetes/{id}/ingressclasses` | Ingress classes | UI | P0 |
| GET/PUT | `/api/kubernetes/{id}/ingresscontrollers`, `/namespaces/{ns}/ingresscontrollers` | Allow/block controllers | UI, TF | P1 |
| GET | `/api/kubernetes/{id}/configmaps[/count]` | ConfigMaps | UI | P0 |
| POST/GET/PUT/DELETE | `/api/kubernetes/{id}/namespaces/{ns}/configmaps[/{configmap}]` | CRUD ConfigMap | UI, TF `portainer_kubernetes_configmaps` | P0 |
| GET | `/api/kubernetes/{id}/secrets[/count]` | Secrets | UI | P0 |
| POST/GET/PUT/DELETE | `/api/kubernetes/{id}/namespaces/{ns}/secrets[/{secret}]` | CRUD Secret | UI, TF `portainer_kubernetes_secret` | P0 |
| GET | `/api/kubernetes/{id}/volumes[/count]`, `/volumes/{ns}/{volume}`, `/namespaces/{ns}/volumes` | Portainer volume view (PVC + PV + app) | UI, TF | P0 |
| GET/POST | `/api/kubernetes/{id}/persistent_volume_claims`, `/namespaces/{ns}/persistent_volume_claims[/{name}]` | PVCs | UI | P0 |
| POST/PUT | `.../persistent_volume_claims/delete`, `/resize` | Delete / resize PVC | UI | P1 |
| GET/POST/PUT | `/api/kubernetes/{id}/persistent_volumes[/{name}]`, `/delete`, `/reclaim_policy` | PVs | UI, TF | P1 |
| GET/POST/PUT | `/api/kubernetes/{id}/storage_classes[/{name}]`, `/delete`, `/{name}/default` | Storage classes | UI, TF | P1 |
| GET | `/api/kubernetes/{id}/nodes` | Nodes | UI | P0 |
| POST | `/api/kubernetes/{id}/nodes/{name}/drain` | Drain | UI, TF `portainer_kubernetes_node_drain` | P0 |
| GET | `/api/kubernetes/{id}/nodes_limits`, `/max_resource_limits` | Capacity for quota forms | UI | P0 |
| GET | `/api/kubernetes/{id}/metrics/nodes[/{name}]`, `/metrics/pods/namespace/{ns}`, `/metrics/pods/{ns}/{name}`, `/metrics/applications_resources` | metrics-server data | UI | P0 |
| GET | `/api/kubernetes/{id}/events`, `/namespaces/{ns}/events` | Events | UI | P0 |
| GET | `/api/kubernetes/{id}/describe` | `kubectl describe` text | UI | P1 |
| GET/POST | `/api/kubernetes/{id}/jobs`, `/jobs/delete`, `/cron_jobs`, `/cron_jobs/delete` | Jobs / CronJobs | UI, TF | P1 |
| GET/POST | `/api/kubernetes/{id}/clusterroles`, `/clusterrolebindings`, `/roles`, `/rolebindings`, `/serviceaccounts` + `.../delete` | RBAC objects | UI, TF | P0 |
| GET/PUT | `/api/kubernetes/{id}/namespaces/{ns}/service_accounts/{name}[/image_pull_secrets]` | SA + pull secrets | UI | P1 |
| GET | `/api/kubernetes/{id}/namespaces/{ns}/resource_quotas` | Quotas | UI, TF | P0 |
| POST | `/api/kubernetes/{id}/manifests/dry_run` | Validate manifests | UI, TF data source | P1 |

#### Helm

| Method | Path | Purpose | Used by | Prio |
|---|---|---|---|---|
| GET | `/api/templates/helm?repo=` | Chart index of a repo | UI | P0 |
| GET | `/api/templates/helm/{command}?repo=&chart=&version=` | `values`, `readme`, `chart` info | UI | P0 |
| GET | `/api/endpoints/{id}/kubernetes/helm` | List releases (`?namespace=&filter=&selector=`) | UI | P0 |
| POST | `/api/endpoints/{id}/kubernetes/helm` | Install/upgrade (`?dryRun=`) | UI, TF `portainer_kubernetes_helm` | P0 |
| GET | `/api/endpoints/{id}/kubernetes/helm/{release}` | Release details (`?namespace=&revision=`) | UI, TF | P0 |
| DELETE | `/api/endpoints/{id}/kubernetes/helm/{release}?namespace=` | Uninstall | UI, TF | P0 |
| GET | `/api/endpoints/{id}/kubernetes/helm/{release}/history` | History | UI, TF data source | P0 |
| POST | `/api/endpoints/{id}/kubernetes/helm/{release}/rollback` | Rollback (`?namespace=&revision=`) | UI, TF `portainer_helm_rollback` | P0 |

#### Stacks

| Method | Path | Purpose | Used by | Prio |
|---|---|---|---|---|
| GET | `/api/stacks` | List (`?filters={"SwarmID":..,"EndpointID":..}`) | UI, TF, Scripts | P0 |
| POST | `/api/stacks/create/standalone/string?endpointId=` | Compose from text `{"Name","StackFileContent","Env","FromAppTemplate"}` | UI, TF, Scripts | P0 |
| POST | `/api/stacks/create/standalone/file?endpointId=` | Compose from upload (multipart `Name`, `Env` JSON, `file`) | UI, TF | P0 |
| POST | `/api/stacks/create/standalone/repository?endpointId=` | Compose from Git `{"Name","RepositoryURL","RepositoryReferenceName","ComposeFile","AdditionalFiles","RepositoryAuthentication","RepositoryUsername","RepositoryPassword","TLSSkipVerify","AutoUpdate","Env","SourceID"}` | UI, TF, cssnr action | P0 |
| POST | `/api/stacks/create/swarm/{string,file,repository}?endpointId=` | Same plus `SwarmID` | UI, TF, Scripts | P1 |
| POST | `/api/stacks/create/kubernetes/string?endpointId=` | `{"StackName","Namespace","StackFileContent","ComposeFormat","FromAppTemplate"}` | UI, TF | P0 |
| POST | `/api/stacks/create/kubernetes/repository?endpointId=` | `{"StackName","Namespace","ManifestFile","AdditionalFiles","Repository*","AutoUpdate","SourceID"}` | UI, TF | P0 |
| POST | `/api/stacks/create/kubernetes/url?endpointId=` | `{"StackName","Namespace","ManifestURL"}` | UI, TF | P1 |
| POST | `/api/stacks?type=&method=&endpointId=` | **Legacy** create (type 1/2/3, method `string`/`file`/`repository`). Deprecated 2.20, removed 2.27, but still used by older scripts and `carlrygart/portainer-stack-deploy` | Old scripts | P0 (compat alias, cheap) |
| GET | `/api/stacks/{id}` | Inspect (poll `Status` for async deploy) | UI, TF, Scripts | P0 |
| PUT | `/api/stacks/{id}?endpointId=` | Update file-based stack `{"StackFileContent","Env","Prune","RepullImageAndRedeploy","PullImage"(deprecated)}` | UI, TF, Scripts | P0 |
| DELETE | `/api/stacks/{id}?endpointId=&external=` | Remove | UI, TF | P0 |
| DELETE | `/api/stacks/name/{name}?endpointId=` | Remove k8s stacks by name | TF | P1 |
| GET | `/api/stacks/{id}/file` | `{"StackFileContent"}` | UI, TF | P0 |
| POST | `/api/stacks/{id}/git` | Update Git config (`RepositoryReferenceName`, `AutoUpdate`, `Env`, `Prune`, auth) | UI, TF | P0 |
| PUT | `/api/stacks/{id}/git/redeploy?endpointId=` | Pull + redeploy `{"RepositoryReferenceName","Env","Prune","RepullImageAndRedeploy","Repository*","StackName"}` | UI, TF, cssnr action | P0 |
| POST | `/api/stacks/{id}/start?endpointId=` | Start | UI, TF | P0 |
| POST | `/api/stacks/{id}/stop?endpointId=` | Stop | UI, TF | P0 |
| POST | `/api/stacks/{id}/migrate?endpointId=` | Migrate/duplicate `{"EndpointID","SwarmID","Name"}` | UI, TF `portainer_stack_migrate` | P1 |
| PUT | `/api/stacks/{id}/associate?endpointId=&swarmId=&orphanedRunning=` | Adopt orphaned stack | UI, TF | P2 |
| POST | `/api/stacks/webhooks/{webhookID}` | Public GitOps webhook trigger (UUID from `AutoUpdate.Webhook`); 409 if deploying or auto-update unavailable | CI systems, TF `portainer_stack_webhook` | P0 |

#### Edge (all P2)

`/api/edge_groups[/{id}]`, `/api/edge_stacks[/{id}]`, `/api/edge_stacks/{id}/file`,
`/api/edge_stacks/{id}/status`, `/api/edge_stacks/create/{string,file,repository}`,
`/api/edge_jobs[/{id}]`, `/api/edge_jobs/{id}/file`, `/api/edge_jobs/{id}/tasks[/{taskID}/logs]`,
`/api/edge_jobs/create/{string,file}`, plus the agent-facing endpoints listed above.

#### Registries

| Method | Path | Purpose | Used by | Prio |
|---|---|---|---|---|
| GET/POST | `/api/registries` | List / create `{"Name","Type","URL","BaseURL","Authentication","Username","Password","Ecr","Gitlab","Quay","Github","TLS"}` | UI, TF `portainer_registry` | P0 |
| GET/PUT/DELETE | `/api/registries/{id}` | Inspect / update (incl. `RegistryAccesses`) / delete | UI, TF | P0 |
| POST | `/api/registries/{id}/configure` | Management config for registry browsing (TLS, auth) | UI, TF `portainer_registry_configure` | P1 |
| POST | `/api/registries/ping` | Test connection | UI | P1 |

#### Access control, settings, templates, webhooks, backup

| Method | Path | Purpose | Used by | Prio |
|---|---|---|---|---|
| POST | `/api/resource_controls` | Create `{"ResourceID","Type","Public","AdministratorsOnly","Users","Teams","SubResourceIDs"}` | UI, TF `portainer_resource_control` | P0 |
| PUT/DELETE | `/api/resource_controls/{id}` | Update / delete | UI, TF | P0 |
| GET/PUT | `/api/settings` | Global settings | UI, TF `portainer_settings` | P0 |
| GET | `/api/settings/public` | Public subset | UI | P0 |
| GET/PUT | `/api/ssl` | SSL settings / upload cert | UI, TF `portainer_ssl` | P1 |
| POST | `/api/ldap/check` | Test LDAP | UI, TF data source | P1 |
| GET | `/api/templates` | App templates `{"version","templates":[...]}` | UI, TF data source | P1 |
| POST | `/api/templates/{id}/file` | Fetch stack file of a template | UI | P1 |
| GET | `/api/custom_templates` | List (`?type=&edge=`) | UI, TF | P1 |
| POST | `/api/custom_templates/create/{string,file,repository}` | Create | UI, TF `portainer_custom_template` | P1 |
| GET/PUT/DELETE | `/api/custom_templates/{id}` | CRUD | UI, TF | P1 |
| GET | `/api/custom_templates/{id}/file` | Content | UI, TF | P1 |
| PUT | `/api/custom_templates/{id}/git_fetch` | Refresh from Git | UI, TF | P2 |
| GET/POST | `/api/webhooks` | List (`?filters={"ResourceID","EndpointID"}`) / create `{"ResourceID","EndpointID","WebhookType","RegistryID"}` | UI, TF `portainer_webhook` | P1 |
| PUT/DELETE | `/api/webhooks/{id}` | Update registry / delete | UI, TF | P1 |
| POST | `/api/webhooks/{token}` | Public trigger: pull image and force-update service (`?tag=` BE env overrides) | CI scripts, TF `portainer_webhook_execute` | P1 |
| POST | `/api/backup` | Download backup `{"Password"}` -> tar.gz | UI, TF `portainer_backup` | P1 |
| POST | `/api/restore` | Restore `{"FileContent","FileName","Password"}` (multipart in practice **(unverified)**) | UI, TF `portainer_restore` | P1 (import path) |
| POST/GET | `/api/backup/s3/*`, `/api/backup/s3/settings` | S3 backup (BE) | TF `portainer_backup_s3` | P2 |
| GET/POST/DELETE | `/api/gitops/sources*`, `/api/gitops/workflows*`, `POST /api/gitops/repo/file/preview` | GitOps sources/workflows (2.45) | UI, TF | P2 |

#### WebSockets

| Path | Query | Purpose | Prio |
|---|---|---|---|
| `GET /api/websocket/exec` | `endpointId`, `id` (exec instance id created beforehand through the Docker proxy `POST containers/{id}/exec`), `nodeName` (agent target), `token` **(id/token params unverified)** | Hijacks Docker `exec/{id}/start` and relays the TTY stream | P0 |
| `GET /api/websocket/attach` | `endpointId`, `id` (container id), `nodeName` | Docker attach stream | P0 |
| `GET /api/websocket/pod` | `endpointId`, `namespace`, `podName`, `containerName`, `command` | Kubernetes exec into a container | P0 |
| `GET /api/websocket/kubernetes-shell` | `endpointId` | kubectl shell pod session | P0 |

Browsers cannot set `Authorization` on WebSocket upgrades: authentication rides on the
`portainer_api_key` cookie (and historically a `token` query parameter). Keep-alive is 1 hour.
Terminal resize is sent in-band **(format unverified)**.

### 3.4 Terraform provider

Provider `portainer/portainer` (registry), latest **3.1.2** (2026-12-01; 3.0.0 2026-11-13; 2.x
earlier). Configuration: `endpoint` (appends `/api` if missing), `api_key` (`X-API-Key`) or
`api_user` + `api_password` (calls `POST /api/auth`, uses JWT), `skip_ssl_verify`,
`custom_headers`, `max_retries`, `request_timeout`; env `PORTAINER_ENDPOINT`,
`PORTAINER_API_KEY`, `PORTAINER_USER`, `PORTAINER_PASSWORD`, `PORTAINER_SKIP_SSL_VERIFY`.
Retries on 429/503 for idempotent methods.

The provider has grown to ~128 resources and ~150 data sources covering BE features
(licences, policies, alerting, Omni, add-ons, OIDC clients...). For compatibility we target the
**core CE subset** below (endpoint mapping from the provider's public source):

| Resource | Portainer endpoints called | Our priority |
|---|---|---|
| `portainer_environment` | `POST /endpoints` (multipart), `GET /endpoints/{id}?excludeSnapshot=true`, `PUT /endpoints/{id}`, `DELETE /endpoints/{id}`, `POST /upload/tls/*`, `GET /system/version` | P0 |
| `portainer_endpoint_group`, `portainer_endpoint_group_membership` | `/endpoint_groups`, `/endpoint_groups/{id}`, `/endpoint_groups/{id}/endpoints/{endpointId}` | P0 |
| `portainer_tag` | `/tags`, `/tags/{id}` | P0 |
| `portainer_user` | `/users`, `/users/{id}`, `/users/{id}/passwd`, `/users/{id}/tokens`, `/auth` | P0 |
| `portainer_user_admin` | `/users/admin/check`, `/users/admin/init` **(unverified)** | P0 |
| `portainer_user_api_key` | `/users/{id}/tokens`, `/users/{id}/tokens/{keyID}` | P0 |
| `portainer_team`, `portainer_team_membership` | `/teams[/{id}]`, `/team_memberships[/{id}]` | P0 |
| `portainer_registry`, `portainer_registry_access` | `/registries[/{id}]`, `/endpoints/{id}/registries/{registryId}` | P0 |
| `portainer_stack` | `deployment_type` (`standalone`/`swarm`/`kubernetes`) x `method` (`string`/`file`/`repository`/`url`) -> `/stacks/create/{type}/{method}?endpointId=`; `GET/PUT/DELETE /stacks/{id}`, `/stacks/{id}/file`, `/stacks/{id}/git`, `/stacks/{id}/git/redeploy`, `/stacks/{id}/start|stop`, `/endpoints/{id}/docker/swarm` (auto SwarmID). Import ID `<endpoint_id>:<stack_id>:<deployment_type>[:<method>]`. Exposes `webhook_id`/`webhook_url`. | P0 |
| `portainer_stack_webhook` | `POST /stacks/webhooks/{uuid}` | P0 |
| `portainer_deploy` | `/stacks?filters=`, `/stacks/{id}/file`, `PUT /stacks/{id}?endpointId=`, `/endpoints/{id}/docker/services?filters=`, `/docker/services/{id}/update?version=`, `/endpoints/{id}/forceupdateservice` | P1 |
| `portainer_resource_control` | `/resource_controls[/{id}]`, Docker proxy lookups, `/stacks/{id}` | P0 |
| `portainer_settings` | `GET/PUT /settings` | P0 |
| `portainer_endpoint_settings` | `GET /endpoints/{id}`, `PUT /endpoints/{id}/settings` | P0 |
| `portainer_endpoint_snapshot` | `POST /endpoints/{id}/snapshot`, `POST /endpoints/snapshot` | P1 |
| `portainer_ssl` | `GET/PUT /ssl` | P1 |
| `portainer_webhook`, `portainer_webhook_execute` | `/webhooks[/{id}]`, `POST /webhooks/{token}` | P1 |
| `portainer_custom_template` | `/custom_templates/create/{string,repository}`, `/custom_templates/{id}`, `/custom_templates/{id}/git_fetch` | P1 |
| `portainer_backup`, `portainer_restore` | `POST /backup`, `POST /restore` | P1 |
| `portainer_docker_network` / `_volume` / `_image` / `_secret` / `_config` / `_node` / `_plugin` | Docker proxy (`networks/create`, `networks/{id}`, `volumes/create`...) | P1 |
| `portainer_container_exec` | Docker proxy exec + websocket **(unverified)** | P2 |
| `portainer_kubernetes_namespace`, `_namespace_access`, `_namespace_system`, `_namespace_ingresscontrollers` | `/kubernetes/{id}/namespaces[/{ns}]` (`?withResourceQuota=true`), `/system`, `/ingresscontrollers` | P0 |
| `portainer_kubernetes_helm`, `portainer_helm_rollback`, `portainer_helm_user_repository` | `/endpoints/{id}/kubernetes/helm[/{release}?namespace=]`, `/rollback`, `/users/{id}/helm/repositories` | P0 |
| `portainer_kubernetes_configmaps`, `_secret`, `_service`, `_ingresses`, `_volume`, `_persistent_volume`, `_storage`, `_node_drain`, `_deployment_scale`, `_deployment_rollback`, `_job`, `_cronjob`, `_role`, `_rolebinding`, `_clusterrole`, `_clusterrolebinding`, `_serviceaccounts`, `_delete_object` | `/kubernetes/{id}/...` helpers (namespaced CRUD and `.../delete` batch endpoints) or the k8s proxy (`/endpoints/{id}/kubernetes/apis/...`) | P1 |
| `portainer_kubernetes_application` / manifest | k8s proxy `GET/PUT/DELETE /endpoints/{id}/kubernetes/{api|apis}/...` | P1 |
| `portainer_edge_*`, `portainer_licenses`, `portainer_policy`, `portainer_alerting_*`, `portainer_omni_*`, `portainer_addon*`, `portainer_cloud_*`, `portainer_oidc_*`, `portainer_backup_s3/azure*`, `portainer_ldap_settings`, `portainer_gitops_*` | BE or edge features | P2 / Skip |

### 3.5 Popular third-party callers

| Tool | Calls |
|---|---|
| `carlrygart/portainer-stack-deploy` (GitHub Action) | `POST /api/auth` (Bearer JWT), `GET /api/stacks`, legacy `POST /api/stacks?type=&method=string&endpointId=` with `{name, stackFileContent, swarmID}`, `PUT /api/stacks/{id}?endpointId=` with `{env, stackFileContent}`, `POST /api/auth/logout` |
| `cssnr/portainer-stack-deploy-action` | `X-API-Key`; `GET /api/system/version`, `GET /api/endpoints`, `GET /api/endpoints/{id}/docker/swarm`, `GET /api/stacks`, `POST /api/stacks/create/{swarm|standalone}/{string|repository}?endpointId=`, `PUT /api/stacks/{id}?endpointId=`, `PUT /api/stacks/{id}/git/redeploy?endpointId=` |
| Typical curl/httpie scripts (Portainer docs) | `POST /api/users/admin/init`, `POST /api/auth`, Docker proxy `containers/json`, `containers/create?name=`, `containers/{id}/start`, `DELETE containers/{id}?force=true`, `POST /api/endpoints` (form) |
| CI redeploy hooks | `POST /api/webhooks/{token}` (service), `POST /api/stacks/webhooks/{uuid}` (git stack) |
| Ansible / homelab scripts | Same core set plus `GET /api/endpoints/{id}/docker/info`, image pulls with `X-Registry-Auth` **(unverified breadth)** |

---

## 4. Data store

### 4.1 File and engine

- Engine: **bbolt** (BoltDB fork), single file in the data directory (`--data`, default
  `/data`).
- File name: `portainer.db`; when encryption is enabled `portainer.edb`. Portainer refuses to
  start if both exist, or if `portainer.edb` exists and no key is provided.
- Values: **JSON** (Go struct encoding: PascalCase field names as in the API models, but the DB
  models also contain fields not exposed by the API, e.g. user `Password` bcrypt hash, registry
  passwords, OAuth client secret, LDAP password, `EdgeKey`, deprecated fields kept for
  migrations).
- Keys: integer IDs encoded as **8-byte big-endian uint64**; singleton objects use string keys
  (`settings` -> `SETTINGS`, `version` -> `VERSION`, `DB_UPDATING`). Some buckets use string IDs
  (e.g. edge stack status keyed by stack/environment **(unverified layout)**, `dockerhub`,
  `ssl`, `tunnel_server` singletons **(unverified key names)**).
- ID allocation: bucket sequence (`NextSequence`) per bucket.
- Defaults: batch writes (`--max-batch-size 1000`, `--max-batch-delay 20ms`), optional
  `--compact-db`, `--initial-mmap-size`.
- Portainer opens the file exclusively; an importer must work on a **copy** with Portainer
  stopped (bbolt file lock).

### 4.2 Buckets (current develop branch, CE)

| Bucket | Content |
|---|---|
| `version` | `VERSION`: `{SchemaVersion: "2.45.0", MigratorCount, Edition: 1, InstanceID}`; `DB_UPDATING` flag during migrations |
| `settings` | `SETTINGS`: global settings object (see `portainer.Settings`) |
| `ssl` | SSL settings (`certPath`, `keyPath`, `selfSigned`, `httpEnabled`) |
| `users` | Users incl. bcrypt `Password`, `Role`, `TokenIssueAt`, theme |
| `teams` | Teams |
| `team_membership` | `{Id, UserID, TeamID, Role}` |
| `api_key` | API keys `{id, userId, description, prefix, dateCreated, lastUsed, digest}` (digest = base64(SHA-256(raw key))) |
| `roles` | Role definitions with authorization maps |
| `endpoints` | Environments (TLS config with file paths, `Kubernetes.Configuration`, access policies, Edge settings, `EdgeKey`, `EdgeID`) |
| `endpoint_groups` | Groups (Id 1 = Unassigned) |
| `endpoint_relations` | Edge stack <-> environment relations |
| `snapshots` | Per-environment Docker/Kubernetes snapshot blobs (can be large) |
| `tags` | Tags with environment/group sets |
| `stacks` | Stacks (`ProjectPath`, `EntryPoint`, `Env`, `GitConfig` (deprecated), `AutoUpdate`, `WorkflowID`, `ResourceControl`...) |
| `resource_control` | Resource controls |
| `registries` | Registries incl. credentials, `RegistryAccesses` |
| `dockerhub` | Legacy Docker Hub credentials singleton |
| `webhooks` | Service webhooks |
| `customtemplates` | Custom templates |
| `helm_user_repository` | User Helm repos |
| `edgegroups`, `edge_stack`, `edge_stack_status`, `edgejobs` | Edge compute |
| `schedules` | Scheduled jobs (legacy schedules, auto-update jobs) |
| `pending_actions` | Deferred actions retried when an environment comes back (e.g. delete k8s registry secrets) |
| `tunnel_server` | Edge tunnel server info (private seed / fingerprint) |
| `sources`, `workflows` | GitOps Sources and Workflows (2.45): Git URL/credentials moved out of stacks |
| `allowlist` | SSRF proxy allowlist |
| `extension` | Legacy 1.x/2.0 extensions (ignore) |

BE databases contain additional buckets (activity logs, auth logs live in a separate store
**(unverified)**, licences, policies, alerting, cloud credentials, Git credentials).

### 4.3 Encryption at rest

- Enabled by mounting a secret file. Path = `/run/secrets/<secret-key-name>` with
  `--secret-key-name` default `portainer`, i.e. **`/run/secrets/portainer`**; an absolute
  path is also accepted. The Helm chart (`dbEncryption.existingSecret`) and BE docs mount it at
  `/run/portainer/portainer`.
- Key derivation: **AES key = SHA-256 of the raw file bytes** (including any trailing newline:
  `echo "x" > file` and `printf x > file` yield different keys). CE comment notes no FIPS
  variant.
- Scheme: **AES-256-GCM per value**, random 96-bit nonce prepended: value = `nonce(12) ||
  ciphertext || tag(16)`; no additional data. Keys and bucket names are **not** encrypted.
  The literal value `false` is special-cased as unencrypted.
- Enabling on an existing install migrates `portainer.db` -> `portainer.edb` on next start.
  Encryption is **not reversible** (per docs).
- Backups produced by `POST /api/backup` can additionally be password-protected (separate
  scheme, tar.gz encrypted **(unverified algorithm)**).

### 4.4 `/data` layout

| Path | Content |
|---|---|
| `/data/portainer.db` or `portainer.edb` | Database |
| `/data/portainer.key`, `/data/portainer.pub` | ECDSA P-256 key pair used to sign agent requests (**needed to keep existing agents**) |
| `/data/certs/cert.pem`, `key.pem`, `ca-cert.pem` | Server TLS (self-signed generated on first start unless `--tlscert/--tlskey`; legacy `--sslcert/--sslkey`) |
| `/data/certs/mtls-cert.pem`, `mtls-key.pem`, `mtls-ca-cert.pem` | Edge mTLS (BE) |
| `/data/tls/{endpointId}/ca.pem`, `cert.pem`, `key.pem` | Docker TLS client material per environment |
| `/data/ldap/...` | LDAP TLS CA **(unverified sub-layout)** |
| `/data/compose/{stackId}/` | Compose project: `docker-compose.yml` (default entry point), additional files, `stack.env`; Git stacks hold a clone. Kubernetes manifests default name `k8s-deployment.yml`. |
| `/data/edge_stacks/{id}/` | Edge stack files (versioned sub-folders **(unverified)**) |
| `/data/edge_jobs/{id}/` | Edge job scripts and collected logs |
| `/data/custom_templates/{id}/` | Custom template files |
| `/data/chisel/private-key.pem` | Edge tunnel server key (fingerprint embedded in Edge keys) |
| `/data/bin/` | Bundled binaries location (historically docker-compose, kubectl, helm) |
| `/data/tmp/` | Temp |
| `/data/scheduled-backups/` | BE scheduled local backups (`PORTAINER_BACKUP_PATH`) |
| `/data/extensions/` | Legacy |

### 4.5 Schema evolution and what an importer must handle

- `VERSION.SchemaVersion` now tracks the Portainer release string (e.g. `"2.45.0"`); older
  databases (pre ~2.15) used an integer `DB_VERSION` key and separate `INSTANCE_ID`/`EDITION`
  keys **(unverified exact key names)**. Model comments refer to deprecations by integer
  DBVersion (2, 4, 18, 22, 25, 31...).
- Portainer migrates in place on start and keeps a backup copy before migrating (`--rollback`
  restores the previous one). Our importer should **refuse unknown future schema versions**
  and support a documented window (proposal: 2.19 through 2.45.x, plus best effort older).
- Deprecated fields still present must be mapped: registry `AuthorizedUsers/AuthorizedTeams`
  (<=18) and `UserAccessPolicies/TeamAccessPolicies` (<=31) -> `RegistryAccesses`; endpoint
  `AuthorizedUsers/AuthorizedTeams` -> access policies; resource control `OwnerId` (<=2);
  stack `GitConfig` (pre-2.45) vs `WorkflowID` + `sources` bucket (2.45); `AutoUpdate.Interval`
  moved to the Source; settings `EnableHostManagementFeatures` moved per environment.
- Secrets in plaintext JSON (unless DB encryption): registry passwords, Git passwords, LDAP
  reader password, OAuth client secret, Azure keys. Re-encrypt in our store.
- Passwords are bcrypt: import as-is so users keep their passwords. API key digests are
  SHA-256 based: import as-is so existing `ptr_...` keys keep working (if we keep the same
  hashing), with a security option to revoke all.
- Files referenced by path (`ProjectPath`, TLS paths, custom template paths) must be copied
  from `/data` together with the DB; paths are absolute and assume `/data`.
- Snapshots are large and disposable: skip them.
- Edge data, ACI and Nomad environments: import as disabled/unsupported records with a report.
- Encrypted DBs: need the original secret file.
- Alternative import path: the documented backup archive (`POST /api/backup`) contains the DB
  and stack files; and an API-based import (read-only crawl with an admin API key) avoids
  touching the DB at all but cannot recover password hashes or secrets.

---

## 5. Default ports, paths and CLI

### 5.1 Ports

| Port | Purpose |
|---|---|
| 9443/tcp | HTTPS UI + API (default since 2.9, self-signed cert) |
| 9000/tcp | HTTP UI + API (legacy; served only with `--http-enabled` on new installs **(unverified default behaviour since 2.9)**; disabled with `--http-disabled`) |
| 8000/tcp | Edge tunnel server (chisel); only needed for Edge agents |
| 9001/tcp | Agent API (on managed hosts) |
| 80/tcp | Edge agent setup UI (when started without key) |
| 30777 / 30779 / 30776 | Helm chart NodePorts for 9000 / 9443 / 8000 |
| 30778 | Kubernetes agent NodePort |

### 5.2 Typical Docker install

```
docker volume create portainer_data
docker run -d -p 8000:8000 -p 9443:9443 --name portainer --restart=always \
  -v /var/run/docker.sock:/var/run/docker.sock \
  -v portainer_data:/data \
  portainer/portainer-ce:lts
```

Swarm: stack with Portainer service on a manager plus global agent service on an overlay
network, `AGENT_CLUSTER_ADDR=tasks.agent`.

### 5.3 CLI flags (CE 2.45)

| Flag | Default | Meaning |
|---|---|---|
| `--bind`, `-p` | `:9000` | HTTP bind |
| `--bind-https` | `:9443` | HTTPS bind |
| `--http-enabled` / `--http-disabled` | false / false | Enable or disable plain HTTP |
| `--tunnel-addr`, `--tunnel-port` | `0.0.0.0`, `8000` | Edge tunnel server |
| `--data`, `-d` | `/data` | Data directory |
| `--assets`, `-a` | `./` | UI assets |
| `--base-url`, `-b` | `/` | Sub-path behind reverse proxy |
| `--host`, `-H` | | Environment URL to auto-create on first start (e.g. `unix:///var/run/docker.sock`, `tcp://...`) |
| `--tlsverify`, `--tlscacert`, `--tlscert`, `--tlskey`, `--tlsskipverify` | false, `/certs/ca.pem`, `/certs/cert.pem`, `/certs/key.pem` | TLS for `--host`; since 2.33.2 `--tlscert/--tlskey` also replace `--sslcert/--sslkey` for the server cert |
| `--ssl`, `--sslcert`, `--sslkey`, `--sslcacert` | | Deprecated server cert flags |
| `--mtlscacert`, `--mtlscert`, `--mtlskey` | | Edge mTLS (BE) |
| `--admin-password` | | bcrypt hash for the initial admin |
| `--admin-password-file` | | Plain-text initial admin password file |
| `--setup-token`, `--no-setup-token` | auto | First-run claim protection |
| `--snapshot-interval` | `5m` | Snapshot job period |
| `--hide-label`, `-l` | | Hide containers by label (repeatable `name=value`) |
| `--logo`, `--templates`, `-t` | | Branding / templates URL |
| `--edge-compute` | false | Enable Edge features |
| `--edge-portainer-url`, `--edge-tunnel-server-address`, `--edge-trust-on-first-connect` | | Edge connectivity |
| `--feat` (`FEATURE_FLAG`) | | Feature flags |
| `--secret-key-name` | `portainer` | DB encryption key file name in `/run/secrets` |
| `--kubectl-shell-image` (`KUBECTL_SHELL_IMAGE`) | `portainer/kubectl-shell:<version>` | kubectl shell image |
| `--trusted-origins` (`TRUSTED_ORIGINS`), `--trusted-proxies` | | CSRF origins / proxy IPs |
| `--csp` / `--no-csp` (`CSP`) | true | Content-Security-Policy header |
| `--compact-db` (`COMPACT_DB`), `--max-batch-size`, `--max-batch-delay`, `--initial-mmap-size` | false, 1000, 20ms | DB tuning |
| `--log-level` | `INFO` | DEBUG/INFO/WARN/ERROR |
| `--log-mode` | `PRETTY` | PRETTY/NOCOLOR/JSON |
| `--pull-limit-check-disabled` | false | Docker Hub rate-limit check |
| `--rollback` | | Roll DB back to pre-migration backup |
| `--license-key`, `--syslog-*` | | BE only |
| Removed in 2.0: `--no-auth`, `--external-endpoints`, `--sync-interval`, `--templates-file`, `--no-snapshot` | | |

Environment: `AGENT_SECRET` (shared secret with agents), `PORTAINER_BACKUP_PATH` (BE).

---

## 6. Kubernetes deployment of Portainer

- Helm repo `https://portainer.github.io/k8s/`, chart `portainer/portainer`, install:
  `helm upgrade --install --create-namespace -n portainer portainer portainer/portainer
  [--set tls.force=true] [--set service.type=LoadBalancer] [--set ingress.enabled=true ...]`.
  Plain manifests: `https://downloads.portainer.io/ce-lts/portainer.yaml` (NodePort) and
  `portainer-lb.yaml` (LoadBalancer).
- Chart values (2.45.5): `image.repository portainer/portainer-ce`, `image.tag 2.45.5`,
  `enterpriseEdition.enabled false`, `serviceAccount.name portainer-sa-clusteradmin`,
  `localMgmt true` (register the local cluster as environment), `service.type NodePort`,
  `httpPort 9000`, `httpsPort 9443`, `httpNodePort 30777`, `httpsNodePort 30779`,
  `edgePort 8000`, `edgeNodePort 30776`, `tls.force false`, `tls.existingSecret`,
  `trusted_origins.enabled/domains`, `mtls.enable/existingSecret`,
  `dbEncryption.existingSecret`, `adminPassword.existingSecret`, `feature.flags []`,
  `ingress.{enabled, ingressClassName, annotations, hosts, tls}`, `extraEnv`, `resources`,
  `nodeSelector`, `tolerations`, `persistence.{enabled true, size 10Gi, storageClass,
  existingClaim, annotations}`.
- Objects: Namespace `portainer`; ServiceAccount `portainer-sa-clusteradmin`;
  **ClusterRoleBinding to `cluster-admin`**; PVC (10Gi, needs a default StorageClass or an
  explicit one); Deployment with **1 replica, `Recreate` strategy** (bbolt single-writer),
  container ports 9000/9443/8000, `/data` volume, optional `/certs` (TLS secret mounted as
  `tls.crt`/`tls.key` with `--tlscert`/`--tlskey`, and `--http-disabled` when `tls.force`),
  `/certs/mtls`, DB key mounted at `/run/secrets/portainer` (CE) or `/run/portainer/portainer`
  (BE), admin password file at `/run/portainer/admin-password`; Service (NodePort/LB/ClusterIP)
  plus optional Ingress.
- Docs recommend pinning the pod to its node (`nodeSelector kubernetes.io/hostname`) when using
  node-local storage so the PVC stays reachable.
- Per-user Kubernetes identities: Portainer creates ServiceAccounts for users in the
  `portainer` namespace and binds them according to role/namespace access; the kubectl shell
  pod also runs in `portainer` namespace **(unverified exact names)**.

---

## 7. UI/UX gaps and pain points to improve on

- **Scale**: container, image and environment lists render and filter client-side after
  fetching everything; hundreds of containers or many environments make tables slow. We need
  server-side paging/filtering plus virtualised tables.
- **Snapshot staleness**: home page and some views rely on periodic snapshots (5 min default),
  so state lags reality; "refresh" semantics are confusing. Prefer live watches (Docker events,
  k8s informers) pushed over WebSocket/SSE.
- **Logs**: fixed tail size, client-side text filter only, no regex, no multi-container/
  multi-pod aggregation, no level highlighting or JSON log parsing, poor performance on large
  outputs, no deep links to a time range. Worker + WASM filtering and virtualised rendering
  are a clear win.
- **Terminal**: basic xterm, no reconnect, no copy-on-select settings, no session sharing, no
  file upload/download from the console.
- **Mixed Angular/React UI**: inconsistent forms, spacing and behaviours between migrated and
  legacy pages; many full-page reloads; weak keyboard navigation; no command palette.
- **Kubernetes abstraction**: the "Application" model hides kinds (replicated/global/persisted
  -> Deployment/DaemonSet/StatefulSet), confusing experienced users; CRDs, Jobs, HPA, network
  policies are second-class. Provide native views first and an optional app-centric view.
- **GitOps UX**: no diff preview before redeploy, polling-only status, unclear async
  deployment state (409s since 2.41), little visibility into what changed between commits.
- **Stack editing**: no compose schema validation or linting in the editor, env vars edited
  as a flat list, no secret masking, no side-by-side diff on update.
- **Upsell noise in CE**: BE-only features shown greyed out with upgrade prompts throughout
  the CE UI.
- **Access control complexity**: CE has only admin vs standard users; the resource ownership
  model (public/admins/restricted) is invisible until something is hidden; no "why can't I see
  this" explanation (BE has an effective access viewer).
- **Kubeconfig**: only available over HTTPS, all-or-nothing per environment, long-lived tokens
  by default (`KubeconfigExpiry` "0").
- **Edge latency**: interactive Edge management waits for the tunnel to come up (poll
  interval), poor feedback while connecting.
- **Mobile/tablet**: not usable on small screens; no PWA/offline shell.
- **Setup friction (2.43+)**: setup token in logs and 5-minute claim window regularly confuse
  users of NAS/marketplace installs.
- **Notifications**: toast-only, no persistent event centre with filters; no per-user
  notification preferences.
- **Search**: no global search across environments/resources.

---

## Appendix A. Sources

- Portainer CE OpenAPI 3.0 spec 2.45.5 and history 2.27.9..2.45.5:
  `https://api-docs.portainer.io/?edition=ce` (`ce-versions.json`, `versions/ce/<v>/openapi.yaml`).
- Portainer documentation (markdown variants via `.md` suffix): `docs.portainer.io` pages
  `admin/user/roles`, `advanced/access-control`, `advanced/cli`,
  `advanced/kubernetes-roles-and-bindings`, `advanced/db-encryption`, `advanced/edge-agent`,
  `advanced/deprecated`, `advanced/app-templates/format`, `admin/settings/general`,
  `faqs/installing/setup-token`, `user/kubernetes/*`, `user/docker/*`, `api/access`,
  `api/examples`, FAQ "Why did my API client start getting 409 errors after upgrading?".
- GitHub releases `portainer/portainer` (2.45.x / 2.39.x notes).
- `portainer/agent` README (protocol, env vars, Edge key format).
- `portainer/k8s` Helm chart (`charts/portainer/values.yaml`, templates).
- Terraform provider `portainer/portainer` registry metadata and public repository
  (`portainer/terraform-provider-portainer`) README and resource definitions.
- `carlrygart/portainer-stack-deploy` and `cssnr/portainer-stack-deploy-action` sources.
- Public constants (bucket names, file names, header names, defaults) were read from the
  `portainer/portainer` repository solely to document the external data and wire formats;
  no code is reused.
