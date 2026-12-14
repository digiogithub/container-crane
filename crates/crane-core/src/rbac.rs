//! Authorization: built-in roles, scoped role bindings and the pure `authorize` function.
//!
//! See ADR 0007. Effective permissions in an environment are the union of the
//! permissions of every binding that applies to the user (directly or through a team),
//! where an environment-scoped binding of a subject replaces that same subject's
//! group-scoped binding.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::model::{EnvironmentGroupId, EnvironmentId, GlobalRole, TeamId, UserId};

/// A permission string such as `docker.container.exec`. The set is stable from v1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Permission {
    EnvironmentRead,
    EnvironmentManage,
    ResourceRead,
    SecretRead,
    Logs,
    Exec,
    Operate,
    Create,
    Delete,
    StackDeploy,
    RegistryUse,
    KubernetesNamespaceManage,
}

impl Permission {
    pub const ALL: [Permission; 12] = [
        Permission::EnvironmentRead,
        Permission::EnvironmentManage,
        Permission::ResourceRead,
        Permission::SecretRead,
        Permission::Logs,
        Permission::Exec,
        Permission::Operate,
        Permission::Create,
        Permission::Delete,
        Permission::StackDeploy,
        Permission::RegistryUse,
        Permission::KubernetesNamespaceManage,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Permission::EnvironmentRead => "environment.read",
            Permission::EnvironmentManage => "environment.manage",
            Permission::ResourceRead => "resource.read",
            Permission::SecretRead => "secret.read",
            Permission::Logs => "resource.logs",
            Permission::Exec => "resource.exec",
            Permission::Operate => "resource.operate",
            Permission::Create => "resource.create",
            Permission::Delete => "resource.delete",
            Permission::StackDeploy => "stack.deploy",
            Permission::RegistryUse => "registry.use",
            Permission::KubernetesNamespaceManage => "k8s.namespace.manage",
        }
    }
}

/// Built-in roles. Numeric ids are intended to match the reference product's
/// business-edition `RoleId` values (to be verified against its API docs) so compatible
/// payloads map directly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BuiltinRole {
    EnvironmentAdministrator,
    Helpdesk,
    StandardUser,
    ReadOnlyUser,
    Operator,
}

impl BuiltinRole {
    pub fn id(self) -> i64 {
        match self {
            BuiltinRole::EnvironmentAdministrator => 1,
            BuiltinRole::Helpdesk => 2,
            BuiltinRole::StandardUser => 3,
            BuiltinRole::ReadOnlyUser => 4,
            BuiltinRole::Operator => 5,
        }
    }

    pub fn from_id(id: i64) -> Option<Self> {
        [
            BuiltinRole::EnvironmentAdministrator,
            BuiltinRole::Helpdesk,
            BuiltinRole::StandardUser,
            BuiltinRole::ReadOnlyUser,
            BuiltinRole::Operator,
        ]
        .into_iter()
        .find(|r| r.id() == id)
    }

    pub const ALL: [BuiltinRole; 5] = [
        BuiltinRole::EnvironmentAdministrator,
        BuiltinRole::Operator,
        BuiltinRole::Helpdesk,
        BuiltinRole::StandardUser,
        BuiltinRole::ReadOnlyUser,
    ];

