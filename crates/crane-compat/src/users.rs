//! Users, authentication and API key payloads.

use serde::{Deserialize, Serialize};

/// `POST /api/auth` body (parse with [`crate::input::parse`]).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct AuthenticatePayload {
    pub username: String,
    pub password: String,
}

/// `POST /api/auth` response. Lowercase `jwt` is the reference casing.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AuthenticateResponse {
    pub jwt: String,
}

/// `POST /api/users/admin/init` and `POST /api/users` body.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct UserCreatePayload {
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub role: Option<i64>,
}

/// `PUT /api/users/{id}` body. `Password` is the current password, required when a
/// user changes their own password.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct UserUpdatePayload {
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub newpassword: Option<String>,
    #[serde(default)]
    pub role: Option<i64>,
}

/// `PUT /api/users/{id}/passwd` body.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct UserPasswordPayload {
    #[serde(default)]
    pub password: String,
    pub newpassword: String,
}

/// User read model.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct User {
    pub id: i64,
    pub username: String,
    pub role: i64,
}

/// API key read model (camelCase in the reference API).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ApiKey {
    pub id: i64,
    pub user_id: i64,
    pub description: String,
    pub prefix: String,
    pub date_created: i64,
    pub last_used: i64,
    pub digest: String,
}

/// `POST /api/users/{id}/tokens` body.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct ApiKeyCreatePayload {
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub password: String,
}

/// `POST /api/users/{id}/tokens` response.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ApiKeyCreated {
    #[serde(rename = "rawAPIKey")]
    pub raw_api_key: String,
    pub api_key: ApiKey,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn api_key_created_shape() {
        let c = ApiKeyCreated {
            raw_api_key: "ccr_x".into(),
            api_key: ApiKey {
                id: 1,
                user_id: 2,
                description: "ci".into(),
                prefix: "ccr_x".into(),
                date_created: 10,
                last_used: 0,
                digest: "d".into(),
            },
        };
        let v = serde_json::to_value(&c).unwrap();
        assert_eq!(v["rawAPIKey"], "ccr_x");
        assert_eq!(v["apiKey"]["userId"], 2);
        assert_eq!(v["apiKey"]["dateCreated"], 10);
    }

    #[test]
    fn user_shape() {
        let u = User { id: 1, username: "admin".into(), role: 1 };
        assert_eq!(serde_json::to_value(&u).unwrap(), json!({"Id": 1, "Username": "admin", "Role": 1}));
    }

    #[test]
    fn auth_payload_any_case() {
        let p: AuthenticatePayload = crate::input::parse(br#"{"Username":"a","Password":"b"}"#).unwrap();
        assert_eq!((p.username.as_str(), p.password.as_str()), ("a", "b"));
    }
}
