//! Git operations for git-backed stacks, through the `git` CLI.
//!
//! Only `https://` and `http://` remotes are accepted (no `file://`, `ssh`, `ext::`),
//! also for submodules (`GIT_ALLOW_PROTOCOL`). Credentials reach git through
//! `GIT_ASKPASS` and environment variables of the child process, never through the URL
//! or the command line. The user's and system git configuration are ignored.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;

#[derive(Debug, thiserror::Error)]
pub enum GitError {
    #[error("repository URL must start with https:// or http://")]
    Url,
    #[error("invalid file path in the repository: {0}")]
    Path(String),
    #[error("invalid reference: {0}")]
    Reference(String),
    #[error("git {0} timed out")]
    Timeout(&'static str),
    #[error("git {op} failed: {output}")]
    Failed { op: &'static str, output: String },
    #[error("cannot run git: {0}")]
    Spawn(#[from] std::io::Error),
}

/// Credentials for an HTTPS remote.
#[derive(Clone, Default)]
pub struct Credentials {
    pub username: String,
    pub password: String,
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credentials").field("username", &self.username).finish_non_exhaustive()
    }
}

/// Remote to fetch from.
#[derive(Debug, Clone)]
pub struct Remote {
    pub url: String,
    /// `refs/heads/x`, `refs/tags/x`, a bare branch name, or empty for the default branch.
    pub reference: String,
    pub credentials: Option<Credentials>,
    pub skip_tls_verify: bool,
}

pub fn validate_url(url: &str) -> Result<(), GitError> {
    let lower = url.to_ascii_lowercase();
    let ok = (lower.starts_with("https://") || lower.starts_with("http://"))
        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
        && url.len() <= 2048;
    if ok { Ok(()) } else { Err(GitError::Url) }
}

/// A path inside the repository: relative, no `..`, no absolute or hidden git paths.
pub fn validate_path(path: &str) -> Result<(), GitError> {
    let bad = path.is_empty()
        || path.len() > 1024
        || path.starts_with('/')
        || path.contains('\\')
        || path.split('/').any(|s| s.is_empty() || s == ".." || s == "." || s == ".git");
    if bad { Err(GitError::Path(path.into())) } else { Ok(()) }
}

/// Branch or tag name `git clone --branch` accepts for `reference`.
fn branch_arg(reference: &str) -> Result<Option<String>, GitError> {
    let name =
        reference.strip_prefix("refs/heads/").or_else(|| reference.strip_prefix("refs/tags/")).unwrap_or(reference);
    if name.is_empty() {
        return Ok(None);
    }
    let ok = !name.starts_with('-')
        && !name.contains("..")
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '-' | '_' | '.'));
    if ok { Ok(Some(name.into())) } else { Err(GitError::Reference(reference.into())) }
}

/// Runs git with a hardened environment.
async fn git(
    op: &'static str,
    args: &[&str],
    remote: &Remote,
    scratch: &Path,
    timeout: Duration,
) -> Result<String, GitError> {
    std::fs::create_dir_all(scratch)?;
    let askpass = scratch.join("askpass.sh");
    {
        use std::io::Write;
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o700);
        }
        o.open(&askpass)?.write_all(
            b"#!/bin/sh\ncase \"$1\" in\n  Username*) printf '%s' \"$CRANE_GIT_USERNAME\" ;;\n  *) printf '%s' \"$CRANE_GIT_PASSWORD\" ;;\nesac\n",
        )?;
    }
    let mut cmd = Command::new("git");
    cmd.arg("-c")
        .arg(format!("http.sslVerify={}", !remote.skip_tls_verify))
        .args(["-c", "credential.helper=", "-c", "core.hooksPath=/dev/null", "-c", "protocol.file.allow=never"])
        .args(args)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", scratch)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ALLOW_PROTOCOL", "https:http")
        .env("GIT_ASKPASS", &askpass);
    if let Some(c) = &remote.credentials {
        cmd.env("CRANE_GIT_USERNAME", &c.username).env("CRANE_GIT_PASSWORD", &c.password);
    }
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    let out = tokio::time::timeout(timeout, cmd.output()).await.map_err(|_| GitError::Timeout(op))??;
    let _ = std::fs::remove_file(&askpass);
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let mut msg = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        if let Some(c) = &remote.credentials
            && !c.password.is_empty()
        {
            msg = msg.replace(&c.password, "***");
        }
        msg.truncate(2000);
        Err(GitError::Failed { op, output: msg })
    }
}

