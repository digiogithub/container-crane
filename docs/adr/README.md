# Architecture Decision Records

Format: `NNNN-short-title.md` with Status / Context / Decision / Alternatives /
Consequences. A decision is changed by a new ADR that supersedes the old one (update
the old one's status to `Superseded by NNNN`), never by silently editing it.

| ADR | Title | Status |
|-----|-------|--------|
| [0001](0001-backend-stack.md) | Backend stack: Rust, tokio, axum, single binary | Accepted |
| [0002](0002-data-store.md) | Data store: embedded SQLite via sqlx | Accepted |
| [0003](0003-frontend-framework.md) | Frontend framework | Accepted |
| [0004](0004-wasm-workers.md) | WebAssembly + Web Worker strategy | Accepted (metrics module amended by 0015) |
| [0005](0005-terminal.md) | Terminal emulator | Accepted |
| [0006](0006-authentication-sso.md) | Authentication, SSO and the email allow-list | Accepted |
| [0007](0007-authorization-rbac.md) | Authorization model (RBAC) | Accepted |
| [0008](0008-portainer-api-compat.md) | Portainer-compatible API layer | Accepted |
| [0009](0009-portainer-migration.md) | Migration from an existing Portainer | Accepted |
| [0010](0010-agent-strategy.md) | Agent and Edge Agent strategy | Accepted |
| [0011](0011-packaging-install.md) | Packaging: image, Helm chart for k3s, compose | Accepted |
| [0012](0012-stacks-helm-execution.md) | Executing compose stacks and Helm | Accepted |
| [0013](0013-backup-restore.md) | Backup and restore | Accepted |
| [0014](0014-mcp-server.md) | MCP server for user agents | Accepted |
| [0015](0015-metrics-aggregation-worker.md) | Usage metrics: TypeScript aggregation in a web worker | Accepted |
| [0016](0016-notifications.md) | Persistent notifications and outbound channels | Accepted |
| [0017](0017-gitops-sources-workflows.md) | GitOps sources and workflows | Accepted |
| [0018](0018-projects-and-sidebar.md) | Projects and a per-user sidebar | Accepted |
| [0019](0019-project-resources-and-alerts.md) | Project resources and project alert channels | Accepted |
