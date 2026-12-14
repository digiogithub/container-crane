//! SSO allow-list logic (ADR 0006). Provider flows (OAuth2/OIDC) land in CRANE-US-0010;
//! this module holds the pure decision rules they rely on.

/// Normalises an email for allow-list matching: trim + lowercase. No dot/plus folding.
pub fn normalize_email(email: &str) -> String {
    email.trim().to_lowercase()
}

/// An identity reported by a provider after a successful login.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderIdentity {
    pub provider: String,
    /// Stable subject id at the provider (`sub`, GitHub numeric id).
    pub subject: String,
    /// Verified emails only; unverified ones must be filtered out by the provider adapter.
    pub verified_emails: Vec<String>,
    /// GitHub organisations (lowercase logins), when they were requested.
    pub orgs: Vec<String>,
}

/// An explicit domain or organisation rule (ADR 0006): an email with no allow-list
/// entry that matches an enabled rule becomes a pending request an administrator must
/// approve. A rule never grants access by itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DomainRule {
    pub id: i64,
    pub provider: String,
    /// Email domain (lowercase, no `@`).
    pub domain: Option<String>,
    /// GitHub organisation login (lowercase).
    pub org: Option<String>,
    pub enabled: bool,
}

/// The first enabled rule of the identity's provider that matches, and the email it
/// matched (for an organisation rule: the first verified email).
pub fn match_rule<'a>(identity: &ProviderIdentity, rules: &'a [DomainRule]) -> Option<(&'a DomainRule, String)> {
    let emails: Vec<String> = identity.verified_emails.iter().map(|e| normalize_email(e)).collect();
    rules.iter().filter(|r| r.enabled && r.provider == identity.provider).find_map(|r| {
        if let Some(d) = &r.domain {
            let d = d.trim_start_matches('@').to_lowercase();
            emails.iter().find(|e| e.rsplit_once('@').is_some_and(|(_, dom)| dom == d)).map(|e| (r, e.clone()))
        } else if let Some(o) = &r.org {
            (identity.orgs.contains(&o.to_lowercase()) && !emails.is_empty()).then(|| (r, emails[0].clone()))
        } else {
            None
        }
    })
}

/// An allow-list entry as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AllowEntry {
    pub email_normalized: String,
    /// `None` = any provider.
    pub provider: Option<String>,
    pub user_id: i64,
    /// Subject pinned at first login.
    pub subject: Option<String>,
}

/// Decision for an SSO login attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SsoDecision {
    /// Log in as this user; `pin_subject` is set on first login.
    Allow { user_id: i64, entry_email: String, pin_subject: Option<String> },
    /// No allow-list entry matches: reject, create nothing.
    Unknown,
    /// An entry matches but its pinned subject differs (email re-assigned at provider).
    SubjectMismatch,
}

/// Matches a provider identity against the allow-list. Entries pinned to the same
/// provider win over provider-agnostic ones.
pub fn decide(identity: &ProviderIdentity, entries: &[AllowEntry]) -> SsoDecision {
    let emails: Vec<String> = identity.verified_emails.iter().map(|e| normalize_email(e)).collect();
    let mut candidates: Vec<&AllowEntry> = entries
        .iter()
        .filter(|e| emails.contains(&e.email_normalized))
        .filter(|e| e.provider.as_deref().is_none_or(|p| p == identity.provider))
        .collect();
    candidates.sort_by_key(|e| e.provider.is_none());
    let Some(entry) = candidates.first() else {
        return SsoDecision::Unknown;
    };
    match &entry.subject {
        Some(s) if *s != identity.subject => SsoDecision::SubjectMismatch,
        Some(_) => SsoDecision::Allow {
            user_id: entry.user_id,
            entry_email: entry.email_normalized.clone(),
            pin_subject: None,
        },
        None => SsoDecision::Allow {
            user_id: entry.user_id,
            entry_email: entry.email_normalized.clone(),
            pin_subject: Some(identity.subject.clone()),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(provider: &str, subject: &str, emails: &[&str]) -> ProviderIdentity {
        ProviderIdentity {
            provider: provider.into(),
            subject: subject.into(),
            verified_emails: emails.iter().map(|s| s.to_string()).collect(),
            orgs: vec![],
        }
    }

    fn entry(email: &str, provider: Option<&str>, user: i64, subject: Option<&str>) -> AllowEntry {
        AllowEntry {
            email_normalized: email.into(),
            provider: provider.map(Into::into),
            user_id: user,
            subject: subject.map(Into::into),
        }
    }

    #[test]
    fn unknown_email_is_rejected() {
        let e = [entry("ana@example.com", None, 1, None)];
        assert_eq!(decide(&id("google", "1", &["bob@example.com"]), &e), SsoDecision::Unknown);
        assert_eq!(decide(&id("google", "1", &[]), &e), SsoDecision::Unknown);
    }

    #[test]
    fn first_login_pins_subject_and_matching_is_case_insensitive() {
        let e = [entry("ana@example.com", None, 1, None)];
        assert_eq!(
            decide(&id("github", "42", &[" Ana@Example.com "]), &e),
            SsoDecision::Allow { user_id: 1, entry_email: "ana@example.com".into(), pin_subject: Some("42".into()) }
        );
    }

    #[test]
    fn pinned_subject_must_match() {
        let e = [entry("ana@example.com", None, 1, Some("42"))];
        assert_eq!(decide(&id("github", "99", &["ana@example.com"]), &e), SsoDecision::SubjectMismatch);
        assert!(matches!(
            decide(&id("github", "42", &["ana@example.com"]), &e),
            SsoDecision::Allow { pin_subject: None, .. }
        ));
    }

    #[test]
    fn provider_pinned_entries() {
        let e = [entry("ana@example.com", Some("google"), 1, None)];
        assert_eq!(decide(&id("github", "1", &["ana@example.com"]), &e), SsoDecision::Unknown);
        let e2 = [entry("ana@example.com", None, 2, None), entry("ana@example.com", Some("github"), 1, None)];
        assert!(matches!(decide(&id("github", "1", &["ana@example.com"]), &e2), SsoDecision::Allow { user_id: 1, .. }));
    }

    #[test]
    fn no_dot_or_plus_folding() {
        let e = [entry("ana@example.com", None, 1, None)];
        assert_eq!(decide(&id("google", "1", &["ana+x@example.com"]), &e), SsoDecision::Unknown);
        assert_eq!(decide(&id("google", "1", &["a.na@example.com"]), &e), SsoDecision::Unknown);
    }

    #[test]
    fn domain_and_org_rules() {
        let rule = |id, provider: &str, domain: Option<&str>, org: Option<&str>, enabled| DomainRule {
            id,
            provider: provider.into(),
            domain: domain.map(Into::into),
            org: org.map(Into::into),
            enabled,
        };
        let rules = [
            rule(1, "google", Some("example.com"), None, false),
            rule(2, "google", Some("@Example.com"), None, true),
            rule(3, "github", None, Some("Acme"), true),
        ];
        let g = id("google", "s", &["Ana@EXAMPLE.com"]);
        assert_eq!(match_rule(&g, &rules).map(|(r, e)| (r.id, e)), Some((2, "ana@example.com".into())));
        assert!(match_rule(&id("google", "s", &["ana@example.org"]), &rules).is_none());
        assert!(match_rule(&id("github", "s", &["ana@example.com"]), &rules).is_none(), "provider must match");
        let mut gh = id("github", "7", &["ana@home.net"]);
        gh.orgs = vec!["acme".into()];
        assert_eq!(match_rule(&gh, &rules).map(|(r, e)| (r.id, e)), Some((3, "ana@home.net".into())));
    }
}
