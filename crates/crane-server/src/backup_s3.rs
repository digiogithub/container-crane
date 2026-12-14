//! Scheduled backups to S3-compatible storage (ADR 0013).
//!
//! Settings live in the `backup_s3` setting; the secret access key and the optional
//! archive password are stored as encrypted secrets (so a restore re-encrypts them like
//! every other credential). The last run is kept in `backup_s3_status`. A scheduler task
//! checks the cron rule twice a minute and survives restarts because everything it needs
//! is in the database.

use std::time::Duration;

use crane_store::NewActivity;
use serde::{Deserialize, Serialize};

use crate::cron::Cron;
use crate::s3::{self, Bucket, S3Error};
use crate::sigv4::Credentials;
use crate::state::{AppState, now_unix};

const SETTINGS: &str = "backup_s3";
const STATUS: &str = "backup_s3_status";
const SECRET_KEY_PURPOSE: &str = "s3_secret_access_key";
const PASSWORD_PURPOSE: &str = "s3_backup_password";
/// Archive names this feature writes (and the only objects retention deletes).
const NAME_PREFIX: &str = "crane-backup-";

/// Stored settings (secrets by reference).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub cron_rule: String,
    /// Empty: AWS (`https://s3.<region>.amazonaws.com`).
    #[serde(default)]
    pub endpoint: String,
    #[serde(default)]
    pub region: String,
    #[serde(default)]
    pub bucket: String,
    /// Normalised to end with `/` (or empty).
    #[serde(default)]
    pub prefix: String,
    #[serde(default)]
    pub access_key_id: String,
    #[serde(default)]
    pub secret_key_secret: Option<i64>,
    #[serde(default)]
    pub path_style: bool,
    #[serde(default)]
    pub password_secret: Option<i64>,
    /// Keep the newest N archives under the prefix; `None` keeps all.
    #[serde(default)]
    pub keep_last: Option<u32>,
}

/// The last run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    /// Unix time the run started (0: never ran).
    pub time: i64,
    pub ok: bool,
    pub size: u64,
    pub key: String,
    pub error: String,
    /// `manual` or `schedule`.
    pub trigger: String,
    /// Archives deleted by retention.
    #[serde(default)]
    pub pruned: u32,
}

