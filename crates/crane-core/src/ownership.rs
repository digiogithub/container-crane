//! Resource ownership (compatible "resource controls", ADR 0007): who may see and act
//! on one Docker resource when the caller's roles are subject to ownership (Standard
//! user). Callers with other roles, and administrators, are not filtered.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::model::{TeamId, UserId};
use crate::rbac::Principal;

/// Compatible resource control types.
pub mod kind {
    pub const CONTAINER: i64 = 1;
    pub const SERVICE: i64 = 2;
    pub const VOLUME: i64 = 3;
    pub const NETWORK: i64 = 4;
    pub const SECRET: i64 = 5;
    pub const STACK: i64 = 6;
    pub const CONFIG: i64 = 7;
    pub const CUSTOM_TEMPLATE: i64 = 8;
}

/// Access rule attached to one resource.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ResourceControl {
    pub id: i64,
    pub resource_type: i64,
    pub resource_id: String,
    pub public: bool,
    pub administrators_only: bool,
    pub users: Vec<UserId>,
    pub teams: Vec<TeamId>,
    /// Resources covered by this control (e.g. a service's containers).
    pub sub_resource_ids: Vec<String>,
}

impl ResourceControl {
    pub fn allows(&self, p: &Principal) -> bool {
        if p.is_admin() {
            return true;
        }
        if self.administrators_only {
            return false;
        }
        self.public || self.users.contains(&p.user_id) || self.teams.iter().any(|t| p.teams.contains(t))
    }
}

pub const LABEL_PUBLIC: &str = "io.portainer.accesscontrol.public";
pub const LABEL_USERS: &str = "io.portainer.accesscontrol.users";
pub const LABEL_TEAMS: &str = "io.portainer.accesscontrol.teams";

/// Access granted by labels on a resource created outside this server. Users and
/// teams are listed by name (comma-separated); `names` resolves the caller's names.
pub fn labels_allow(labels: &BTreeMap<String, String>, username: &str, team_names: &[String]) -> bool {
    if labels.contains_key(LABEL_PUBLIC) {
        return true;
    }
    let listed = |key: &str, name: &str| {
        labels.get(key).is_some_and(|v| v.split(',').any(|n| n.trim().eq_ignore_ascii_case(name)))
    };
    listed(LABEL_USERS, username) || team_names.iter().any(|t| listed(LABEL_TEAMS, t))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::GlobalRole;

    fn user(id: i64, teams: Vec<i64>) -> Principal {
        Principal { user_id: id, role: GlobalRole::User, teams }
    }

    #[test]
    fn control_rules() {
        let rc = ResourceControl { users: vec![2], teams: vec![7], ..Default::default() };
        assert!(rc.allows(&user(2, vec![])));
        assert!(rc.allows(&user(3, vec![7])));
        assert!(!rc.allows(&user(3, vec![8])));
        assert!(rc.allows(&Principal { user_id: 9, role: GlobalRole::Admin, teams: vec![] }));
        let public = ResourceControl { public: true, ..Default::default() };
        assert!(public.allows(&user(5, vec![])));
        let admins = ResourceControl { public: true, administrators_only: true, ..Default::default() };
        assert!(!admins.allows(&user(5, vec![])));
    }

    #[test]
    fn labels() {
        let mut l = BTreeMap::new();
        assert!(!labels_allow(&l, "dev", &[]));
        l.insert(LABEL_USERS.into(), "alice, Dev".into());
        assert!(labels_allow(&l, "dev", &[]));
        l.clear();
        l.insert(LABEL_TEAMS.into(), "ops".into());
        assert!(labels_allow(&l, "x", &["ops".into()]));
        l.clear();
        l.insert(LABEL_PUBLIC.into(), String::new());
        assert!(labels_allow(&l, "x", &[]));
    }
}
