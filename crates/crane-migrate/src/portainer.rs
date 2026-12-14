//! Reads a reference-product data store (`portainer.db`, or `portainer.edb` with its
//! key file) and turns it into an import [`Plan`]. Pure: applying the plan to our
//! store is the server's job. Field names follow the reference's public API models
//! (ADR 0008/0009); unknown fields are ignored.

use std::collections::BTreeMap;

use aes_gcm::aead::Aead;
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use crane_core::model::EnvironmentKind;
use crane_core::rbac::{BuiltinRole, RoleBinding, Scope, Subject};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};

use crate::bolt::{Bolt, BoltError, Entry};

/// Oldest and newest schema versions we import.
pub const MIN_VERSION: (u32, u32) = (2, 19);
pub const MAX_VERSION: (u32, u32) = (2, 45);

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error(transparent)]
    Bolt(#[from] BoltError),
    #[error("the database is encrypted: the key file is required")]
    KeyRequired,
    #[error("cannot decrypt the database: wrong key file?")]
    Decrypt,
    #[error("unsupported schema version {0} (supported {min}..={max})", min = fmt_ver(MIN_VERSION), max = fmt_ver(MAX_VERSION))]
    Version(String),
    #[error("{bucket}/{key}: {message}")]
    Record { bucket: String, key: String, message: String },
}

fn fmt_ver(v: (u32, u32)) -> String {
    format!("{}.{}", v.0, v.1)
}

/// AES-256-GCM value decryption (key = SHA-256 of the key file bytes, value =
/// nonce(12) || ciphertext || tag(16); the literal `false` is stored in clear).
#[derive(Clone)]
pub struct Decryptor(Aes256Gcm);

impl std::fmt::Debug for Decryptor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Decryptor")
    }
}

impl Decryptor {
    pub fn from_key_file(bytes: &[u8]) -> Self {
        let key: [u8; 32] = Sha256::digest(bytes).into();
        Self(Aes256Gcm::new(&key.into()))
    }

    pub fn decrypt(&self, value: &[u8]) -> Result<Vec<u8>, ImportError> {
        if value == b"false" {
            return Ok(value.to_vec());
        }
        if value.len() < 12 + 16 {
            return Err(ImportError::Decrypt);
        }
        let (nonce, ct) = value.split_at(12);
        let nonce: [u8; 12] = nonce.try_into().map_err(|_| ImportError::Decrypt)?;
        self.0.decrypt(&Nonce::from(nonce), ct).map_err(|_| ImportError::Decrypt)
    }
}

