//! Minimal S3 client for backups (ADR 0013): PUT, GET, DELETE and ListObjectsV2 on any
//! S3-compatible server, signed with [`crate::sigv4`]. No multipart: one PUT takes up
//! to 5 GiB, which is S3's single-request limit.

use std::time::Duration;

use reqwest::Method;
use url::Url;

use crate::sigv4::{self, Credentials};

/// S3's limit for a single PUT.
pub const MAX_PUT: usize = 5 << 30;

#[derive(Debug, thiserror::Error)]
pub enum S3Error {
    #[error("invalid S3 settings: {0}")]
    Config(String),
    #[error("S3 request failed: {0}")]
    Transport(String),
    #[error("S3 answered {status}: {message}")]
    Status { status: u16, message: String },
    #[error("object not found: {0}")]
    NotFound(String),
}

/// A bucket on an S3-compatible server.
#[derive(Debug, Clone)]
pub struct Bucket {
    /// Scheme, host and port (no path).
    pub endpoint: Url,
    pub region: String,
    pub name: String,
    /// `https://host/bucket/key` instead of `https://bucket.host/key`.
    pub path_style: bool,
    pub credentials: Credentials,
}

/// One object of a listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Object {
    pub key: String,
    pub size: u64,
    pub last_modified: String,
}

/// Whether `host` is a loopback name or address (plain HTTP is allowed there only).
pub fn is_loopback(host: &url::Host<&str>) -> bool {
    match host {
        url::Host::Domain(d) => d.eq_ignore_ascii_case("localhost") || d.to_ascii_lowercase().ends_with(".localhost"),
        url::Host::Ipv4(ip) => ip.is_loopback(),
        url::Host::Ipv6(ip) => ip.is_loopback(),
    }
}

/// Parses and checks an endpoint: `https`, or `http` on a loopback host; no
/// credentials, path, query or fragment. Empty means AWS (`s3.<region>.amazonaws.com`).
pub fn parse_endpoint(raw: &str, region: &str) -> Result<Url, S3Error> {
    let raw = raw.trim();
    let raw = if raw.is_empty() { format!("https://s3.{region}.amazonaws.com") } else { raw.to_owned() };
    // Bare host names are taken as https.
    let raw = if raw.contains("://") { raw } else { format!("https://{raw}") };
    let url = Url::parse(&raw).map_err(|e| S3Error::Config(format!("endpoint: {e}")))?;
    let host = url.host().ok_or_else(|| S3Error::Config("endpoint: a host is required".into()))?;
    match url.scheme() {
        "https" => {}
        "http" if is_loopback(&host) => {}
        "http" => return Err(S3Error::Config("endpoint: https is required (http only on loopback)".into())),
        s => return Err(S3Error::Config(format!("endpoint: unsupported scheme {s}"))),
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(S3Error::Config("endpoint: credentials do not belong in the URL".into()));
    }
    if (url.path() != "/" && !url.path().is_empty()) || url.query().is_some() || url.fragment().is_some() {
        return Err(S3Error::Config("endpoint: give only scheme, host and port".into()));
    }
    Ok(url)
}

/// Checks a bucket name loosely (S3-compatible servers differ): non-empty, no `/`,
/// no whitespace or control characters.
pub fn check_bucket(name: &str) -> Result<(), S3Error> {
    if name.is_empty() || name.len() > 255 || name.chars().any(|c| c == '/' || c.is_whitespace() || c.is_control()) {
        return Err(S3Error::Config("bucket: a name without '/' or spaces is required".into()));
    }
    Ok(())
}

fn text_of<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)? + start;
    Some(&xml[start..end])
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&#34;", "\"")
        .replace("&amp;", "&")
}

/// Parses one ListObjectsV2 page: objects and the continuation token if truncated.
pub fn parse_list(xml: &str) -> (Vec<Object>, Option<String>) {
    let mut objects = Vec::new();
    let mut rest = xml;
    while let Some(i) = rest.find("<Contents>") {
        let after = &rest[i + "<Contents>".len()..];
        let end = after.find("</Contents>").unwrap_or(after.len());
        let block = &after[..end];
        if let Some(key) = text_of(block, "Key") {
            objects.push(Object {
                key: unescape(key),
                size: text_of(block, "Size").and_then(|s| s.trim().parse().ok()).unwrap_or(0),
                last_modified: text_of(block, "LastModified").map(unescape).unwrap_or_default(),
            });
        }
        rest = &after[end..];
    }
    let truncated = text_of(xml, "IsTruncated").is_some_and(|t| t.trim() == "true");
    let next = text_of(xml, "NextContinuationToken").map(unescape).filter(|t| !t.is_empty());
    (objects, if truncated { next } else { None })
}

