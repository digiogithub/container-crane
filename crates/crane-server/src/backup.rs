//! Backup and restore of the data directory (ADR 0013).
//!
//! A backup is a gzipped tar of a consistent copy of the database (`crane.db`), the
//! instance key (`secret.key`) and the `compose/`, `certs/` and `custom_templates/`
//! directories, optionally
//! sealed with a password (`crane_store::crypto::seal_with_password`).
//!
//! A restore is staged in `<data>/.restore`: the archive is checked, its secrets are
//! re-encrypted with this instance's key, and the process restarts; the next start
//! moves the current files to `<data>/.pre-restore-<unix time>` and the staged ones in.

use std::io::Read;
use std::path::{Component, Path, PathBuf};

use anyhow::Context;
use crane_store::Store;
use crane_store::crypto::{SEALED_MAGIC, SecretBox, open_with_password, seal_with_password};

use crate::state::AppState;

const DB: &str = "crane.db";
const KEY: &str = "secret.key";
const DIRS: [&str; 3] = ["compose", "certs", "custom_templates"];
const STAGE: &str = ".restore";
const READY: &str = "READY";
/// Largest unpacked archive accepted (zip bombs).
const MAX_UNPACKED: u64 = 2 << 30;

#[derive(Debug, thiserror::Error)]
pub enum RestoreError {
    #[error("this backup is encrypted: a password is required")]
    PasswordRequired,
    #[error("wrong password or corrupted backup")]
    WrongPassword,
    #[error("invalid backup: {0}")]
    Invalid(String),
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

fn key_path(state: &AppState) -> PathBuf {
    state.config().secret_key_file.clone().unwrap_or_else(|| state.config().data.join(KEY))
}

/// Builds a backup archive (sealed when `password` is given).
pub async fn create(state: &AppState, password: Option<&str>) -> anyhow::Result<Vec<u8>> {
    let data = state.config().data.clone();
    let tmp =
        tempfile::Builder::new().prefix(".backup-").tempdir_in(&data).context("creating a temporary directory")?;
    let db = tmp.path().join(DB);
    state.store().backup_into(&db).await.context("copying the database")?;
    let key = std::fs::read(key_path(state)).context("reading the instance key")?;
    let password = password.map(str::to_owned);
    tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<u8>> {
        let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        let mut tar = tar::Builder::new(gz);
        tar.follow_symlinks(false);
        tar.append_path_with_name(&db, DB)?;
        let mut h = tar::Header::new_gnu();
        h.set_size(key.len() as u64);
        h.set_mode(0o600);
        h.set_cksum();
        tar.append_data(&mut h, KEY, key.as_slice())?;
        for d in DIRS {
            let p = data.join(d);
            if p.is_dir() {
                tar.append_dir_all(d, &p)?;
            }
        }
        let bytes = tar.into_inner()?.finish()?;
        drop(tmp);
        Ok(match password {
            Some(pw) => seal_with_password(&pw, &bytes)?,
            None => bytes,
        })
    })
    .await?
}

