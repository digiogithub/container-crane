// Hand-written until the server publishes its OpenAPI document; then these are
// generated with openapi-typescript (ADR 0003).

/** `GET /api/status` (compatible API, PascalCase). */
export interface Status {
  Version: string;
  InstanceID: string;
}

/** `GET /api/crane/system/info` (native API). */
export interface SystemInfo {
  name: string;
  version: string;
  compat_version: string;
  instance_id: string;
  uptime_secs: number;
}

// ---------------------------------------------------------------------------
// Session and users (compatible API, PascalCase).

/** 1 administrator, 2 standard user. */
export type UserRole = 1 | 2;

export interface User {
  Id: number;
  Username: string;
  Role: UserRole;
}

export interface AuthProvider {
  id: "github" | "google" | "oidc" | string;
  /** Display name (generic OpenID Connect provider). */
  name?: string | null;
  login_url: string;
}

export interface ApiKey {
  id: number;
  description: string;
  prefix: string;
  dateCreated: number;
  lastUsed: number;
}

export interface ApiKeyCreated {
  rawAPIKey: string;
  apiKey: ApiKey;
}

export type SsoProvider = "github" | "google" | "oidc";

export interface SsoIdentity {
  id: number;
  email: string;
  provider: SsoProvider | null;
  user_id: number;
  pinned: boolean;
}

/** Domain or GitHub organisation rule: a matching sign-in creates a pending request. */
export interface SsoDomainRule {
  id: number;
  provider: SsoProvider;
  domain?: string | null;
  /** GitHub only. */
  org?: string | null;
  team_id?: number | null;
  enabled: boolean;
}

/** A sign-in that matched a rule and waits for an administrator (times are Unix seconds). */
export interface SsoPendingRequest {
  id: number;
  email: string;
  provider: SsoProvider;
  rule_id: number;
  requested_at: number;
  last_seen: number;
}

export interface SsoApproval {
  user_id: number;
  username: string;
}

export type BindingRole =
  | "environment_administrator"
  | "operator"
  | "helpdesk"
  | "standard_user"
  | "read_only_user";

export interface RoleBinding {
  id?: number;
  subject: { kind: "user" | "team"; id: number };
  scope: { kind: "environment" | "environment_group"; id: number };
  role: BindingRole;
}

// ---------------------------------------------------------------------------
// Environments.

export type EnvironmentKind =
  | "docker"
  | "docker_agent"
  | "docker_edge_agent"
  | "kubernetes_local"
  | "kubernetes_kubeconfig"
  | "kubernetes_edge_agent"
  | (string & {});

/** Edge state of an edge environment (native API, read-only). */
export interface EdgeView {
  edge_key: string;
  /** The edge ID the agent must be started with (administrators only). */
  edge_id?: string;
  /** Whether the agent has polled at least once. */
  associated: boolean;
  checkin_interval: number;
  /** Unix time of the last poll. */
  last_check_in: number | null;
  heartbeat: boolean;
  tunnel: "IDLE" | "REQUIRED" | "ACTIVE";
  /** The agent pushes snapshots and fetches queued commands (no tunnel). */
  async_mode: boolean;
  agent_version: string | null;
  server_url: string;
  tunnel_addr: string;
}

/** `GET /api/crane/environments` (native). */
export interface Environment {
  id: number;
  name: string;
  kind: EnvironmentKind;
  url: string;
  public_url?: string | null;
  group_id?: number | null;
  tag_ids: number[];
  tls_enabled?: boolean;
  edge?: EdgeView;
}

/** PEM material for a Docker API over TLS (`tcp://` URLs). */
export interface DockerTls {
  ca_pem?: string | null;
  cert_pem?: string | null;
  key_pem?: string | null;
  skip_verify: boolean;
}

export interface EnvironmentCreate {
  name: string;
  kind: EnvironmentKind;
  url: string;
  kubeconfig?: string;
  tls?: DockerTls;
  /** Edge: `host:port` agents open their tunnel to (default: URL host, tunnel port). */
  tunnel_addr?: string;
  /** Edge: seconds between polls. */
  checkin_interval?: number;
}

/** `PUT /api/endpoints/{id}` (compatible). */
export interface EndpointUpdate {
  Name?: string;
  URL?: string;
  PublicURL?: string;
  GroupID?: number;
  TagIDs?: number[];
}

export interface EndpointSnapshot {
  DockerVersion?: string;
  RunningContainerCount?: number;
  StoppedContainerCount?: number;
  HealthyContainerCount?: number;
  UnhealthyContainerCount?: number;
  ImageCount?: number;
  VolumeCount?: number;
  TotalCPU?: number;
  TotalMemory?: number;
  KubernetesVersion?: string;
  NodeCount?: number;
  Time?: number;
}

/** `GET /api/endpoints` (compatible): status and snapshots. */
export interface Endpoint {
  Id: number;
  Name: string;
  Type: number;
  URL: string;
  PublicURL?: string;
  GroupId?: number;
  TagIds?: number[];
  /** 1 up, 2 down. */
  Status: number;
  Snapshots?: EndpointSnapshot[] | null;
  Kubernetes?: { Snapshots?: EndpointSnapshot[] | null } | null;
}

