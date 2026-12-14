//! AWS Signature Version 4 (header-based) for the S3 client (ADR 0013).
//!
//! Only what an S3 client needs: no path normalisation (S3 signs the path as sent),
//! the payload hash supplied by the caller (`x-amz-content-sha256`).

use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};

const ALGORITHM: &str = "AWS4-HMAC-SHA256";

/// Hex SHA-256 of `data`.
pub fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

fn hmac(key: &[u8], data: &[u8]) -> Vec<u8> {
    // HMAC accepts keys of any length.
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(key).expect("HMAC takes any key length");
    mac.update(data);
    mac.finalize().into_bytes().to_vec()
}

/// RFC 3986 encoding as SigV4 wants it: unreserved characters stay, everything else
/// is `%XX` (upper case); `/` is kept when `keep_slash` (object keys in paths).
pub fn uri_encode(s: &str, keep_slash: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => out.push(b as char),
            b'/' if keep_slash => out.push('/'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Access key pair.
#[derive(Clone)]
pub struct Credentials {
    pub access_key_id: String,
    pub secret_access_key: String,
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credentials").field("access_key_id", &self.access_key_id).finish_non_exhaustive()
    }
}

/// A request to sign.
#[derive(Debug)]
pub struct Request<'a> {
    pub method: &'a str,
    /// The path exactly as sent, already encoded (see [`uri_encode`]).
    pub path: &'a str,
    /// Query parameters, not encoded.
    pub query: &'a [(String, String)],
    /// Headers to sign (name, value); `host` and `x-amz-date` must be among them.
    pub headers: &'a [(String, String)],
    /// Hex SHA-256 of the body (or `UNSIGNED-PAYLOAD`).
    pub payload_hash: &'a str,
}

/// Result of [`sign`].
#[derive(Debug)]
pub struct Signature {
    pub canonical_request: String,
    pub string_to_sign: String,
    pub signature: String,
    /// The `Authorization` header value.
    pub authorization: String,
}

/// Canonical query string: encoded pairs sorted by name, then value.
pub fn canonical_query(query: &[(String, String)]) -> String {
    let mut pairs: Vec<(String, String)> =
        query.iter().map(|(k, v)| (uri_encode(k, false), uri_encode(v, false))).collect();
    pairs.sort();
    pairs.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&")
}

/// Signs `req` at `amz_date` (`YYYYMMDDTHHMMSSZ`) for `region`/`service`.
pub fn sign(req: &Request<'_>, creds: &Credentials, region: &str, service: &str, amz_date: &str) -> Signature {
    // Lower-case names, trimmed values with inner runs of spaces collapsed, duplicates
    // joined with commas, sorted by name.
    let mut headers: Vec<(String, String)> = Vec::new();
    for (name, value) in req.headers {
        let name = name.trim().to_ascii_lowercase();
        let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
        match headers.iter_mut().find(|(n, _)| *n == name) {
            Some((_, v)) => {
                v.push(',');
                v.push_str(&value);
            }
            None => headers.push((name, value)),
        }
    }
    headers.sort_by(|a, b| a.0.cmp(&b.0));
    let canonical_headers: String = headers.iter().map(|(n, v)| format!("{n}:{v}\n")).collect();
    let signed_headers = headers.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(";");
    let path = if req.path.is_empty() { "/" } else { req.path };
    let canonical_request = format!(
        "{}\n{}\n{}\n{}\n{}\n{}",
        req.method,
        path,
        canonical_query(req.query),
        canonical_headers,
        signed_headers,
        req.payload_hash
    );
    let date = &amz_date[..amz_date.len().min(8)];
    let scope = format!("{date}/{region}/{service}/aws4_request");
    let string_to_sign = format!("{ALGORITHM}\n{amz_date}\n{scope}\n{}", sha256_hex(canonical_request.as_bytes()));
    let k_date = hmac(format!("AWS4{}", creds.secret_access_key).as_bytes(), date.as_bytes());
    let k_region = hmac(&k_date, region.as_bytes());
    let k_service = hmac(&k_region, service.as_bytes());
    let k_signing = hmac(&k_service, b"aws4_request");
    let signature = hex::encode(hmac(&k_signing, string_to_sign.as_bytes()));
    let authorization = format!(
        "{ALGORITHM} Credential={}/{scope}, SignedHeaders={signed_headers}, Signature={signature}",
        creds.access_key_id
    );
    Signature { canonical_request, string_to_sign, signature, authorization }
}

