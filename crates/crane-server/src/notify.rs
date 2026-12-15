//! Persistent notifications (ADR 0016): [`notify`] stores an event and hands it to the
//! matching outbound channels in the background.

use std::sync::OnceLock;
use std::time::Duration;

use crane_store::{NewNotification, Notification, NotificationChannel, NotificationLevel};
use serde_json::{Value, json};

use crate::state::{AppState, now_unix};

/// Event kinds produced by the server (channels may filter on them).
pub mod kinds {
    pub const ENVIRONMENT_DOWN: &str = "environment.down";
    pub const ENVIRONMENT_UP: &str = "environment.up";
    pub const STACK_DEPLOY_FAILED: &str = "stack.deploy_failed";
    pub const STACK_AUTO_UPDATE_FAILED: &str = "stack.auto_update_failed";
    pub const BACKUP_S3_FAILED: &str = "backup.s3_failed";
    /// A project workload below its desired replicas for a while (ADR 0019).
    pub const WORKLOAD_DEGRADED: &str = "workload.degraded";
    pub const WORKLOAD_RECOVERED: &str = "workload.recovered";
    /// A job of a project cron job (or namespace) failed.
    pub const JOB_FAILED: &str = "job.failed";
    pub const TEST: &str = "test";
}

/// Channel formats.
pub const FORMATS: [&str; 4] = ["generic", "slack", "discord", "google_chat"];

/// How long one delivery may take.
const DELIVERY_TIMEOUT: Duration = Duration::from_secs(10);
/// Longest message text sent to chat formats (Discord refuses more than 2000 characters).
const CHAT_TEXT_MAX: usize = 1900;

/// Builds a notification.
pub fn new(level: NotificationLevel, kind: &str, title: impl Into<String>) -> NewNotification {
    NewNotification {
        level,
        kind: kind.to_owned(),
        title: title.into(),
        message: String::new(),
        environment_id: None,
        link: None,
        project_id: None,
        namespace: None,
    }
}

/// Stores `n` and delivers it to the enabled channels that accept it, without waiting
/// for the deliveries. Failures are logged; the producer is never blocked or failed.
pub async fn notify(state: &AppState, mut n: NewNotification) -> Option<Notification> {
    n.message = truncate(&n.message, 4000);
    match state.store().add_notification(&n).await {
        Ok(stored) => {
            let st = state.clone();
            let out = stored.clone();
            tokio::spawn(async move { dispatch(&st, &out).await });
            Some(stored)
        }
        Err(e) => {
            tracing::warn!(kind = %n.kind, error = %e, "storing a notification failed");
            None
        }
    }
}

async fn dispatch(state: &AppState, n: &Notification) {
    let channels = match state.store().notification_channels().await {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(error = %e, "listing notification channels failed");
            return;
        }
    };
    let mut targets = Vec::new();
    for c in channels {
        if c.project_id.is_none() {
            if c.accepts(n.level, &n.kind) {
                targets.push(c);
            }
        } else if c.accepts(n.level, &n.kind) && project_channel_takes(state, &c, n).await {
            targets.push(c);
        }
    }
    if targets.is_empty() {
        return;
    }
    let env_name = environment_name(state, n.environment_id).await;
    let mut set = tokio::task::JoinSet::new();
    for c in targets {
        let (st, n, env_name) = (state.clone(), n.clone(), env_name.clone());
        set.spawn(async move { deliver(&st, &c, &n, env_name.as_deref()).await });
    }
    while set.join_next().await.is_some() {}
}

/// Whether the project channel `c` carries `n`: an event of its project in a namespace
/// its creator may still reach as a leader, or an environment-wide event (no namespace)
/// of the project's environment.
async fn project_channel_takes(state: &AppState, c: &NotificationChannel, n: &Notification) -> bool {
    let Some(pid) = c.project_id else { return false };
    let Ok(project) = state.store().project(pid).await else { return false };
    let related = match (n.project_id, &n.namespace) {
        (Some(p), _) => p == pid,
        (None, None) => n.environment_id == Some(project.environment_id) && n.kind.starts_with("environment."),
        (None, Some(_)) => false,
    };
    if !related {
        return false;
    }
    let reach = match crate::api::projects::channel_reach_of(state, c.created_by, &project).await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(channel = c.id, error = %e, "checking a project channel's reach failed");
            return false;
        }
    };
    match &n.namespace {
        Some(ns) => reach.contains(ns),
        None => !reach.is_empty(),
    }
}

pub(crate) async fn environment_name(state: &AppState, id: Option<i64>) -> Option<String> {
    state.store().environment(id?).await.ok().map(|e| e.name)
}