/// Clones `remote` into `dest` (replaced atomically on success) and returns the commit.
pub async fn clone(remote: &Remote, dest: &Path, timeout: Duration) -> Result<String, GitError> {
    validate_url(&remote.url)?;
    let branch = branch_arg(&remote.reference)?;
    let parent = dest.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
    let staging = parent.join(".repo.new");
    let scratch = parent.join(".git-scratch");
    let _ = std::fs::remove_dir_all(&staging);
    let staging_s = staging.display().to_string();
    let mut args = vec!["clone", "--quiet", "--single-branch", "--no-tags"];
    if let Some(b) = &branch {
        args.extend(["--branch", b.as_str()]);
    }
    args.extend(["--", remote.url.as_str(), staging_s.as_str()]);
    let r = git("clone", &args, remote, &scratch, timeout).await;
    if let Err(e) = r {
        let _ = std::fs::remove_dir_all(&staging);
        let _ = std::fs::remove_dir_all(&scratch);
        return Err(e);
    }
    let commit = git("rev-parse", &["-C", &staging_s, "rev-parse", "HEAD"], remote, &scratch, timeout).await;
    let _ = std::fs::remove_dir_all(&scratch);
    let commit = commit?.trim().to_owned();
    let _ = std::fs::remove_dir_all(dest);
    std::fs::rename(&staging, dest)?;
    Ok(commit)
}

/// Commit the remote reference points to now.
pub async fn remote_head(remote: &Remote, scratch: &Path, timeout: Duration) -> Result<String, GitError> {
    validate_url(&remote.url)?;
    let reference = if remote.reference.is_empty() { "HEAD".to_owned() } else { remote.reference.clone() };
    branch_arg(&reference)?;
    let out = git("ls-remote", &["ls-remote", "--", &remote.url, &reference], remote, scratch, timeout).await;
    let _ = std::fs::remove_dir_all(scratch);
    let out = out?;
    // Prefer an exact match (a branch and a tag may share a short name).
    let line = out
        .lines()
        .find(|l| l.split('\t').nth(1) == Some(reference.as_str()))
        .or_else(|| out.lines().next())
        .ok_or_else(|| GitError::Reference(reference.clone()))?;
    Ok(line.split('\t').next().unwrap_or_default().to_owned())
}

/// Parses an auto-update interval (`30s`, `5m`, `1h30m`); minimum one minute.
pub fn parse_interval(s: &str) -> Option<u64> {
    let mut total = 0u64;
    let mut num = String::new();
    for c in s.trim().chars() {
        if c.is_ascii_digit() {
            num.push(c);
            continue;
        }
        let n: u64 = num.parse().ok()?;
        num.clear();
        total += n * match c {
            'h' => 3600,
            'm' => 60,
            's' => 1,
            _ => return None,
        };
    }
    if !num.is_empty() || total < 60 {
        return None;
    }
    Some(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_and_paths() {
        assert!(validate_url("https://github.com/o/r.git").is_ok());
        assert!(validate_url("HTTP://host/r").is_ok());
        for bad in ["file:///etc", "ssh://x/r", "git@github.com:o/r", "ext::sh -c x", "https://x y"] {
            assert!(validate_url(bad).is_err(), "{bad}");
        }
        assert!(validate_path("deploy/compose.yml").is_ok());
        for bad in ["", "/etc/passwd", "../x", "a/../../x", "a//b", ".git/config", "a\\b"] {
            assert!(validate_path(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn references() {
        assert_eq!(branch_arg("refs/heads/main").unwrap().as_deref(), Some("main"));
        assert_eq!(branch_arg("refs/tags/v1.2").unwrap().as_deref(), Some("v1.2"));
        assert_eq!(branch_arg("").unwrap(), None);
        assert!(branch_arg("--upload-pack=x").is_err());
        assert!(branch_arg("refs/heads/a..b").is_err());
    }

    #[test]
    fn intervals() {
        assert_eq!(parse_interval("5m"), Some(300));
        assert_eq!(parse_interval("1h30m"), Some(5400));
        assert_eq!(parse_interval("90s"), Some(90));
        assert_eq!(parse_interval("30s"), None);
        assert_eq!(parse_interval("5"), None);
        assert_eq!(parse_interval("5d"), None);
    }
}
