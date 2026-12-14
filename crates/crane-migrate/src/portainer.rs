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
    pub created_by: String,
    pub created_at: i64,
}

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

        for u in self.records::<UserRec>("users")? {
            let hash = (!u.password.is_empty()).then_some(u.password);
            p.users.push(PlanUser { id: u.id, username: u.username, password_hash: hash, admin: u.role == 1 });
        }
        for t in self.records::<TeamRec>("teams")? {
            p.teams.push((t.id, t.name));
        }
        for m in self.records::<MembershipRec>("team_membership")? {
            p.memberships.push((m.team_id, m.user_id, m.role == 1));
        }
        for t in self.records::<TagRec>("tags")? {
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
        for g in self.records::<GroupRec>("endpoint_groups")? {
            for (id, pol) in &g.user_access_policies {
                policy("user", id, pol, Scope::EnvironmentGroup(g.id), &mut p.warnings);
            }
            for (id, pol) in &g.team_access_policies {
                policy("team", id, pol, Scope::EnvironmentGroup(g.id), &mut p.warnings);
            }
            p.groups.push(PlanGroup { id: g.id, name: g.name, description: g.description, tag_ids: g.tag_ids });
        }
        for e in self.records::<EndpointRec>("endpoints")? {
            let Some(kind) = kind_of(e.kind) else {
                p.warnings
                    .push(format!("environment {} ({}): type {} is not supported, skipped", e.id, e.name, e.kind));
                continue;
            };
            if kind == EnvironmentKind::KubernetesAgent {
                p.warnings.push(format!(
                    "environment {} ({}): Kubernetes agent environments are imported but stay offline until that connector lands",
                    e.id, e.name
                ));
            }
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
            let tls = e.tls.tls.then(|| PlanTls {
                skip_verify: e.tls.skip_verify,
                ca_path: e.tls.ca.filter(|s| !s.is_empty()),
                cert_path: e.tls.cert.filter(|s| !s.is_empty()),
                key_path: e.tls.key.filter(|s| !s.is_empty()),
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
        for k in self.records::<ApiKeyRec>("api_key")? {
            p.api_keys.push(PlanApiKey {
                user_id: k.user_id,
                description: k.description,
                prefix: k.prefix,
                digest: k.digest,
                created_at: k.date_created,
                last_used: (k.last_used > 0).then_some(k.last_used),
            });
        }
        for r in self.records::<RegistryRec>("registries")? {
            if r.kind == 7 {
                p.warnings.push(format!(
                    "registry {} ({}): ECR token exchange is not supported yet; check it after import",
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
            });
        }
        for s in self.records::<StackRec>("stacks")? {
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
                project_path: s.project_path,
                created_by: s.created_by,
                created_at: s.creation_date,
            });
        }
        Ok(p)
    }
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
    fn decrypts_values_and_keeps_false() {
        let d = Decryptor::from_key_file(b"secret\n");
        assert_eq!(d.decrypt(b"false").unwrap(), b"false");
        assert!(d.decrypt(&[0u8; 40]).is_err());
    }
}