#[derive(Debug, thiserror::Error)]
pub enum RunError {
    #[error("a backup to S3 is already running")]
    Busy,
    #[error("S3 backups are not configured: {0}")]
    NotConfigured(String),
    #[error(transparent)]
    S3(#[from] S3Error),
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

pub async fn settings(state: &AppState) -> anyhow::Result<Settings> {
    Ok(state.store().setting::<Settings>(SETTINGS).await?.unwrap_or_default())
}

pub async fn status(state: &AppState) -> Status {
    state.store().setting::<Status>(STATUS).await.ok().flatten().unwrap_or_default()
}

/// Normalises a key prefix: no leading `/`, a trailing `/` when not empty, no `..`.
pub fn normalize_prefix(p: &str) -> Result<String, String> {
    let p = p.trim().trim_start_matches('/');
    if p.split('/').any(|s| s == "..") {
        return Err("prefix: '..' is not allowed".into());
    }
    Ok(if p.is_empty() || p.ends_with('/') { p.to_owned() } else { format!("{p}/") })
}

/// A changed setting (from the API): `None` keeps the stored value.
#[derive(Debug, Default)]
pub struct Update {
    pub enabled: Option<bool>,
    pub cron_rule: Option<String>,
    pub endpoint: Option<String>,
    pub region: Option<String>,
    pub bucket: Option<String>,
    pub prefix: Option<String>,
    pub access_key_id: Option<String>,
    /// Empty keeps the stored key.
    pub secret_access_key: Option<String>,
    pub path_style: Option<bool>,
    /// Empty keeps the stored password.
    pub password: Option<String>,
    pub remove_password: bool,
    /// 0 keeps every archive.
    pub keep_last: Option<u32>,
}

fn region_or_default(r: &str) -> String {
    let r = r.trim();
    if r.is_empty() { "us-east-1".to_owned() } else { r.to_owned() }
}

/// Applies `u` over the stored settings, validates and saves them.
pub async fn update(state: &AppState, u: Update) -> Result<Settings, String> {
    let current = settings(state).await.map_err(|e| e.to_string())?;
    let mut next = current.clone();
    if let Some(c) = u.cron_rule {
        next.cron_rule = c.trim().to_owned();
        if u.enabled.is_none() {
            // Clients that only send a rule (the reference API) turn the schedule on or off with it.
            next.enabled = !next.cron_rule.is_empty();
        }
    }
    if let Some(e) = u.enabled {
        next.enabled = e;
    }
    if let Some(e) = u.endpoint {
        next.endpoint = e.trim().trim_end_matches('/').to_owned();
    }
    if let Some(r) = u.region {
        next.region = r.trim().to_owned();
    }
    if let Some(b) = u.bucket {
        next.bucket = b.trim().to_owned();
    }
    if let Some(p) = u.prefix {
        next.prefix = normalize_prefix(&p)?;
    }
    if let Some(a) = u.access_key_id {
        next.access_key_id = a.trim().to_owned();
    }
    if let Some(p) = u.path_style {
        next.path_style = p;
    }
    if let Some(k) = u.keep_last {
        next.keep_last = (k > 0).then_some(k);
    }
    if !next.cron_rule.is_empty() {
        Cron::parse(&next.cron_rule).map_err(|e| format!("cron rule: {e}"))?;
    }
    s3::parse_endpoint(&next.endpoint, &region_or_default(&next.region)).map_err(|e| e.to_string())?;
    if !next.bucket.is_empty() {
        s3::check_bucket(&next.bucket).map_err(|e| e.to_string())?;
    }
    let new_key = u.secret_access_key.filter(|s| !s.is_empty());
    let new_password = u.password.filter(|s| !s.is_empty());
    if next.enabled {
        if next.cron_rule.is_empty() {
            return Err("a cron rule is required to enable scheduled backups".into());
        }
        if next.bucket.is_empty() || next.access_key_id.is_empty() {
            return Err("a bucket and an access key id are required to enable scheduled backups".into());
        }
        if new_key.is_none() && current.secret_key_secret.is_none() {
            return Err("a secret access key is required to enable scheduled backups".into());
        }
    }
    let seal = |plain: &str, purpose: &'static str| {
        let state = state.clone();
        let plain = plain.to_owned();
        async move {
            let ct = state.secrets().encrypt(plain.as_bytes()).map_err(|e| e.to_string())?;
            state.store().put_secret(purpose, &ct).await.map_err(|e| e.to_string())
        }
    };
    let mut obsolete = Vec::new();
    if let Some(k) = new_key {
        next.secret_key_secret = Some(seal(&k, SECRET_KEY_PURPOSE).await?);
        obsolete.extend(current.secret_key_secret);
    }
    if let Some(p) = new_password {
        next.password_secret = Some(seal(&p, PASSWORD_PURPOSE).await?);
        obsolete.extend(current.password_secret);
    } else if u.remove_password {
        next.password_secret = None;
        obsolete.extend(current.password_secret);
    }
    if let Err(e) = state.store().set_setting(SETTINGS, &next).await {
        // Do not leave the secrets we just stored behind.
        for id in [next.secret_key_secret, next.password_secret].into_iter().flatten() {
            if ![current.secret_key_secret, current.password_secret].contains(&Some(id)) {
                let _ = state.store().delete_secret(id).await;
            }
        }
        return Err(e.to_string());
    }
    for id in obsolete {
        let _ = state.store().delete_secret(id).await;
    }
    Ok(next)
}

async fn reveal(state: &AppState, id: i64) -> anyhow::Result<String> {
    let plain = state.secrets().decrypt(&state.store().secret(id).await?)?;
    Ok(String::from_utf8(plain)?)
}

/// Connection details, given (restore on a fresh instance) or stored.
#[derive(Debug, Clone, Default)]
pub struct Target {
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    pub access_key_id: String,
    pub secret_access_key: String,
    pub path_style: bool,
}

impl Target {
    pub fn bucket(&self) -> Result<Bucket, S3Error> {
        if self.bucket.is_empty() || self.access_key_id.is_empty() || self.secret_access_key.is_empty() {
            return Err(S3Error::Config("bucket, access key id and secret access key are required".into()));
        }
        s3::check_bucket(&self.bucket)?;
        let region = region_or_default(&self.region);
        Ok(Bucket {
            endpoint: s3::parse_endpoint(&self.endpoint, &region)?,
            region,
            name: self.bucket.clone(),
            path_style: self.path_style,
            credentials: Credentials {
                access_key_id: self.access_key_id.clone(),
                secret_access_key: self.secret_access_key.clone(),
            },
        })
    }
}

/// The stored connection details (secret decrypted).
pub async fn stored_target(state: &AppState, s: &Settings) -> Result<Target, RunError> {
    let secret = match s.secret_key_secret {
        Some(id) => reveal(state, id).await?,
        None => return Err(RunError::NotConfigured("no secret access key is stored".into())),
    };
    if s.bucket.is_empty() || s.access_key_id.is_empty() {
        return Err(RunError::NotConfigured("a bucket and an access key id are required".into()));
    }
    Ok(Target {
        endpoint: s.endpoint.clone(),
        region: s.region.clone(),
        bucket: s.bucket.clone(),
        access_key_id: s.access_key_id.clone(),
        secret_access_key: secret,
        path_style: s.path_style,
    })
}

/// The stored archive password, if any.
pub async fn stored_password(state: &AppState, s: &Settings) -> anyhow::Result<Option<String>> {
    match s.password_secret {
        Some(id) => Ok(Some(reveal(state, id).await?)),
        None => Ok(None),
    }
}

fn is_ours(key: &str, prefix: &str) -> bool {
    key.strip_prefix(prefix).is_some_and(|name| name.starts_with(NAME_PREFIX) && !name.contains('/'))
}

/// Archives this feature wrote under the configured prefix, newest first.
pub async fn list_archives(bucket: &Bucket, prefix: &str) -> Result<Vec<s3::Object>, S3Error> {
    let mut objects: Vec<s3::Object> =
        bucket.list(prefix).await?.into_iter().filter(|o| is_ours(&o.key, prefix)).collect();
    // The names embed a sortable UTC time.
    objects.sort_by(|a, b| b.key.cmp(&a.key));
    Ok(objects)
}

async fn log(state: &AppState, actor: Option<(i64, String)>, target: String, ok: bool) {
    let entry = NewActivity {
        user_id: actor.as_ref().map(|a| a.0),
        username: actor.map(|a| a.1).unwrap_or_else(|| "scheduler".into()),
        action: "BACKUP S3".into(),
        target,
        environment_id: None,
        result: if ok { "success" } else { "failure" }.into(),
    };
    if let Err(e) = state.store().log_activity(entry).await {
        tracing::warn!(error = %e, "writing the activity log failed");
    }
}

/// Runs one backup to S3 now. `actor` is the user who asked (None: the schedule).
/// The outcome is stored as the last status and in the activity log.
pub async fn run(state: &AppState, actor: Option<(i64, String)>) -> Result<Status, RunError> {
    let _guard = state.s3_backup_lock().try_lock().map_err(|_| RunError::Busy)?;
    let started = now_unix() as i64;
    let trigger = if actor.is_some() { "manual" } else { "schedule" };
    let s = settings(state).await?;
    let mut st = Status { time: started, trigger: trigger.into(), ..Status::default() };
    let result = async {
        let target = stored_target(state, &s).await?;
        let bucket = target.bucket()?;
        let password = stored_password(state, &s).await?;
        let archive = crate::backup::create(state, password.as_deref()).await?;
        let ext = if password.is_some() { "tar.gz.enc" } else { "tar.gz" };
        let key = format!("{}{NAME_PREFIX}{}.{ext}", s.prefix, crate::backup::time_stamp());
        st.key = key.clone();
        st.size = archive.len() as u64;
        bucket.put(&key, archive).await?;
        if let Some(keep) = s.keep_last {
            match prune(&bucket, &s.prefix, keep as usize).await {
                Ok(n) => st.pruned = n,
                Err(e) => st.error = format!("uploaded, but applying the retention failed: {e}"),
            }
        }
        Ok::<_, RunError>(())
    }
    .await;
    st.ok = result.is_ok();
    if let Err(e) = &result {
        st.error = e.to_string();
    }
    if let Err(e) = state.store().set_setting(STATUS, &st).await {
        tracing::warn!(error = %e, "storing the S3 backup status failed");
    }
    let target = if st.key.is_empty() { format!("s3://{}", s.bucket) } else { format!("s3://{}/{}", s.bucket, st.key) };
    log(state, actor, target, st.ok).await;
    match result {
        Ok(()) => {
            tracing::info!(key = %st.key, size = st.size, pruned = st.pruned, trigger, "backup uploaded to S3");
            Ok(st)
        }
        Err(e) => {
            tracing::warn!(error = %e, trigger, "backup to S3 failed");
            if trigger == "schedule" {
                use crate::notify::{self, kinds};
                let mut n = notify::new(
                    crane_store::NotificationLevel::Error,
                    kinds::BACKUP_S3_FAILED,
                    format!("Scheduled backup to s3://{} failed", s.bucket),
                );
                n.message = e.to_string();
                n.link = Some("/settings?tab=backup".into());
                notify::notify(state, n).await;
            }
            Err(e)
        }
    }
}

/// Deletes our archives beyond the newest `keep`; returns how many.
async fn prune(bucket: &Bucket, prefix: &str, keep: usize) -> Result<u32, S3Error> {
    let archives = list_archives(bucket, prefix).await?;
    let mut n = 0;
    for o in archives.iter().skip(keep) {
        bucket.delete(&o.key).await?;
        n += 1;
    }
    Ok(n)
}

/// Next scheduled run (unix seconds), when enabled.
pub fn next_run(s: &Settings, now: i64) -> Option<i64> {
    if !s.enabled {
        return None;
    }
    Cron::parse(&s.cron_rule).ok()?.next_after(now)
}

/// Checks the schedule every 20 seconds until `shutdown`, running a backup in each
/// matching minute (once, even across a restart within that minute).
pub fn spawn_scheduler(state: AppState, mut shutdown: tokio::sync::watch::Receiver<bool>) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(20));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut last_minute = i64::MIN;
        loop {
            tokio::select! {
                _ = tick.tick() => {
                    let now = now_unix() as i64;
                    let minute = now.div_euclid(60);
                    if minute == last_minute {
                        continue;
                    }
                    let Ok(s) = settings(&state).await else { continue };
                    let due = s.enabled && Cron::parse(&s.cron_rule).is_ok_and(|c| c.matches(now));
                    if !due || status(&state).await.time.div_euclid(60) == minute {
                        continue;
                    }
                    last_minute = minute;
                    let st = state.clone();
                    tokio::spawn(async move {
                        // Errors are in the status and the activity log already.
                        let _ = run(&st, None).await;
                    });
                }
                _ = shutdown.changed() => break,
            }
        }
        tracing::debug!("S3 backup scheduler stopped");
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefixes() {
        assert_eq!(normalize_prefix("").unwrap(), "");
        assert_eq!(normalize_prefix("/crane").unwrap(), "crane/");
        assert_eq!(normalize_prefix("a/b/").unwrap(), "a/b/");
        assert!(normalize_prefix("a/../b").is_err());
    }

    #[test]
    fn ours() {
        assert!(is_ours("p/crane-backup-2026-01-01_00-00-00.tar.gz", "p/"));
        assert!(!is_ours("p/other.tar.gz", "p/"));
        assert!(!is_ours("p/sub/crane-backup-x.tar.gz", "p/"));
        assert!(!is_ours("q/crane-backup-x.tar.gz", "p/"));
    }
}