/// `YYYYMMDDTHHMMSSZ` for a Unix time.
pub fn amz_date(unix: i64) -> String {
    let t = time::OffsetDateTime::from_unix_timestamp(unix).unwrap_or(time::OffsetDateTime::UNIX_EPOCH);
    format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}Z",
        t.year(),
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute(),
        t.second()
    )
}

#[cfg(test)]
mod tests {
    //! Vectors from the AWS SigV4 test suite (`aws-signing-test-suite/v4`, as published
    //! in awslabs/aws-c-auth): credentials `AKIDEXAMPLE` /
    //! `wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY`, region `us-east-1`, service
    //! `service`, time 2015-08-30T12:36:00Z. Expected values are copied from the suite's
    //! `header-canonical-request.txt`, `header-string-to-sign.txt` and
    //! `header-signature.txt` files.

    use super::*;

    const DATE: &str = "20150830T123600Z";
    const EMPTY: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

    fn creds() -> Credentials {
        Credentials {
            access_key_id: "AKIDEXAMPLE".into(),
            secret_access_key: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".into(),
        }
    }

    fn h(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        let mut v: Vec<(String, String)> = pairs.iter().map(|(a, b)| ((*a).into(), (*b).into())).collect();
        v.push(("X-Amz-Date".into(), DATE.into()));
        v
    }