// ---------------------------------------------------------------------------
// Stacks (compatible API).

/** 1 Swarm stack, 2 compose (standalone), 3 Kubernetes manifest. */
export type StackType = 1 | 2 | 3;
/** 1 active, 2 inactive, 3 deploying, 4 error. */
export type StackStatus = 1 | 2 | 3 | 4;

export interface StackEnvVar {
  name: string;
  value: string;
}

/** Git settings of a stack deployed from a repository (the password is never returned). */
export interface StackGitConfig {
  URL: string;
  ReferenceName: string;
  ConfigFilePath: string;
  /** Commit currently deployed. */
  ConfigHash: string;
  TLSSkipVerify: boolean;
  Authentication: { Username: string; Password: string } | null;
}

export interface StackAutoUpdate {
  /** e.g. `5m`, `1h`; empty when polling is off. */
  Interval: string;
  /** Webhook UUID; empty when off. */
  Webhook: string;
  ForcePullImage: boolean;
  ForceUpdate: boolean;
}

export interface Stack {
  Id: number;
  Name: string;
  Type: StackType;
  EndpointId: number;
  Status: StackStatus;
  Env: StackEnvVar[] | null;
  Namespace?: string;
  /** Swarm cluster ID (Swarm stacks). */
  SwarmId?: string;
  EntryPoint?: string;
  CreationDate: number;
  CreatedBy: string;
  UpdateDate: number;
  UpdatedBy: string;
  GitConfig?: StackGitConfig | null;
  AutoUpdate?: StackAutoUpdate | null;
  Webhook?: string;
  ResourceControl?: ResourceControl | null;
}

/** `AutoUpdate` of the repository payloads. */
export interface AutoUpdatePayload {
  Interval: string;
  Webhook: string;
  ForcePullImage: boolean;
}

/** `POST /api/stacks/create/{standalone,kubernetes}/repository` body. */
export interface StackCreateRepository {
  /** Compose stacks. */
  Name?: string;
  /** Kubernetes stacks. */
  StackName?: string;
  Namespace?: string;
  RepositoryURL: string;
  RepositoryReferenceName: string;
  /** Compose stacks. */
  ComposeFile?: string;
  /** Kubernetes stacks. */
  ManifestFile?: string;
  RepositoryAuthentication: boolean;
  RepositoryUsername?: string;
  RepositoryPassword?: string;
  Env?: StackEnvVar[];
  AutoUpdate?: AutoUpdatePayload | null;
  TLSSkipVerify: boolean;
  /** Swarm stacks: the cluster ID from `GET /info`. */
  SwarmID?: string;
}

/** `POST /api/stacks/{id}/git` and `PUT /api/stacks/{id}/git/redeploy` body (absent = keep). */
export interface StackGitUpdate {
  RepositoryReferenceName?: string;
  RepositoryAuthentication?: boolean;
  RepositoryUsername?: string;
  RepositoryPassword?: string;
  Env?: StackEnvVar[];
  AutoUpdate?: AutoUpdatePayload;
  TLSSkipVerify?: boolean;
  Prune?: boolean;
  PullImage?: boolean;
}

// ---------------------------------------------------------------------------
// Registries (compatible API).

/** 1 Quay, 2 Azure, 3 custom, 4 GitLab, 5 ProGet, 6 Docker Hub, 7 ECR, 8 GitHub. */
export type RegistryType = 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8;

export interface Registry {
  Id: number;
  Type: RegistryType;
  Name: string;
  URL: string;
  BaseURL: string;
  Authentication: boolean;
  Username: string;
}

/** `POST /api/registries` / `PUT /api/registries/{id}` body (update: absent keeps, empty password keeps). */
export interface RegistryPayload {
  Name: string;
  Type: RegistryType;
  URL: string;
  Authentication: boolean;
  Username?: string;
  Password?: string;
}

// ---------------------------------------------------------------------------
// Teams, groups, tags (compatible API).

export interface Team {
  Id: number;
  Name: string;
}

/** Role 1 leader, 2 member. */
export interface TeamMembership {
  Id: number;
  UserID: number;
  TeamID: number;
  Role: 1 | 2;
}

export interface EndpointGroup {
  Id: number;
  Name: string;
  Description: string;
  TagIds: number[];
}

export interface Tag {
  ID: number;
  Name: string;
  Endpoints: Record<string, boolean>;
}

// ---------------------------------------------------------------------------
// Native extras.

export interface ActivityEntry {
  id: number;
  /** Unix seconds. */
  ts: number;
  user_id?: number | null;
  username: string;
  action: string;
  target: string;
  environment_id: number | null;
  result: string;
}

/** A sign-in attempt (`GET /api/crane/auth-log`). */
export interface AuthLogEntry {
  id: number;
  /** Unix seconds. */
  ts: number;
  username: string;
  origin: string;
  method: string;
  result: "success" | "failure" | string;
  reason: string;
}

export interface NamespaceAccess {
  users: number[];
  teams: number[];
}

