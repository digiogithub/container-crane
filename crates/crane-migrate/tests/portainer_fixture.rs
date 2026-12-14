//! Import plan from a generated reference-shaped store (`scripts/fixtures/gen-portainer`),
//! in clear and encrypted form.

use crane_core::model::EnvironmentKind;
use crane_core::rbac::{BuiltinRole, Scope, Subject};
use crane_migrate::portainer::{ImportError, Plan, Source};

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/portainer").join(name)).unwrap()
}

fn check(p: &Plan) {
    assert_eq!(p.schema_version, "2.45.0");
    assert_eq!(p.instance_id.as_deref(), Some("11111111-2222-3333-4444-555555555555"));
    let users: Vec<(i64, &str, bool, bool)> =
        p.users.iter().map(|u| (u.id, u.username.as_str(), u.admin, u.password_hash.is_some())).collect();
    assert_eq!(users, [(1, "admin", true, true), (2, "alice", false, true), (3, "sso-bob", false, false)]);
    assert!(p.users[0].password_hash.as_deref().unwrap().starts_with("$2"));
    assert_eq!(p.teams, [(1, "ops".to_owned())]);
    assert_eq!(p.memberships, [(1, 2, true), (1, 3, false)]);
    assert_eq!(p.tags, [(1, "prod".to_owned())]);
    assert_eq!(p.groups.iter().map(|g| (g.id, g.tag_ids.clone())).collect::<Vec<_>>(), [(1, vec![]), (2, vec![1])]);

    // ACI (type 3) is skipped with a warning; Kubernetes local keeps the in-cluster URL.
    let envs: Vec<(i64, EnvironmentKind)> = p.environments.iter().map(|e| (e.id, e.kind)).collect();
    assert_eq!(
        envs,
        [
            (1, EnvironmentKind::Docker),
            (2, EnvironmentKind::DockerAgent),
            (3, EnvironmentKind::Docker),
            (5, EnvironmentKind::KubernetesLocal)
        ]
    );
    assert!(p.warnings.iter().any(|w| w.contains("aci")));
    let remote = &p.environments[2];
    assert_eq!(remote.public_url.as_deref(), Some("10.0.0.5"));
    let tls = remote.tls.as_ref().unwrap();
    assert_eq!(tls.ca_path.as_deref(), Some("/data/tls/3/ca.pem"));
    assert!(p.environments[0].tls.is_none());

    assert!(p.bindings.iter().any(|b| b.subject == Subject::User(2)
        && b.scope == Scope::Environment(1)
        && b.role == BuiltinRole::StandardUser));
    assert!(p.bindings.iter().any(|b| b.subject == Subject::Team(1) && b.scope == Scope::EnvironmentGroup(2)));

    assert_eq!(p.api_keys.len(), 1);
    assert_eq!((p.api_keys[0].user_id, p.api_keys[0].prefix.as_str(), p.api_keys[0].last_used), (2, "ptr_abc", None));

    let stacks: Vec<(i64, i64, &str, Option<&str>)> =
        p.stacks.iter().map(|s| (s.id, s.stack_type, s.entry_point.as_str(), s.namespace.as_deref())).collect();
    assert_eq!(stacks, [(1, 2, "docker-compose.yml", None), (2, 3, "k8s-deployment.yml", Some("apps"))]);
    // Ownership: the stack's and a container's controls; custom templates are not ours yet.
    let rc: Vec<_> = p
        .resource_controls
        .iter()
        .map(|r| (r.resource_type, r.resource_id.as_str(), r.users.clone(), r.teams.clone()))
        .collect();
    assert_eq!(rc, [(6, "1_web", vec![2], vec![]), (1, "c0ffee", vec![], vec![1])]);
    assert!(p.warnings.iter().any(|w| w.contains("type 8")));
    assert_eq!(p.registries.len(), 1);
    assert_eq!(
        (p.registries[0].url.as_str(), p.registries[0].password.as_deref()),
        ("registry.internal:5000", Some("fixture-registry-pass"))
    );
    assert_eq!(p.stacks[0].env, [("TAG".to_owned(), "1.2".to_owned())]);
    let ldap = p.ldap.as_ref().expect("LDAP settings");
    assert!(ldap.enabled && ldap.start_tls && ldap.auto_create_users);
    assert_eq!(ldap.urls, ["ldap.internal:389"]);
    assert_eq!(ldap.password.as_deref(), Some("fixture-ldap-pass"));
    assert_eq!(ldap.ca_path.as_deref(), Some("/data/tls/ldap_ca.pem"));
    assert_eq!((ldap.user_search[0].attribute.as_str(), ldap.group_search[0].attribute.as_str()), ("uid", "member"));
    assert!(!format!("{ldap:?}").contains("fixture-ldap-pass"), "password not in Debug");
}

#[test]
fn plan_from_clear_database() {
    check(&Source::open(fixture("portainer.db"), None).unwrap().plan().unwrap());
}

#[test]
fn plan_from_encrypted_database() {
    let key = fixture("secret.key");
    check(&Source::open(fixture("portainer.edb"), Some(&key)).unwrap().plan().unwrap());
    // Without the key, or with the wrong one, the import refuses clearly.
    let no_key = Source::open(fixture("portainer.edb"), None).unwrap().plan();
    assert!(matches!(no_key, Err(ImportError::KeyRequired)), "{no_key:?}");
    let wrong = Source::open(fixture("portainer.edb"), Some(b"other")).unwrap().plan();
    assert!(matches!(wrong, Err(ImportError::Decrypt)), "{wrong:?}");
}