    fn q(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(a, b)| ((*a).into(), (*b).into())).collect()
    }

    fn run(method: &str, raw_path: &str, query: &[(&str, &str)], headers: &[(&str, &str)], payload: &str) -> Signature {
        let path = uri_encode(raw_path, true);
        let (query, headers) = (q(query), h(headers));
        let req = Request { method, path: &path, query: &query, headers: &headers, payload_hash: payload };
        sign(&req, &creds(), "us-east-1", "service", DATE)
    }

    fn sts(hash: &str) -> String {
        format!("AWS4-HMAC-SHA256\n{DATE}\n20150830/us-east-1/service/aws4_request\n{hash}")
    }

    #[test]
    fn get_vanilla() {
        let s = run("GET", "/", &[], &[("Host", "example.amazonaws.com")], EMPTY);
        assert_eq!(
            s.canonical_request,
            format!("GET\n/\n\nhost:example.amazonaws.com\nx-amz-date:{DATE}\n\nhost;x-amz-date\n{EMPTY}")
        );
        assert_eq!(s.string_to_sign, sts("bb579772317eb040ac9ed261061d46c1f17a8133879d6129b6e1c25292927e63"));
        assert_eq!(s.signature, "5fa00fa31553b73ebf1942676e86291e8372ff2a2260956d9b8aae1d763fbf31");
        assert_eq!(
            s.authorization,
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/us-east-1/service/aws4_request, \
             SignedHeaders=host;x-amz-date, Signature=5fa00fa31553b73ebf1942676e86291e8372ff2a2260956d9b8aae1d763fbf31"
        );
    }

    #[test]
    fn post_vanilla() {
        let s = run("POST", "/", &[], &[("Host", "example.amazonaws.com")], EMPTY);
        assert_eq!(s.signature, "5da7c1a2acd57cee7505fc6676e4e544621c30862966e37dddb68e92efbe5d6b");
    }

    #[test]
    fn get_vanilla_query_order_key_case() {
        let s =
            run("GET", "/", &[("Param2", "value2"), ("Param1", "value1")], &[("Host", "example.amazonaws.com")], EMPTY);
        assert_eq!(s.signature, "b97d918cfa904a5beff61c982a1b6f458b799221646efd99d3219ec94cdf2500");
    }

    #[test]
    fn get_vanilla_query_unreserved() {
        let u = "-._~0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
        let s = run("GET", "/", &[(u, u)], &[("Host", "example.amazonaws.com")], EMPTY);
        assert_eq!(s.string_to_sign, sts("c30d4703d9f799439be92736156d47ccfb2d879ddf56f5befa6d1d6aab979177"));
        assert_eq!(s.signature, "9c3e54bfcdf0b19771a7f523ee5669cdf59bc7cc0884027167c21bb143a40197");
    }

    #[test]
    fn get_vanilla_utf8_query() {
        let s = run("GET", "/", &[("\u{1234}", "bar")], &[("Host", "example.amazonaws.com")], EMPTY);
        assert!(s.canonical_request.contains("\n%E1%88%B4=bar\n"));
        assert_eq!(s.signature, "2cdec8eed098649ff3a119c94853b13c643bcf08f8b0a1d91e12c9027818dd04");
    }

    #[test]
    fn get_space_unnormalized() {
        let s = run("GET", "/example space/", &[], &[("Host", "example.amazonaws.com")], EMPTY);
        assert!(s.canonical_request.starts_with("GET\n/example%20space/\n"));
        assert_eq!(s.string_to_sign, sts("63ee75631ed7234ae61b5f736dfc7754cdccfedbff4b5128a915706ee9390d86"));
        assert_eq!(s.signature, "652487583200325589f1fba4c7e578f72c47cb61beeca81406b39ddec1366741");
    }

    #[test]
    fn get_utf8() {
        let s = run("GET", "/\u{1234}", &[], &[("Host", "example.amazonaws.com")], EMPTY);
        assert!(s.canonical_request.starts_with("GET\n/%E1%88%B4\n"));
        assert_eq!(s.signature, "8318018e0b0f223aa2bbf98705b62bb787dc9c0e678f255a891fd03141be5d85");
    }

    #[test]
    fn post_header_key_sort() {
        let s = run("POST", "/", &[], &[("Host", "example.amazonaws.com"), ("My-Header1", "value1")], EMPTY);
        assert_eq!(s.string_to_sign, sts("9368318c2967cf6de74404b30c65a91e8f6253e0a8659d6d5319f1a812f87d65"));
        assert_eq!(s.signature, "c5410059b04c1ee005303aed430f6e6645f61f4dc9e1461ec8f8916fdf18852c");
    }

    /// The suite's signed-body case: `x-amz-content-sha256` signed, as S3 requires.
    #[test]
    fn post_x_www_form_urlencoded_signed_body() {
        let body_hash = sha256_hex(b"Param1=value1");
        assert_eq!(body_hash, "9095672bbd1f56dfc5b65f3e153adc8731a4a654192329106275f4c7b24d0b6e");
        let s = run(
            "POST",
            "/",
            &[],
            &[
                ("Content-Type", "application/x-www-form-urlencoded"),
                ("Host", "example.amazonaws.com"),
                ("Content-Length", "13"),
                ("X-Amz-Content-Sha256", &body_hash),
            ],
            &body_hash,
        );
        assert_eq!(
            s.canonical_request,
            format!(
                "POST\n/\n\ncontent-length:13\ncontent-type:application/x-www-form-urlencoded\n\
                 host:example.amazonaws.com\nx-amz-content-sha256:{body_hash}\nx-amz-date:{DATE}\n\n\
                 content-length;content-type;host;x-amz-content-sha256;x-amz-date\n{body_hash}"
            )
        );
        assert_eq!(s.string_to_sign, sts("b1edd1d03544c25390e32085d55b57acc9a3961bb59415ff86c45c3d89d16cfb"));
        assert_eq!(s.signature, "d3875051da38690788ef43de4db0d8f280229d82040bfac253562e56c3f20e0b");
    }

    #[test]
    fn date_format() {
        assert_eq!(amz_date(1_440_938_160), DATE);
    }

    #[test]
    fn secrets_stay_out_of_debug() {
        assert!(!format!("{:?}", creds()).contains("EXAMPLEKEY"));
    }
}