/** A named view over namespaces of a Kubernetes environment (ADR 0018). */
export interface Project {
  id: number;
  name: string;
  description: string;
  environment_id: number;
  namespaces: string[];
  links: { label: string; url: string }[];
  /** Picked workloads; a namespace without entries contributes all of its resources. */
  resources: ProjectResource[];
  created_at: number;
}

export type ProjectResourceKind = 'deployment' | 'statefulset' | 'daemonset' | 'cronjob';

export interface ProjectResource {
  namespace: string;
  kind: ProjectResourceKind;
  name: string;
}

export type ProjectInput = Omit<Project, 'id' | 'created_at'>;

export interface DrainReport {
  evicted: string[];
  skipped: string[];
  failed: string[];
}

// ---------------------------------------------------------------------------
// Ownership (compatible resource controls).

/** 6 stack, 8 custom template (others: Docker resources). */
export type ResourceControlType = 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8;

export interface ResourceControl {
  Id: number;
  ResourceId: string;
  SubResourceIds?: string[];
  Type: ResourceControlType;
  UserAccesses: { UserId: number; AccessLevel?: number }[];
  TeamAccesses: { TeamId: number; AccessLevel?: number }[];
  Public: boolean;
  AdministratorsOnly: boolean;
  System?: boolean;
}

/** `PUT /api/resource_controls/{id}` body. */
export interface ResourceControlUpdate {
  Public: boolean;
  AdministratorsOnly: boolean;
  Users: number[];
  Teams: number[];
}

/** `POST /api/resource_controls` body (administrators). */
export interface ResourceControlCreate extends ResourceControlUpdate {
  ResourceID: string;
  Type: ResourceControlType;
}

// ---------------------------------------------------------------------------
// Instance settings (compatible, administrators).

export interface InstanceSettings {
  LogoURL: string;
  SnapshotInterval: string;
  UserSessionTimeout: string;
  TemplatesURL: string;
  HelmRepositoryURL: string;
  /** Serve the MCP endpoint `/mcp` for AI agents. */
  McpEnabled: boolean;
  /** Offer MCP tools that change things (start/stop, scale, redeploy…); read-only otherwise. */
  McpWriteTools: boolean;
  /** 1 internal, 2 LDAP. */
  AuthenticationMethod?: number;
  LDAPSettings?: LdapSettings;
  [key: string]: unknown;
}

/** Subject of an MCP management-tools grant; role 1 = administrators, 2 = standard users. */
export type McpGrantKind = "user" | "team" | "role";

export interface McpWriteGrants {
  /** Global upper bound (McpWriteTools). */
  global: boolean;
  roles: number[];
  teams: number[];
  users: number[];
}

export interface McpWriteAccess {
  user_id: number;
  allowed: boolean;
  global: boolean;
  /** Grants that apply: 'user', 'role:1', 'team:3'. */
  sources: string[];
}

export interface LdapSearchSettings {
  BaseDN: string;
  Filter: string;
  UserNameAttribute: string;
}

export interface LdapGroupSearchSettings {
  GroupBaseDN: string;
  GroupFilter: string;
  GroupAttribute: string;
}

/** `LDAPSettings` of `GET /api/settings`; the reader password is never returned. */
export interface LdapSettings {
  AnonymousMode: boolean;
  ReaderDN: string;
  URL: string;
  URLs: string[];
  TLSConfig: { TLS: boolean; TLSSkipVerify: boolean; TLSCACert: string };
  StartTLS: boolean;
  SearchSettings: LdapSearchSettings[];
  GroupSearchSettings: LdapGroupSearchSettings[];
  AutoCreateUsers: boolean;
  ServerType: number;
  /** A reader password is stored. */
  PasswordSet: boolean;
}

/** `LDAPSettings` as written: like {@link LdapSettings}, plus the reader password (empty keeps the stored one). */
export type LdapSettingsInput = Omit<
  LdapSettings,
  "URL" | "ServerType" | "PasswordSet"
> & { Password?: string };

/** `POST /api/backup/s3/restore` on a fresh instance: connection details and the archive key. */
export interface S3FreshRestore {
  key: string;
  password: string;
  s3CompatibleHost: string;
  region: string;
  bucketName: string;
  accessKeyID: string;
  secretAccessKey: string;
  pathStyle: boolean;
}

/** `GET /api/crane/registries/{id}/catalog`: one page of repositories. */
export interface RegistryCatalog {
	repositories: string[];
	/** Pass back as `last` for the next page. */
	next?: string;
}

/** `GET /api/crane/registries/{id}/tags`. */
export interface RegistryTags {
	repository: string;
	tags: string[];
	truncated: boolean;
}

export interface RegistryPlatform {
	os: string;
	architecture: string;
	variant?: string;
	digest: string;
	size: number;
}

/** `GET /api/crane/registries/{id}/manifest`. */
export interface RegistryManifest {
	digest: string;
	mediaType: string;
	kind: 'index' | 'image';
	size: number;
	platforms: RegistryPlatform[];
	created?: string;
	os?: string;
	architecture?: string;
	layers: number;
	layersSize: number;
}