fn client() -> Result<&'static reqwest::Client, String> {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    if let Some(c) = CLIENT.get() {
        return Ok(c);
    }
    let c = reqwest::Client::builder()
        .timeout(DELIVERY_TIMEOUT)
        .connect_timeout(DELIVERY_TIMEOUT)
        // A webhook that redirects is misconfigured; following it could leak the body.
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("container-crane/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| e.to_string())?;
    Ok(CLIENT.get_or_init(|| c))
}

/// Sends `n` to one channel and records the outcome on it. Returns the error text.
pub async fn deliver(
    state: &AppState,
    c: &NotificationChannel,
    n: &Notification,
    env_name: Option<&str>,
) -> Result<(), String> {
    let result = send(state, c, n, env_name).await;
    let error = result.as_ref().err().cloned().unwrap_or_default();
    if let Err(e) = &result {
        tracing::warn!(channel = c.id, name = %c.name, error = %e, "notification delivery failed");
    }
    if let Err(e) = state.store().set_channel_delivery(c.id, now_unix() as i64, &error).await {
        tracing::warn!(channel = c.id, error = %e, "recording the delivery status failed");
    }
    result
}

async fn send(
    state: &AppState,
    c: &NotificationChannel,
    n: &Notification,
    env_name: Option<&str>,
) -> Result<(), String> {
    let url = channel_url(state, c).await.map_err(|e| format!("reading the channel URL: {e}"))?;
    let body = payload(&c.format, n, env_name);
    // Project channels are set up by team leaders, not administrators: they may only
    // reach public addresses (no cluster, loopback or cloud metadata endpoints).
    let pinned;
    let http = if c.project_id.is_some() {
        pinned = public_client(&url).await?;
        &pinned
    } else {
        client()?
    };
    let res = http
        .post(url)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(body.to_string())
        .send()
        .await
        // The error text may contain the URL (and its token): keep only the kind.
        .map_err(|e| describe(&e))?;
    let status = res.status();
    if status.is_success() { Ok(()) } else { Err(format!("HTTP {}", status.as_u16())) }
}

/// A client for `url` pinned to its resolved addresses, refusing any that is not public.
async fn public_client(url: &str) -> Result<reqwest::Client, String> {
    let u = url::Url::parse(url).map_err(|_| "invalid URL".to_owned())?;
    let host = u.host_str().ok_or("URL without a host")?.trim_matches(['[', ']']).to_owned();
    let port = u.port_or_known_default().ok_or("URL without a port")?;
    let addrs: Vec<std::net::SocketAddr> = tokio::net::lookup_host((host.as_str(), port))
        .await
        .map_err(|_| "the host does not resolve".to_owned())?
        .collect();
    if addrs.is_empty() || addrs.iter().any(|a| !public_ip(a.ip())) {
        return Err("the host resolves to a private address".into());
    }
    let mut b = reqwest::Client::builder()
        .timeout(DELIVERY_TIMEOUT)
        .connect_timeout(DELIVERY_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .user_agent(concat!("container-crane/", env!("CARGO_PKG_VERSION")));
    if host.parse::<std::net::IpAddr>().is_err() {
        b = b.resolve_to_addrs(&host, &addrs);
    }
    b.build().map_err(|e| e.to_string())
}

/// Whether `ip` is a public unicast address.
pub fn public_ip(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            !(v.is_private()
                || v.is_loopback()
                || v.is_link_local()
                || v.is_broadcast()
                || v.is_documentation()
                || v.is_unspecified()
                || v.is_multicast()
                || o[0] == 0
                || (o[0] == 100 && (o[1] & 0xc0) == 64)
                || (o[0] == 192 && o[1] == 0 && o[2] == 0)
                || (o[0] == 198 && (o[1] & 0xfe) == 18)
                || o[0] >= 240)
        }
        IpAddr::V6(v) => {
            if let Some(v4) = v.to_ipv4_mapped() {
                return public_ip(IpAddr::V4(v4));
            }
            let s = v.segments();
            !(v.is_loopback()
                || v.is_unspecified()
                || v.is_multicast()
                || (s[0] & 0xfe00) == 0xfc00
                || (s[0] & 0xffc0) == 0xfe80
                || (s[0] == 0x2001 && s[1] == 0x0db8)
                || (s[0] == 0x64 && s[1] == 0xff9b))
        }
    }
}

fn describe(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        "timed out".into()
    } else if e.is_connect() {
        "connection failed".into()
    } else if e.is_redirect() {
        "redirect refused".into()
    } else {
        "request failed".into()
    }
}

/// The channel's decrypted URL.
pub(crate) async fn channel_url(state: &AppState, c: &NotificationChannel) -> anyhow::Result<String> {
    let ct = state.store().secret(c.url_secret).await?;
    Ok(String::from_utf8(state.secrets().decrypt(&ct)?)?)
}

fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_owned();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &s[..end])
}

/// One-line chat text: `[ERROR] title (environment)` and the message below.
pub fn chat_text(n: &Notification, env_name: Option<&str>) -> String {
    let mut t = format!("[{}] {}", n.level.as_str().to_uppercase(), n.title);
    // Titles usually name the environment already ("Environment prod is down").
    if let Some(e) = env_name.filter(|e| !n.title.contains(*e)) {
        t.push_str(&format!(" ({e})"));
    }
    if !n.message.is_empty() {
        t.push('\n');
        t.push_str(&n.message);
    }
    truncate(&t, CHAT_TEXT_MAX)
}

/// Chat text with the headline in Google Chat bold. Asterisks inside the headline would
/// end the bold early: they are replaced by a similar character.
fn google_chat_text(n: &Notification, env_name: Option<&str>) -> String {
    let text = chat_text(n, env_name);
    let (head, rest) = text.split_once('\n').map_or((text.as_str(), None), |(h, r)| (h, Some(r)));
    let head = head.replace('*', "∗");
    match rest {
        Some(r) => format!("*{head}*\n{r}"),
        None => format!("*{head}*"),
    }
}

/// Request body for a channel format.
pub fn payload(format: &str, n: &Notification, env_name: Option<&str>) -> Value {
    match format {
        "slack" => json!({ "text": chat_text(n, env_name) }),
        "discord" => json!({ "content": chat_text(n, env_name) }),
        // Google Chat incoming webhooks: `{"text"}`, first line in bold (`*...*`).
        "google_chat" => json!({ "text": google_chat_text(n, env_name) }),
        _ => json!({
            "id": n.id,
            "time": n.ts,
            "level": n.level.as_str(),
            "kind": n.kind,
            "title": n.title,
            "message": n.message,
            "environmentId": n.environment_id,
            "environmentName": env_name,
            "link": n.link,
        }),
    }
}

/// What may be shown of a webhook URL: scheme, host and port.
pub fn url_hint(url: &url::Url) -> String {
    let host = url.host_str().unwrap_or_default();
    match url.port() {
        Some(p) => format!("{}://{host}:{p}/…", url.scheme()),
        None => format!("{}://{host}/…", url.scheme()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(message: &str) -> Notification {
        Notification {
            id: 7,
            ts: 100,
            level: NotificationLevel::Error,
            kind: kinds::ENVIRONMENT_DOWN.into(),
            title: "Environment prod is down".into(),
            message: message.into(),
            environment_id: Some(2),
            link: Some("/environments".into()),
            project_id: None,
            namespace: None,
        }
    }

    #[test]
    fn only_public_addresses_pass() {
        for ip in [
            "10.0.0.1",
            "127.0.0.1",
            "169.254.169.254",
            "100.64.0.1",
            "192.168.1.1",
            "::1",
            "fd00::1",
            "::ffff:10.0.0.1",
            "0.0.0.0",
        ] {
            assert!(!public_ip(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["142.250.184.10", "2a00:1450:4003::200e"] {
            assert!(public_ip(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn formats() {
        assert_eq!(
            payload("slack", &n("connection refused"), Some("prod")),
            json!({"text": "[ERROR] Environment prod is down\nconnection refused"}),
            "the title already names the environment"
        );
        assert_eq!(
            payload("slack", &n(""), Some("staging")),
            json!({"text": "[ERROR] Environment prod is down (staging)"})
        );
        assert_eq!(payload("discord", &n(""), None), json!({"content": "[ERROR] Environment prod is down"}));
        assert_eq!(payload("google_chat", &n(""), None), json!({"text": "*[ERROR] Environment prod is down*"}));
        assert_eq!(
            payload("google_chat", &n("connection refused"), Some("prod")),
            json!({"text": "*[ERROR] Environment prod is down*\nconnection refused"})
        );
        let g = payload("generic", &n("x"), Some("prod"));
        assert_eq!(
            (g["kind"].as_str(), g["environmentName"].as_str(), g["id"].as_i64()),
            (Some("environment.down"), Some("prod"), Some(7))
        );
        let long = chat_text(&n(&"é".repeat(5000)), None);
        assert!(long.len() <= CHAT_TEXT_MAX + "…".len() && long.ends_with('…'));
    }

    #[test]
    fn hints_hide_paths() {
        let u = url::Url::parse("https://hooks.slack.com/services/T0/B0/secret").unwrap();
        assert_eq!(url_hint(&u), "https://hooks.slack.com/…");
        let u = url::Url::parse("http://127.0.0.1:8080/hook?token=x").unwrap();
        assert_eq!(url_hint(&u), "http://127.0.0.1:8080/…");
    }
}