    pub fn name(self) -> &'static str {
        match self {
            BuiltinRole::EnvironmentAdministrator => "Environment administrator",
            BuiltinRole::Helpdesk => "Helpdesk",
            BuiltinRole::StandardUser => "Standard user",
            BuiltinRole::ReadOnlyUser => "Read-only user",
            BuiltinRole::Operator => "Operator",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            BuiltinRole::EnvironmentAdministrator => "Full control of the environment and its resources",
            BuiltinRole::Helpdesk => "Read-only access to resources, including secrets and logs",
            BuiltinRole::StandardUser => "Manages the resources they own or that are shared with them",
            BuiltinRole::ReadOnlyUser => "Read-only access to resources they own or that are shared with them",
            BuiltinRole::Operator => {
                "Operates existing resources (start, stop, exec, logs) without creating or deleting"
            }
        }
    }

    /// Order of precedence when a user holds several roles (1 = strongest).
    pub fn priority(self) -> i64 {
        Self::ALL.iter().position(|r| *r == self).map(|i| i as i64 + 1).unwrap_or(99)
    }

    /// Whether resource ownership restricts what a holder of this role sees.
    pub fn ownership_applies(self) -> bool {
        matches!(self, BuiltinRole::StandardUser)
    }

    /// Roles limited to the Kubernetes namespaces they were granted (plus `default`);
    /// the others act on the whole environment.
    pub fn namespace_scoped(self) -> bool {
        matches!(self, BuiltinRole::StandardUser | BuiltinRole::ReadOnlyUser)
    }

    pub fn permissions(self) -> BTreeSet<Permission> {
        use Permission::*;
        let p: &[Permission] = match self {
            BuiltinRole::EnvironmentAdministrator => &Permission::ALL,
            BuiltinRole::Operator => &[EnvironmentRead, ResourceRead, Logs, Exec, Operate, RegistryUse],
            BuiltinRole::Helpdesk => &[EnvironmentRead, ResourceRead, SecretRead, Logs],
            BuiltinRole::StandardUser => &[
                EnvironmentRead,
                ResourceRead,
                SecretRead,
                Logs,
                Exec,
                Operate,
                Create,
                Delete,
                StackDeploy,
                RegistryUse,
            ],
            BuiltinRole::ReadOnlyUser => &[EnvironmentRead, ResourceRead, Logs],
        };
        p.iter().copied().collect()
    }
}

/// Who a binding applies to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "id")]
pub enum Subject {
    User(UserId),
    Team(TeamId),
}

/// Where a binding applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "id")]
pub enum Scope {
    Environment(EnvironmentId),
    EnvironmentGroup(EnvironmentGroupId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RoleBinding {
    pub subject: Subject,
    pub scope: Scope,
    pub role: BuiltinRole,
}

/// The authenticated caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Principal {
    pub user_id: UserId,
    pub role: GlobalRole,
    pub teams: Vec<TeamId>,
}

impl Principal {
    pub fn is_admin(&self) -> bool {
        self.role == GlobalRole::Admin
    }

    fn matches(&self, subject: Subject) -> bool {
        match subject {
            Subject::User(id) => id == self.user_id,
            Subject::Team(id) => self.teams.contains(&id),
        }
    }
}

/// The environment being accessed, with its group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    pub environment: EnvironmentId,
    pub group: EnvironmentGroupId,
}

/// Effective access of a principal in one environment.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Access {
    pub admin: bool,
    pub permissions: BTreeSet<Permission>,
    /// True when every role granting access is subject to resource ownership.
    pub ownership_restricted: bool,
    /// True when every role granting access is limited to granted namespaces.
    pub namespace_restricted: bool,
}

impl Access {
    pub fn allows(&self, p: Permission) -> bool {
        self.admin || self.permissions.contains(&p)
    }

    pub fn has_any(&self) -> bool {
        self.admin || !self.permissions.is_empty()
    }
}

/// Computes the effective access of `principal` in `target` from `bindings`.
pub fn effective_access(principal: &Principal, target: Target, bindings: &[RoleBinding]) -> Access {
    if principal.is_admin() {
        return Access {
            admin: true,
            permissions: Permission::ALL.into_iter().collect(),
            ownership_restricted: false,
            namespace_restricted: false,
        };
    }
    let applicable: Vec<&RoleBinding> = bindings.iter().filter(|b| principal.matches(b.subject)).collect();
    let env_subjects: BTreeSet<(u8, i64)> = applicable
        .iter()
        .filter(|b| b.scope == Scope::Environment(target.environment))
        .map(|b| subject_key(b.subject))
        .collect();

    let mut access = Access::default();
    let mut any_unrestricted = false;
    let mut any_cluster_wide = false;
    let mut any = false;
    for b in applicable {
        let applies = match b.scope {
            Scope::Environment(e) => e == target.environment,
            Scope::EnvironmentGroup(g) => g == target.group && !env_subjects.contains(&subject_key(b.subject)),
        };
        if !applies {
            continue;
        }
        any = true;
        any_unrestricted |= !b.role.ownership_applies();
        any_cluster_wide |= !b.role.namespace_scoped();
        access.permissions.extend(b.role.permissions());
    }
    access.ownership_restricted = any && !any_unrestricted;
    access.namespace_restricted = any && !any_cluster_wide;
    access
}