// --- Source records (subset of the reference models) -------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct VersionRec {
    #[serde(default)]
    schema_version: String,
    #[serde(default, rename = "InstanceID")]
    instance_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct UserRec {
    id: i64,
    username: String,
    #[serde(default)]
    password: String,
    role: i64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct TeamRec {
    id: i64,
    name: String,
}

#[derive(Debug, Deserialize)]
struct MembershipRec {
    #[serde(rename = "UserID")]
    user_id: i64,
    #[serde(rename = "TeamID")]
    team_id: i64,
    #[serde(rename = "Role")]
    role: i64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApiKeyRec {
    user_id: i64,
    #[serde(default)]
    description: String,
    #[serde(default)]
    prefix: String,
    digest: String,
    #[serde(default)]
    date_created: i64,
    #[serde(default)]
    last_used: i64,
}

#[derive(Debug, Default, Deserialize)]
struct Policy {
    #[serde(rename = "RoleId", default)]
    role_id: i64,
}

type Policies = BTreeMap<String, Policy>;

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct TlsRec {
    #[serde(rename = "TLS", default)]
    tls: bool,
    #[serde(rename = "TLSSkipVerify", default)]
    skip_verify: bool,
    #[serde(rename = "TLSCACert", default)]
    ca: Option<String>,
    #[serde(rename = "TLSCert", default)]
    cert: Option<String>,
    #[serde(rename = "TLSKey", default)]
    key: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct EndpointRec {
    id: i64,
    name: String,
    #[serde(rename = "Type")]
    kind: i64,
    #[serde(rename = "URL", default)]
    url: String,
    #[serde(rename = "PublicURL", default)]
    public_url: String,
    #[serde(default = "unassigned")]
    group_id: i64,
    #[serde(default)]
    tag_ids: Vec<i64>,
    #[serde(rename = "TLSConfig", default)]
    tls: TlsRec,
    #[serde(default)]
    user_access_policies: Policies,
    #[serde(default)]
    team_access_policies: Policies,
}

fn unassigned() -> i64 {
    1
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct GroupRec {
    id: i64,
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    tag_ids: Vec<i64>,
    #[serde(default)]
    user_access_policies: Policies,
    #[serde(default)]
    team_access_policies: Policies,
}

#[derive(Debug, Deserialize)]
struct TagRec {
    #[serde(rename = "ID")]
    id: i64,
    #[serde(rename = "Name")]
    name: String,
}

#[derive(Debug, Deserialize)]
struct PairRec {
    name: String,
    #[serde(default)]
    value: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RegistryRec {
    id: i64,
    name: String,
    #[serde(rename = "Type")]
    kind: i64,
    #[serde(rename = "URL", default)]
    url: String,
    #[serde(rename = "BaseURL", default)]
    base_url: String,
    #[serde(default)]
    authentication: bool,
    #[serde(default)]
    username: String,
    #[serde(default)]
    password: String,
    #[serde(default)]
    registry_accesses: Option<std::collections::BTreeMap<String, RegistryAccessRec>>,
}

/// The `settings` bucket's single record (only what the import uses).
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct SettingsRec {
    authentication_method: i64,
    #[serde(rename = "LDAPSettings")]
    ldap_settings: Option<LdapRec>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct LdapRec {
    anonymous_mode: bool,
    #[serde(rename = "ReaderDN")]
    reader_dn: String,
    password: String,
    #[serde(rename = "URL")]
    url: String,
    #[serde(rename = "URLs")]
    urls: Option<Vec<String>>,
    #[serde(rename = "TLSConfig")]
    tls_config: LdapTlsRec,
    #[serde(rename = "StartTLS")]
    start_tls: bool,
    search_settings: Option<Vec<LdapSearchRec>>,
    group_search_settings: Option<Vec<LdapGroupSearchRec>>,
    auto_create_users: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct LdapTlsRec {
    #[serde(rename = "TLS")]
    tls: bool,
    #[serde(rename = "TLSSkipVerify")]
    skip_verify: bool,
    #[serde(rename = "TLSCACert")]
    ca_path: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct LdapSearchRec {
    #[serde(rename = "BaseDN")]
    base_dn: String,
    filter: String,
    user_name_attribute: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct LdapGroupSearchRec {
    #[serde(rename = "GroupBaseDN")]
    group_base_dn: String,
    group_filter: String,
    group_attribute: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct RegistryAccessRec {
    user_access_policies: Option<std::collections::BTreeMap<String, serde_json::Value>>,
    team_access_policies: Option<std::collections::BTreeMap<String, serde_json::Value>>,
    namespaces: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct StackRec {
    id: i64,
    name: String,
    #[serde(rename = "Type")]
    kind: i64,
    #[serde(rename = "EndpointId")]
    endpoint_id: i64,
    #[serde(default)]
    entry_point: String,
    #[serde(default)]
    env: Vec<PairRec>,
    #[serde(default)]
    namespace: String,
    #[serde(default, rename = "SwarmId")]
    swarm_id: String,
    #[serde(default)]
    project_path: String,
    #[serde(default)]
    created_by: String,
    #[serde(default)]
    creation_date: i64,
    #[serde(default)]
    git_config: Option<serde_json::Value>,
    /// Served by the API inside stack lists (the database keeps it in `resource_control`).
    #[serde(default)]
    resource_control: Option<ControlRec>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ControlRec {
    #[serde(default)]
    resource_id: String,
    #[serde(default)]
    sub_resource_ids: Option<Vec<String>>,
    #[serde(rename = "Type")]
    kind: i64,
    #[serde(default)]
    user_accesses: Option<Vec<UserAccessRec>>,
    #[serde(default)]
    team_accesses: Option<Vec<TeamAccessRec>>,
    #[serde(default)]
    public: bool,
    #[serde(default)]
    administrators_only: bool,
}

#[derive(Debug, Clone, Deserialize)]
struct UserAccessRec {
    #[serde(rename = "UserId")]
    user_id: i64,
}

#[derive(Debug, Clone, Deserialize)]
struct TeamAccessRec {
    #[serde(rename = "TeamId")]
    team_id: i64,
}

// --- Plan ------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanUser {
    pub id: i64,
    pub username: String,
    /// bcrypt hash, kept so users keep their passwords (`None` for SSO-only users).
    pub password_hash: Option<String>,
    pub admin: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanTls {
    pub skip_verify: bool,
    /// Paths as recorded (absolute, under the source data directory).
    pub ca_path: Option<String>,
    pub cert_path: Option<String>,
    pub key_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanEnvironment {
    pub id: i64,
    pub name: String,
    pub kind: EnvironmentKind,
    pub url: String,
    pub public_url: Option<String>,
    pub group_id: i64,
    pub tag_ids: Vec<i64>,
    pub tls: Option<PlanTls>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanGroup {
    pub id: i64,
    pub name: String,
    pub description: String,
    pub tag_ids: Vec<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanApiKey {
    pub user_id: i64,
    pub description: String,
    pub prefix: String,
    pub digest: String,
    pub created_at: i64,
    pub last_used: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanStack {
    pub id: i64,
    pub name: String,
    /// Compatible codes: 1 swarm, 2 compose, 3 kubernetes.
    pub stack_type: i64,
    pub environment_id: i64,
    pub entry_point: String,
    pub env: Vec<(String, String)>,
    pub namespace: Option<String>,
    pub swarm_id: Option<String>,
    /// Source directory with the stack files (absolute, under the source data dir).
    pub project_path: String,
    /// Entry file content, when the source is an API snapshot (no file tree).
    pub content: Option<String>,
    pub created_by: String,
    pub created_at: i64,
}

/// One LDAP search: base DN, filter and attribute (username attribute for users,
/// membership attribute for groups).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlanLdapSearch {
    pub base_dn: String,
    pub filter: String,
    pub attribute: String,
}

/// LDAP authentication settings of the source.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct PlanLdap {
    /// LDAP was the active authentication method.
    pub enabled: bool,
    /// Server URLs as recorded (`host:port` or with a scheme).
    pub urls: Vec<String>,
    /// `TLSConfig.TLS`: plain `host:port` URLs mean `ldaps://`.
    pub tls: bool,
    pub start_tls: bool,
    pub tls_skip_verify: bool,
    /// CA certificate file recorded by the source (under its `/data`), if any.
    pub ca_path: Option<String>,
    pub anonymous_mode: bool,
    pub reader_dn: String,
    /// Clear-text reader password (`None` when absent).
    pub password: Option<String>,
    pub user_search: Vec<PlanLdapSearch>,
    pub group_search: Vec<PlanLdapSearch>,
    pub auto_create_users: bool,
}

impl std::fmt::Debug for PlanLdap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlanLdap")
            .field("enabled", &self.enabled)
            .field("urls", &self.urls)
            .field("reader_dn", &self.reader_dn)
            .field("password", &self.password.as_ref().map(|_| "***"))
            .finish_non_exhaustive()
    }
}

/// Users, teams and namespaces granted a registry on one environment.
pub type Grant = (Vec<i64>, Vec<i64>, Vec<String>);

#[derive(Clone, PartialEq, Eq)]
pub struct PlanRegistry {
    pub id: i64,
    pub name: String,
    pub kind: i64,
    pub url: String,
    pub base_url: String,
    pub username: String,
    /// Clear-text password (`None`: anonymous).
    pub password: Option<String>,
    /// Environment id → (users, teams, namespaces) granted the registry there. In the
    /// source, environments without an entry are administrators-only.
    pub accesses: std::collections::BTreeMap<i64, Grant>,
}

impl std::fmt::Debug for PlanRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlanRegistry").field("id", &self.id).field("name", &self.name).field("url", &self.url).finish()
    }
}

/// Everything to import, plus warnings for the report.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    pub schema_version: String,
    pub instance_id: Option<String>,
    pub users: Vec<PlanUser>,
    pub teams: Vec<(i64, String)>,
    /// `(team, user, leader)`.
    pub memberships: Vec<(i64, i64, bool)>,
    pub tags: Vec<(i64, String)>,
    pub groups: Vec<PlanGroup>,
    pub environments: Vec<PlanEnvironment>,
    pub bindings: Vec<RoleBinding>,
    pub api_keys: Vec<PlanApiKey>,
    pub stacks: Vec<PlanStack>,
    pub registries: Vec<PlanRegistry>,
    /// Resource ownership (ADR 0007), ids kept.
    pub resource_controls: Vec<crane_core::ownership::ResourceControl>,
    /// LDAP settings, when the source has a server configured.
    pub ldap: Option<PlanLdap>,
    pub warnings: Vec<String>,
}

/// Reader over the source database.
#[derive(Debug)]
pub struct Source {
    db: Bolt,
    decryptor: Option<Decryptor>,
}

fn parse_version(v: &str) -> Option<(u32, u32)> {
    let mut it = v.split('.');
    Some((it.next()?.parse().ok()?, it.next()?.parse().ok()?))
}

fn kind_of(t: i64) -> Option<EnvironmentKind> {
    Some(match t {
        1 => EnvironmentKind::Docker,
        2 => EnvironmentKind::DockerAgent,
        4 => EnvironmentKind::DockerEdgeAgent,
        5 => EnvironmentKind::KubernetesLocal,
        6 => EnvironmentKind::KubernetesAgent,
        7 => EnvironmentKind::KubernetesEdgeAgent,
        _ => return None,
    })
}

/// CE policies carry `RoleId: 0` (no role model): treat as standard user.
fn role_of(id: i64) -> Option<BuiltinRole> {
    if id == 0 { Some(BuiltinRole::StandardUser) } else { BuiltinRole::from_id(id) }
}

/// Where plan records come from: a database file, or an API snapshot.
trait Records {
    fn records<T: DeserializeOwned>(&self, bucket: &str) -> Result<Vec<T>, ImportError>;
    fn stack_file(&self, _id: i64) -> Option<String> {
        None
    }
    fn is_api(&self) -> bool {
        false
    }
}

impl Records for Source {
    fn records<T: DeserializeOwned>(&self, bucket: &str) -> Result<Vec<T>, ImportError> {
        Source::records(self, bucket)
    }
}

/// Records read through the compatible HTTP API of a running instance. Secrets are
/// not served by that API: passwords, API keys, TLS files and registry passwords are
/// missing, and the plan says so in its warnings.
#[derive(Debug, Clone, Default)]
pub struct ApiSnapshot {
    /// Product version reported by `/api/status`.
    pub version: String,
    pub instance_id: Option<String>,
    /// Records by bucket name (`users`, `teams`, `team_membership`, `tags`,
    /// `endpoint_groups`, `endpoints`, `registries`, `stacks`).
    pub buckets: BTreeMap<String, Vec<serde_json::Value>>,
    /// Entry file of each stack, by stack id.
    pub stack_files: BTreeMap<i64, String>,
}

/// The API paths whose responses fill [`ApiSnapshot::buckets`].
pub const API_BUCKETS: [(&str, &str); 8] = [
    ("users", "/api/users"),
    ("teams", "/api/teams"),
    ("team_membership", "/api/team_memberships"),
    ("tags", "/api/tags"),
    ("endpoint_groups", "/api/endpoint_groups"),
    ("endpoints", "/api/endpoints"),
    ("registries", "/api/registries"),
    ("stacks", "/api/stacks"),
];

impl Records for ApiSnapshot {
    fn records<T: DeserializeOwned>(&self, bucket: &str) -> Result<Vec<T>, ImportError> {
        let Some(items) = self.buckets.get(bucket) else { return Ok(vec![]) };
        items
            .iter()
            .enumerate()
            .map(|(i, v)| {
                serde_json::from_value(v.clone()).map_err(|e| ImportError::Record {
                    bucket: bucket.into(),
                    key: i.to_string(),
                    message: e.to_string(),
                })
            })
            .collect()
    }
    fn stack_file(&self, id: i64) -> Option<String> {
        self.stack_files.get(&id).cloned()
    }
    fn is_api(&self) -> bool {
        true
    }
}

impl ApiSnapshot {
    /// Builds the plan. The version is the product version (the API does not expose
    /// the schema version); only 2.x is accepted.
    pub fn plan(&self) -> Result<Plan, ImportError> {
        if parse_version(&self.version).is_none_or(|v| v.0 != 2) {
            return Err(ImportError::Version(self.version.clone()));
        }
        let mut p =
            Plan { schema_version: self.version.clone(), instance_id: self.instance_id.clone(), ..Plan::default() };
        p.warnings.push(
            "imported through the API: user passwords, API keys, TLS files and registry passwords are not \
             available that way; users must get new passwords (or sign in with SSO)"
                .into(),
        );
        build(self, &mut p)?;
        Ok(p)
    }
}

impl Source {
    /// `key_file` holds the raw bytes of the secret file for `portainer.edb`.
    pub fn open(data: Vec<u8>, key_file: Option<&[u8]>) -> Result<Self, ImportError> {
        Ok(Self { db: Bolt::open(data)?, decryptor: key_file.map(Decryptor::from_key_file) })
    }

    fn value(&self, raw: Vec<u8>) -> Result<Vec<u8>, ImportError> {
        match &self.decryptor {
            Some(d) => d.decrypt(&raw),
            None => Ok(raw),
        }
    }

    /// Records of a bucket (missing buckets are empty).
    fn records<T: DeserializeOwned>(&self, bucket: &str) -> Result<Vec<T>, ImportError> {
        let entries = match self.db.entries(&[bucket]) {
            Ok(e) => e,
            Err(BoltError::NoBucket(_)) => return Ok(vec![]),
            Err(e) => return Err(e.into()),
        };
        let mut out = Vec::new();
        for (k, v) in entries {
            let Entry::Value(raw) = v else { continue };
            let plain = self.value(raw)?;
            let rec = serde_json::from_slice(&plain).map_err(|e| {
                if self.decryptor.is_none() && serde_json::from_slice::<serde_json::Value>(&plain).is_err() {
                    return ImportError::KeyRequired;
                }
                ImportError::Record {
                    bucket: bucket.into(),
                    key: k.iter().map(|b| format!("{b:02x}")).collect(),
                    message: e.to_string(),
                }
            })?;
            out.push(rec);
        }
        Ok(out)
    }

    pub fn plan(&self) -> Result<Plan, ImportError> {
        let mut p = Plan::default();
        let version: VersionRec = match self.db.get(&["version"], b"VERSION")? {
            Some(raw) => {
                let plain = self.value(raw)?;
                serde_json::from_slice(&plain).map_err(|_| {
                    if self.decryptor.is_none() { ImportError::KeyRequired } else { ImportError::Decrypt }
                })?
            }
            None => return Err(ImportError::Version("unknown (no VERSION record)".into())),
        };
        let v = parse_version(&version.schema_version)
            .ok_or_else(|| ImportError::Version(version.schema_version.clone()))?;
        if v.0 != 2 || v > MAX_VERSION {
            return Err(ImportError::Version(version.schema_version));
        }
        if v < MIN_VERSION {
            p.warnings.push(format!(
                "schema {} is older than {}: imported on a best-effort basis",
                version.schema_version,
                fmt_ver(MIN_VERSION)
            ));
        }
        p.schema_version = version.schema_version;
        p.instance_id = version.instance_id;

        build(self, &mut p)?;
        Ok(p)
    }
}

/// LDAP settings from the source's settings record. OAuth (method 3) is configured with
/// server flags here, so only a warning is recorded for it.
fn ldap_plan(s: SettingsRec, p: &mut Plan) {
    if s.authentication_method == 3 {
        p.warnings.push(
            "the source used OAuth sign-in: configure single sign-on with the --github-*, --google-* or --oidc-* \
             flags; users are kept"
                .into(),
        );
    }
    let Some(l) = s.ldap_settings else { return };
    let mut urls: Vec<String> = l.urls.unwrap_or_default().into_iter().filter(|u| !u.trim().is_empty()).collect();
    if urls.is_empty() && !l.url.trim().is_empty() {
        urls.push(l.url);
    }
    if urls.is_empty() {
        return;
    }
    let search = |b: String, f: String, a: String| PlanLdapSearch { base_dn: b, filter: f, attribute: a };
    p.ldap = Some(PlanLdap {
        enabled: s.authentication_method == 2,
        urls,
        tls: l.tls_config.tls,
        start_tls: l.start_tls,
        tls_skip_verify: l.tls_config.skip_verify,
        ca_path: (!l.tls_config.ca_path.is_empty()).then_some(l.tls_config.ca_path),
        anonymous_mode: l.anonymous_mode,
        reader_dn: l.reader_dn,
        password: (!l.password.is_empty()).then_some(l.password),
        user_search: l
            .search_settings
            .unwrap_or_default()
            .into_iter()
            .filter(|x| !x.base_dn.is_empty())
            .map(|x| search(x.base_dn, x.filter, x.user_name_attribute))
            .collect(),
        group_search: l
            .group_search_settings
            .unwrap_or_default()
            .into_iter()
            .filter(|x| !x.group_base_dn.is_empty())
            .map(|x| search(x.group_base_dn, x.group_filter, x.group_attribute))
            .collect(),
        auto_create_users: l.auto_create_users,
    });
}

fn build<R: Records>(records: &R, p: &mut Plan) -> Result<(), ImportError> {
    let api = records.is_api();
    {
        for u in records.records::<UserRec>("users")? {
            let hash = (!u.password.is_empty()).then_some(u.password);
            p.users.push(PlanUser { id: u.id, username: u.username, password_hash: hash, admin: u.role == 1 });
        }
        for t in records.records::<TeamRec>("teams")? {
            p.teams.push((t.id, t.name));
        }
        for m in records.records::<MembershipRec>("team_membership")? {
            p.memberships.push((m.team_id, m.user_id, m.role == 1));
        }
        for t in records.records::<TagRec>("tags")? {
            p.tags.push((t.id, t.name));
        }
        let mut policy = |subject_kind: &str, id: &str, pol: &Policy, scope: Scope, warnings: &mut Vec<String>| {
            let Ok(sid) = id.parse::<i64>() else { return };
            let Some(role) = role_of(pol.role_id) else {
                warnings.push(format!("unknown role {} for {subject_kind} {sid}: skipped", pol.role_id));
                return;
            };
            let subject = if subject_kind == "user" { Subject::User(sid) } else { Subject::Team(sid) };
            p.bindings.push(RoleBinding { subject, scope, role });
        };
        for g in records.records::<GroupRec>("endpoint_groups")? {
            for (id, pol) in &g.user_access_policies {
                policy("user", id, pol, Scope::EnvironmentGroup(g.id), &mut p.warnings);
            }
            for (id, pol) in &g.team_access_policies {
                policy("team", id, pol, Scope::EnvironmentGroup(g.id), &mut p.warnings);
            }
            p.groups.push(PlanGroup { id: g.id, name: g.name, description: g.description, tag_ids: g.tag_ids });
        }
        for e in records.records::<EndpointRec>("endpoints")? {
            let Some(kind) = kind_of(e.kind) else {
                p.warnings
                    .push(format!("environment {} ({}): type {} is not supported, skipped", e.id, e.name, e.kind));
                continue;
            };
            if matches!(kind, EnvironmentKind::DockerEdgeAgent | EnvironmentKind::KubernetesEdgeAgent) {
                p.warnings.push(format!(
                    "environment {} ({}): Edge environments are imported but stay offline until Edge support lands",
                    e.id, e.name
                ));
            }
            for (id, pol) in &e.user_access_policies {
                policy("user", id, pol, Scope::Environment(e.id), &mut p.warnings);
            }
            for (id, pol) in &e.team_access_policies {
                policy("team", id, pol, Scope::Environment(e.id), &mut p.warnings);
            }
            if api && e.tls.tls && !e.tls.skip_verify {
                p.warnings.push(format!(
                    "environment {} ({}): TLS files are not available through the API; upload them again",
                    e.id, e.name
                ));
            }
            let tls = e.tls.tls.then(|| PlanTls {
                skip_verify: e.tls.skip_verify,
                ca_path: e.tls.ca.filter(|s| !s.is_empty() && !api),
                cert_path: e.tls.cert.filter(|s| !s.is_empty() && !api),
                key_path: e.tls.key.filter(|s| !s.is_empty() && !api),
            });
            let url =
                if kind == EnvironmentKind::KubernetesLocal { "https://kubernetes.default.svc".into() } else { e.url };
            p.environments.push(PlanEnvironment {
                id: e.id,
                name: e.name,
                kind,
                url,
                public_url: (!e.public_url.is_empty()).then_some(e.public_url),
                group_id: e.group_id,
                tag_ids: e.tag_ids,
                tls,
            });
        }
        for k in records.records::<ApiKeyRec>("api_key")? {
            p.api_keys.push(PlanApiKey {
                user_id: k.user_id,
                description: k.description,
                prefix: k.prefix,
                digest: k.digest,
                created_at: k.date_created,
                last_used: (k.last_used > 0).then_some(k.last_used),
            });
        }
        for r in records.records::<RegistryRec>("registries")? {
            if r.kind == 7 {
                p.warnings.push(format!(
                    "registry {} ({}): ECR token exchange is not supported yet; check it after import",
                    r.id, r.name
                ));
            }
            if api && r.authentication {
                p.warnings.push(format!(
                    "registry {} ({}): its password is not available through the API; set it again",
                    r.id, r.name
                ));
            }
            p.registries.push(PlanRegistry {
                id: r.id,
                name: r.name,
                kind: r.kind,
                url: r.url,
                base_url: r.base_url,
                username: if r.authentication { r.username } else { String::new() },
                password: (r.authentication && !r.password.is_empty()).then_some(r.password),
                accesses: r
                    .registry_accesses
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|(env, a)| {
                        let ids = |m: Option<std::collections::BTreeMap<String, serde_json::Value>>| {
                            m.unwrap_or_default().keys().filter_map(|k| k.parse().ok()).collect::<Vec<i64>>()
                        };
                        Some((
                            env.parse().ok()?,
                            (
                                ids(a.user_access_policies),
                                ids(a.team_access_policies),
                                a.namespaces.unwrap_or_default(),
                            ),
                        ))
                    })
                    .collect(),
            });
        }
        let mut controls: Vec<ControlRec> = records.records("resource_control")?;
        for s in records.records::<StackRec>("stacks")? {
            controls.extend(s.resource_control.clone());
            if s.git_config.as_ref().is_some_and(|g| !g.is_null()) {
                p.warnings
                    .push(format!("stack {} ({}): Git settings are not imported yet; the files are", s.id, s.name));
            }
            let default_entry = if s.kind == 3 { "k8s-deployment.yml" } else { "docker-compose.yml" };
            p.stacks.push(PlanStack {
                id: s.id,
                name: s.name,
                stack_type: s.kind,
                environment_id: s.endpoint_id,
                entry_point: if s.entry_point.is_empty() { default_entry.into() } else { s.entry_point },
                env: s.env.into_iter().map(|e| (e.name, e.value)).collect(),
                namespace: (!s.namespace.is_empty()).then_some(s.namespace),
                swarm_id: (!s.swarm_id.is_empty()).then_some(s.swarm_id),
                content: records.stack_file(s.id),
                project_path: s.project_path,
                created_by: s.created_by,
                created_at: s.creation_date,
            });
        }
        for c in controls {
            if !(1..=7).contains(&c.kind) || c.resource_id.is_empty() {
                p.warnings.push(format!("resource control of type {} ({}) is not imported", c.kind, c.resource_id));
                continue;
            }
            if p.resource_controls.iter().any(|r| r.resource_type == c.kind && r.resource_id == c.resource_id) {
                continue;
            }
            p.resource_controls.push(crane_core::ownership::ResourceControl {
                id: 0,
                resource_type: c.kind,
                resource_id: c.resource_id,
                public: c.public,
                administrators_only: c.administrators_only,
                users: c.user_accesses.unwrap_or_default().into_iter().map(|u| u.user_id).collect(),
                teams: c.team_accesses.unwrap_or_default().into_iter().map(|t| t.team_id).collect(),
                sub_resource_ids: c.sub_resource_ids.unwrap_or_default(),
            });
        }
    }
    if let Some(settings) = records.records::<SettingsRec>("settings")?.into_iter().next() {
        ldap_plan(settings, p);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(parse_version("2.45.0"), Some((2, 45)));
        assert_eq!(parse_version("2.19"), Some((2, 19)));
        assert_eq!(parse_version("x"), None);
    }

    #[test]
    fn roles_and_kinds() {
        assert_eq!(role_of(0), Some(BuiltinRole::StandardUser));
        assert_eq!(role_of(1), Some(BuiltinRole::EnvironmentAdministrator));
        assert_eq!(role_of(9), None);
        assert_eq!(kind_of(3), None);
        assert_eq!(kind_of(5), Some(EnvironmentKind::KubernetesLocal));
    }

    #[test]
    fn api_snapshot_plans_without_secrets() {
        use serde_json::json;
        let mut s = ApiSnapshot { version: "2.27.9".into(), instance_id: Some("i".into()), ..Default::default() };
        s.buckets.insert(
            "users".into(),
            vec![json!({"Id": 1, "Username": "admin", "Role": 1}), json!({"Id": 2, "Username": "dev", "Role": 2})],
        );
        s.buckets.insert(
            "endpoints".into(),
            vec![json!({"Id": 3, "Name": "tls", "Type": 1, "URL": "tcp://h:2376", "GroupId": 1,
                        "TLSConfig": {"TLS": true, "TLSCACert": "/data/tls/3/ca.pem"},
                        "UserAccessPolicies": {"2": {"RoleId": 0}}})],
        );
        s.buckets.insert(
            "registries".into(),
            vec![json!({"Id": 1, "Name": "r", "Type": 3, "URL": "r.example", "Authentication": true, "Username": "u"})],
        );
        s.buckets.insert(
            "stacks".into(),
            vec![json!({"Id": 4, "Name": "web", "Type": 2, "EndpointId": 3, "EntryPoint": "docker-compose.yml"})],
        );
        s.stack_files.insert(4, "services: {}".into());
        let p = s.plan().unwrap();
        assert!(p.users.iter().all(|u| u.password_hash.is_none()));
        assert_eq!(p.environments[0].tls.as_ref().unwrap().ca_path, None);
        assert_eq!(p.bindings.len(), 1);
        assert_eq!(p.registries[0].password, None);
        assert_eq!(p.stacks[0].content.as_deref(), Some("services: {}"));
        assert_eq!(p.warnings.len(), 3, "{:?}", p.warnings);
        assert!(ApiSnapshot { version: "1.24.0".into(), ..Default::default() }.plan().is_err());
    }

    #[test]
    fn decrypts_values_and_keeps_false() {
        let d = Decryptor::from_key_file(b"secret\n");
        assert_eq!(d.decrypt(b"false").unwrap(), b"false");
        assert!(d.decrypt(&[0u8; 40]).is_err());
    }
}
