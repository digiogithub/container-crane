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
}