/// UTC time as `YYYY-MM-DD_HH-MM-SS` (archive names; sorts chronologically).
pub fn time_stamp() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    // Civil date from days since the epoch (proleptic Gregorian).
    let (days, rem) = ((secs / 86_400) as i64, secs % 86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}_{:02}-{:02}-{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// Relative path of an archive entry, if it is one a backup may contain.
fn allowed(path: &Path) -> Option<PathBuf> {
    let mut parts = Vec::new();
    for c in path.components() {
        match c {
            Component::Normal(s) => parts.push(s.to_str()?.to_owned()),
            Component::CurDir => {}
            _ => return None,
        }
    }
    let first = parts.first()?.as_str();
    let ok = match parts.len() {
        1 => first == DB || first == KEY || DIRS.contains(&first),
        _ => DIRS.contains(&first),
    };
    ok.then(|| parts.iter().collect())
}

fn unpack(archive: &[u8], dest: &Path) -> Result<(), RestoreError> {
    let gz = flate2::read::GzDecoder::new(archive).take(MAX_UNPACKED);
    let mut tar = tar::Archive::new(gz);
    let invalid = |e: std::io::Error| RestoreError::Invalid(e.to_string());
    for entry in tar.entries().map_err(invalid)? {
        let mut entry = entry.map_err(invalid)?;
        let path = entry.path().map_err(invalid)?.into_owned();
        let rel =
            allowed(&path).ok_or_else(|| RestoreError::Invalid(format!("unexpected entry {}", path.display())))?;
        let target = dest.join(&rel);
        match entry.header().entry_type() {
            tar::EntryType::Directory => std::fs::create_dir_all(&target).context("unpacking")?,
            tar::EntryType::Regular | tar::EntryType::Continuous => {
                if let Some(parent) = target.parent() {
                    std::fs::create_dir_all(parent).context("unpacking")?;
                }
                let mut out = std::fs::File::create(&target).context("unpacking")?;
                std::io::copy(&mut entry, &mut out).map_err(invalid)?;
            }
            // Links and devices have no place in a backup.
            t => return Err(RestoreError::Invalid(format!("unsupported entry type {t:?} at {}", path.display()))),
        }
    }
    Ok(())
}

/// Checks `archive` and stages it for the next start. The caller then restarts.
pub async fn stage(state: &AppState, archive: Vec<u8>, password: Option<String>) -> Result<(), RestoreError> {
    let archive = if archive.starts_with(SEALED_MAGIC) {
        let pw = password.filter(|p| !p.is_empty()).ok_or(RestoreError::PasswordRequired)?;
        tokio::task::spawn_blocking(move || open_with_password(&pw, &archive))
            .await
            .context("decrypting")?
            .map_err(|_| RestoreError::WrongPassword)?
    } else {
        archive
    };
    let dir = state.config().data.join(STAGE);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).context("creating the staging directory")?;
    let result = async {
        let d = dir.clone();
        tokio::task::spawn_blocking(move || unpack(&archive, &d)).await.context("unpacking")??;
        let (db, key) = (dir.join(DB), dir.join(KEY));
        if !db.is_file() || !key.is_file() {
            return Err(RestoreError::Invalid(format!("{DB} and {KEY} are required")));
        }
        let old = SecretBox::new(&std::fs::read(&key).context("reading the archive key")?)
            .map_err(|e| RestoreError::Invalid(e.to_string()))?;
        // Opening applies our migrations; a backup from a newer version is refused.
        let store = Store::open(&db).await.map_err(|e| RestoreError::Invalid(format!("database: {e}")))?;
        let checked = async {
            if store.count_admins().await.context("reading users")? == 0 {
                return Err(RestoreError::Invalid("the backup has no administrator".into()));
            }
            store.rekey(&old, state.secrets()).await.map_err(|e| RestoreError::Invalid(e.to_string()))?;
            Ok(())
        }
        .await;
        store.close().await;
        checked?;
        std::fs::remove_file(&key).context("removing the archive key")?;
        std::fs::write(dir.join(READY), b"").context("marking the restore")?;
        Ok(())
    }
    .await;
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&dir);
    }
    result
}

/// Applies a staged restore (before the database is opened). Returns whether it did.
pub fn apply_pending(data: &Path) -> anyhow::Result<bool> {
    let dir = data.join(STAGE);
    if !dir.join(READY).is_file() {
        if dir.exists() {
            let _ = std::fs::remove_dir_all(&dir); // an unfinished staging
        }
        return Ok(false);
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let old = data.join(format!(".pre-restore-{now}"));
    std::fs::create_dir_all(&old)?;
    let db_files = [DB.to_owned(), format!("{DB}-wal"), format!("{DB}-shm")];
    let names = db_files.iter().map(String::as_str).chain(DIRS);
    for name in names.clone() {
        let p = data.join(name);
        if p.exists() {
            std::fs::rename(&p, old.join(name)).with_context(|| format!("moving {} aside", p.display()))?;
        }
    }
    for name in names {
        let p = dir.join(name);
        if p.exists() {
            std::fs::rename(&p, data.join(name)).with_context(|| format!("restoring {name}"))?;
        }
    }
    std::fs::remove_dir_all(&dir)?;
    tracing::warn!(previous = %old.display(), "backup restored; the previous files were kept");
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamp_shape() {
        let s = time_stamp();
        assert_eq!(s.len(), 19, "{s}");
        assert!(s.starts_with("20"));
    }

    #[test]
    fn entries() {
        assert!(allowed(Path::new("crane.db")).is_some());
        assert!(allowed(Path::new("./compose/1/docker-compose.yml")).is_some());
        assert!(allowed(Path::new("compose")).is_some());
        assert!(allowed(Path::new("../crane.db")).is_none());
        assert!(allowed(Path::new("/etc/passwd")).is_none());
        assert!(allowed(Path::new("compose/../../x")).is_none());
        assert!(allowed(Path::new("crane.db/x")).is_none());
        assert!(allowed(Path::new("other")).is_none());
    }

    #[test]
    fn links_are_refused() {
        let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
        let mut h = tar::Header::new_gnu();
        h.set_entry_type(tar::EntryType::Symlink);
        h.set_size(0);
        tar.append_link(&mut h, "compose/x", "/etc/passwd").unwrap();
        let bytes = tar.into_inner().unwrap().finish().unwrap();
        let d = tempfile::tempdir().unwrap();
        assert!(matches!(unpack(&bytes, d.path()), Err(RestoreError::Invalid(_))));
    }
}