/// The bindings that give `principal` its access in `target` (an environment binding of
/// a subject hides that subject's group binding, as in [`effective_access`]).
pub fn applying_bindings(principal: &Principal, target: Target, bindings: &[RoleBinding]) -> Vec<RoleBinding> {
    let applicable: Vec<&RoleBinding> = bindings.iter().filter(|b| principal.matches(b.subject)).collect();
    let env_subjects: BTreeSet<(u8, i64)> = applicable
        .iter()
        .filter(|b| b.scope == Scope::Environment(target.environment))
        .map(|b| subject_key(b.subject))
        .collect();
    applicable
        .into_iter()
        .filter(|b| match b.scope {
            Scope::Environment(e) => e == target.environment,
            Scope::EnvironmentGroup(g) => g == target.group && !env_subjects.contains(&subject_key(b.subject)),
        })
        .copied()
        .collect()
}

fn subject_key(s: Subject) -> (u8, i64) {
    match s {
        Subject::User(id) => (0, id),
        Subject::Team(id) => (1, id),
    }
}

/// Outcome of an authorization check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Denied {
    #[error("no access to this environment")]
    NoEnvironmentAccess,
    #[error("missing permission {0:?}")]
    MissingPermission(Permission),
}

/// Checks a single permission. Returns the computed access on success so callers can
/// apply ownership filtering.
pub fn authorize(
    principal: &Principal,
    target: Target,
    bindings: &[RoleBinding],
    permission: Permission,
) -> Result<Access, Denied> {
    let access = effective_access(principal, target, bindings);
    if !access.has_any() {
        return Err(Denied::NoEnvironmentAccess);
    }
    if !access.allows(permission) {
        return Err(Denied::MissingPermission(permission));
    }
    Ok(access)
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: Target = Target { environment: 10, group: 2 };

    fn user(id: i64, teams: &[i64]) -> Principal {
        Principal { user_id: id, role: GlobalRole::User, teams: teams.to_vec() }
    }

    fn bind(subject: Subject, scope: Scope, role: BuiltinRole) -> RoleBinding {
        RoleBinding { subject, scope, role }
    }

    #[test]
    fn applying_bindings_explain_the_access() {
        let b = [
            bind(Subject::User(5), Scope::EnvironmentGroup(2), BuiltinRole::EnvironmentAdministrator),
            bind(Subject::User(5), Scope::Environment(10), BuiltinRole::ReadOnlyUser),
            bind(Subject::Team(3), Scope::EnvironmentGroup(2), BuiltinRole::Operator),
            bind(Subject::Team(4), Scope::Environment(10), BuiltinRole::Helpdesk),
        ];
        let got = applying_bindings(&user(5, &[3]), T, &b);
        assert_eq!(got, [b[1], b[2]]);
    }

    #[test]
    fn admin_bypasses_everything() {
        let p = Principal { user_id: 1, role: GlobalRole::Admin, teams: vec![] };
        assert!(authorize(&p, T, &[], Permission::Delete).is_ok());
    }

    #[test]
    fn no_binding_means_no_access() {
        assert_eq!(authorize(&user(5, &[]), T, &[], Permission::ResourceRead), Err(Denied::NoEnvironmentAccess));
    }

    #[test]
    fn helpdesk_cannot_exec() {
        let b = [bind(Subject::User(5), Scope::Environment(10), BuiltinRole::Helpdesk)];
        assert!(authorize(&user(5, &[]), T, &b, Permission::Logs).is_ok());
        assert_eq!(authorize(&user(5, &[]), T, &b, Permission::Exec), Err(Denied::MissingPermission(Permission::Exec)));
    }

    #[test]
    fn read_only_cannot_read_secrets() {
        let b = [bind(Subject::User(5), Scope::Environment(10), BuiltinRole::ReadOnlyUser)];
        assert!(authorize(&user(5, &[]), T, &b, Permission::SecretRead).is_err());
    }

    #[test]
    fn operator_operates_but_does_not_create() {
        let b = [bind(Subject::User(5), Scope::Environment(10), BuiltinRole::Operator)];
        assert!(authorize(&user(5, &[]), T, &b, Permission::Operate).is_ok());
        assert!(authorize(&user(5, &[]), T, &b, Permission::Create).is_err());
    }

    #[test]
    fn team_binding_applies_to_members_only() {
        let b = [bind(Subject::Team(3), Scope::Environment(10), BuiltinRole::StandardUser)];
        assert!(authorize(&user(5, &[3]), T, &b, Permission::Create).is_ok());
        assert!(authorize(&user(6, &[4]), T, &b, Permission::Create).is_err());
    }

    #[test]
    fn group_binding_applies_to_environments_in_group() {
        let b = [bind(Subject::User(5), Scope::EnvironmentGroup(2), BuiltinRole::ReadOnlyUser)];
        assert!(authorize(&user(5, &[]), T, &b, Permission::ResourceRead).is_ok());
        let other = Target { environment: 11, group: 3 };
        assert!(authorize(&user(5, &[]), other, &b, Permission::ResourceRead).is_err());
    }

    #[test]
    fn environment_binding_overrides_same_subject_group_binding() {
        let b = [
            bind(Subject::User(5), Scope::EnvironmentGroup(2), BuiltinRole::EnvironmentAdministrator),
            bind(Subject::User(5), Scope::Environment(10), BuiltinRole::ReadOnlyUser),
        ];
        assert!(authorize(&user(5, &[]), T, &b, Permission::Delete).is_err());
        // Another environment in the same group still gets the group role.
        let sibling = Target { environment: 12, group: 2 };
        assert!(authorize(&user(5, &[]), sibling, &b, Permission::Delete).is_ok());
    }

    #[test]
    fn bindings_of_different_subjects_union() {
        let b = [
            bind(Subject::User(5), Scope::Environment(10), BuiltinRole::ReadOnlyUser),
            bind(Subject::Team(3), Scope::EnvironmentGroup(2), BuiltinRole::Operator),
        ];
        assert!(authorize(&user(5, &[3]), T, &b, Permission::Exec).is_ok());
    }

    #[test]
    fn ownership_restriction_only_when_all_roles_are_standard() {
        let std_only = [bind(Subject::User(5), Scope::Environment(10), BuiltinRole::StandardUser)];
        assert!(effective_access(&user(5, &[]), T, &std_only).ownership_restricted);
        let mixed = [std_only[0], bind(Subject::Team(3), Scope::Environment(10), BuiltinRole::Helpdesk)];
        assert!(!effective_access(&user(5, &[3]), T, &mixed).ownership_restricted);
        assert!(effective_access(&user(5, &[]), T, &std_only).namespace_restricted);
    }

    #[test]
    fn role_ids_round_trip() {
        for id in 1..=5 {
            assert_eq!(BuiltinRole::from_id(id).unwrap().id(), id);
        }
        assert!(BuiltinRole::from_id(9).is_none());
    }

    #[test]
    fn global_role_compat_codes() {
        assert_eq!(GlobalRole::from_compat_code(1), Some(GlobalRole::Admin));
        assert_eq!(GlobalRole::User.compat_code(), 2);
    }
}