/// Short, secret-free description of an S3 error body (`<Code>`/`<Message>`).
fn error_message(body: &str) -> String {
    match (text_of(body, "Code"), text_of(body, "Message")) {
        (Some(c), Some(m)) => format!("{}: {}", unescape(c), unescape(m)),
        (Some(c), None) => unescape(c),
        _ => body.chars().take(200).collect::<String>().trim().to_owned(),
    }
}

impl Bucket {
    fn client(timeout: Duration) -> Result<reqwest::Client, S3Error> {
        reqwest::Client::builder()
            .timeout(timeout)
            .connect_timeout(Duration::from_secs(15))
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(concat!("container-crane/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| S3Error::Transport(e.to_string()))
    }

    /// URL (as sent) and encoded path (as signed) of `key` (`""` for the bucket).
    fn locate(&self, key: &str) -> Result<(Url, String, String), S3Error> {
        let encoded_key = sigv4::uri_encode(key, true);
        let mut url = self.endpoint.clone();
        let path = if self.path_style && key.is_empty() {
            format!("/{}", sigv4::uri_encode(&self.name, false))
        } else if self.path_style {
            format!("/{}/{}", sigv4::uri_encode(&self.name, false), encoded_key)
        } else {
            let host = self.endpoint.host_str().ok_or_else(|| S3Error::Config("endpoint has no host".into()))?;
            url.set_host(Some(&format!("{}.{host}", self.name)))
                .map_err(|e| S3Error::Config(format!("bucket host: {e}")))?;
            format!("/{encoded_key}")
        };
        let host = match url.port() {
            Some(p) => format!("{}:{p}", url.host_str().unwrap_or_default()),
            None => url.host_str().unwrap_or_default().to_owned(),
        };
        url.set_path(&path);
        Ok((url, path, host))
    }

    async fn send(
        &self,
        method: Method,
        key: &str,
        query: &[(String, String)],
        body: Vec<u8>,
        timeout: Duration,
    ) -> Result<reqwest::Response, S3Error> {
        let (mut url, path, host) = self.locate(key)?;
        if !query.is_empty() {
            url.set_query(Some(&sigv4::canonical_query(query)));
        }
        let payload_hash = sigv4::sha256_hex(&body);
        let date = sigv4::amz_date(crate::state::now_unix() as i64);
        let headers = vec![
            ("host".to_owned(), host),
            ("x-amz-content-sha256".to_owned(), payload_hash.clone()),
            ("x-amz-date".to_owned(), date.clone()),
        ];
        let req = sigv4::Request {
            method: method.as_str(),
            path: &path,
            query,
            headers: &headers,
            payload_hash: &payload_hash,
        };
        let sig = sigv4::sign(&req, &self.credentials, &self.region, "s3", &date);
        let mut builder = Self::client(timeout)?
            .request(method, url)
            .header("x-amz-content-sha256", payload_hash)
            .header("x-amz-date", date)
            .header(reqwest::header::AUTHORIZATION, sig.authorization);
        if !body.is_empty() {
            builder = builder.header(reqwest::header::CONTENT_TYPE, "application/octet-stream").body(body);
        }
        // `without_url`: the message must not echo hosts with embedded details.
        builder.send().await.map_err(|e| S3Error::Transport(e.without_url().to_string()))
    }

    async fn check(res: reqwest::Response, key: &str) -> Result<reqwest::Response, S3Error> {
        let status = res.status();
        if status.is_success() {
            return Ok(res);
        }
        let body = res.text().await.unwrap_or_default();
        // A missing bucket is a configuration problem, not a missing archive.
        if status == reqwest::StatusCode::NOT_FOUND && !key.is_empty() && !body.contains("NoSuchBucket") {
            return Err(S3Error::NotFound(key.to_owned()));
        }
        Err(S3Error::Status { status: status.as_u16(), message: error_message(&body) })
    }

    /// Uploads `data` as `key`.
    pub async fn put(&self, key: &str, data: Vec<u8>) -> Result<(), S3Error> {
        if data.len() > MAX_PUT {
            return Err(S3Error::Config(format!(
                "the archive ({} bytes) exceeds the 5 GiB single-upload limit",
                data.len()
            )));
        }
        let res = self.send(Method::PUT, key, &[], data, Duration::from_secs(3600)).await?;
        Self::check(res, key).await.map(drop)
    }

    /// Downloads `key`.
    pub async fn get(&self, key: &str) -> Result<Vec<u8>, S3Error> {
        let res = self.send(Method::GET, key, &[], Vec::new(), Duration::from_secs(3600)).await?;
        let res = Self::check(res, key).await?;
        Ok(res.bytes().await.map_err(|e| S3Error::Transport(e.without_url().to_string()))?.to_vec())
    }

    /// Deletes `key` (S3 answers 204 whether or not it existed).
    pub async fn delete(&self, key: &str) -> Result<(), S3Error> {
        let res = self.send(Method::DELETE, key, &[], Vec::new(), Duration::from_secs(60)).await?;
        match Self::check(res, key).await {
            Ok(_) | Err(S3Error::NotFound(_)) => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Creates the bucket (in the configured region); an existing bucket we own is fine.
    pub async fn create(&self) -> Result<(), S3Error> {
        let body = if self.region == "us-east-1" {
            Vec::new()
        } else {
            format!(
                "<CreateBucketConfiguration xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">\
                 <LocationConstraint>{}</LocationConstraint></CreateBucketConfiguration>",
                self.region
            )
            .into_bytes()
        };
        let res = self.send(Method::PUT, "", &[], body, Duration::from_secs(60)).await?;
        match Self::check(res, "").await {
            Ok(_) => Ok(()),
            Err(S3Error::Status { status: 409, message }) if message.starts_with("BucketAlreadyOwnedByYou") => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Lists every object under `prefix` (all pages).
    pub async fn list(&self, prefix: &str) -> Result<Vec<Object>, S3Error> {
        let mut out = Vec::new();
        let mut token: Option<String> = None;
        for _ in 0..1000 {
            let mut query = vec![("list-type".to_owned(), "2".to_owned()), ("prefix".to_owned(), prefix.to_owned())];
            if let Some(t) = &token {
                query.push(("continuation-token".to_owned(), t.clone()));
            }
            let res = self.send(Method::GET, "", &query, Vec::new(), Duration::from_secs(60)).await?;
            let res = Self::check(res, "").await?;
            let xml = res.text().await.map_err(|e| S3Error::Transport(e.without_url().to_string()))?;
            let (objects, next) = parse_list(&xml);
            out.extend(objects);
            match next {
                Some(t) => token = Some(t),
                None => return Ok(out),
            }
        }
        Err(S3Error::Transport("the listing has too many pages".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bucket(endpoint: &str, path_style: bool) -> Bucket {
        Bucket {
            endpoint: parse_endpoint(endpoint, "us-east-1").unwrap(),
            region: "us-east-1".into(),
            name: "backups".into(),
            path_style,
            credentials: Credentials { access_key_id: "a".into(), secret_access_key: "s".into() },
        }
    }

    #[test]
    fn endpoints() {
        assert_eq!(parse_endpoint("", "eu-west-1").unwrap().as_str(), "https://s3.eu-west-1.amazonaws.com/");
        assert!(parse_endpoint("minio.example:9000", "x").is_ok());
        assert!(parse_endpoint("http://127.0.0.1:9000", "x").is_ok());
        assert!(parse_endpoint("http://[::1]:9000", "x").is_ok());
        assert!(parse_endpoint("http://localhost:9000", "x").is_ok());
        assert!(parse_endpoint("http://minio.example:9000", "x").is_err());
        assert!(parse_endpoint("https://u:p@minio.example", "x").is_err());
        assert!(parse_endpoint("https://minio.example/path", "x").is_err());
        assert!(parse_endpoint("ftp://minio.example", "x").is_err());
    }

    #[test]
    fn addressing() {
        let (url, path, host) = bucket("http://127.0.0.1:9000", true).locate("a b/c.tar.gz").unwrap();
        assert_eq!(url.as_str(), "http://127.0.0.1:9000/backups/a%20b/c.tar.gz");
        assert_eq!(path, "/backups/a%20b/c.tar.gz");
        assert_eq!(host, "127.0.0.1:9000");
        let (url, path, host) = bucket("https://s3.example.com", false).locate("k").unwrap();
        assert_eq!(url.as_str(), "https://backups.s3.example.com/k");
        assert_eq!(path, "/k");
        assert_eq!(host, "backups.s3.example.com");
    }

    #[test]
    fn listing() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<ListBucketResult><Name>b</Name><IsTruncated>true</IsTruncated>
<Contents><Key>p/a&amp;b</Key><LastModified>2026-01-01T00:00:00.000Z</LastModified><Size>12</Size></Contents>
<Contents><Key>p/c</Key><Size>3</Size></Contents>
<NextContinuationToken>tok</NextContinuationToken></ListBucketResult>"#;
        let (objects, next) = parse_list(xml);
        assert_eq!(objects.len(), 2);
        assert_eq!(objects[0].key, "p/a&b");
        assert_eq!(objects[0].size, 12);
        assert_eq!(next.as_deref(), Some("tok"));
        assert_eq!(parse_list("<ListBucketResult><IsTruncated>false</IsTruncated></ListBucketResult>").1, None);
    }

    #[test]
    fn errors() {
        assert_eq!(
            error_message("<Error><Code>AccessDenied</Code><Message>Access Denied</Message></Error>"),
            "AccessDenied: Access Denied"
        );
    }
}
