//! Just enough of S3 (SigV4) for backups: multipart uploads that the daemon
//! sends straight to the bucket through presigned part URLs.

use anyhow::{anyhow, bail, Result};
use chrono::Utc;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

use crate::api::client::common::{env_bool, env_value};
use crate::state::AppState;

pub struct S3 {
    region: String,
    key: String,
    secret: String,
    pub bucket: String,
    endpoint: Option<String>,
    path_style: bool,
    pub storage_class: Option<String>,
}

fn encode(s: &str, keep_slash: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b'/' if keep_slash => out.push('/'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn hmac(key: &[u8], data: &str) -> Vec<u8> {
    let mut m = Hmac::<Sha256>::new_from_slice(key).expect("hmac key");
    m.update(data.as_bytes());
    m.finalize().into_bytes().to_vec()
}

fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Text of every `<tag>...</tag>` in a small XML document.
fn xml_values(doc: &str, tag: &str) -> Vec<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let mut out = Vec::new();
    let mut rest = doc;
    while let Some(i) = rest.find(&open) {
        let after = &rest[i + open.len()..];
        let Some(j) = after.find(&close) else { break };
        out.push(
            after[..j]
                .replace("&quot;", "\"")
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&amp;", "&"),
        );
        rest = &after[j + close.len()..];
    }
    out
}

impl S3 {
    /// The backup disk from Pterodactyl's `config/backups.php` environment keys.
    pub fn from_env(state: &AppState) -> Result<S3> {
        let get = |k: &str| env_value(state, k);
        Ok(S3 {
            region: get("AWS_DEFAULT_REGION").unwrap_or_else(|| "us-east-1".into()),
            key: get("AWS_ACCESS_KEY_ID").unwrap_or_default(),
            secret: get("AWS_SECRET_ACCESS_KEY").unwrap_or_default(),
            bucket: get("AWS_BACKUPS_BUCKET")
                .ok_or_else(|| anyhow!("AWS_BACKUPS_BUCKET is not set"))?,
            endpoint: get("AWS_ENDPOINT"),
            path_style: env_bool(state, "AWS_USE_PATH_STYLE_ENDPOINT", false),
            storage_class: get("AWS_BACKUPS_STORAGE_CLASS"),
        })
    }

    /// (`scheme://host`, URL path of the object).
    fn locate(&self, object: &str) -> (String, String) {
        let (scheme, host) = match &self.endpoint {
            Some(e) => {
                let e = e.trim_end_matches('/');
                match e.split_once("://") {
                    Some((s, h)) => (s.to_string(), h.to_string()),
                    None => ("https".to_string(), e.to_string()),
                }
            }
            None => (
                "https".to_string(),
                format!("s3.{}.amazonaws.com", self.region),
            ),
        };
        if self.path_style {
            (
                format!("{scheme}://{host}"),
                format!("/{}/{}", self.bucket, object),
            )
        } else {
            (
                format!("{scheme}://{}.{host}", self.bucket),
                format!("/{object}"),
            )
        }
    }

    fn signing_key(&self, date: &str) -> Vec<u8> {
        let k = hmac(format!("AWS4{}", self.secret).as_bytes(), date);
        let k = hmac(&k, &self.region);
        let k = hmac(&k, "s3");
        hmac(&k, "aws4_request")
    }

    fn canonical_query(params: &[(String, String)]) -> String {
        let mut enc: Vec<(String, String)> = params
            .iter()
            .map(|(k, v)| (encode(k, false), encode(v, false)))
            .collect();
        enc.sort();
        enc.iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("&")
    }

    /// A presigned URL (query-string SigV4) for `method` on an object.
    pub fn presign(
        &self,
        method: &str,
        object: &str,
        extra: &[(&str, String)],
        expires_secs: i64,
    ) -> String {
        let (base, path) = self.locate(object);
        let host = base
            .split_once("://")
            .map(|(_, h)| h)
            .unwrap_or(&base)
            .to_string();
        let now = Utc::now();
        let date = now.format("%Y%m%d").to_string();
        let stamp = now.format("%Y%m%dT%H%M%SZ").to_string();
        let scope = format!("{date}/{}/s3/aws4_request", self.region);
        let mut params: Vec<(String, String)> = extra
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect();
        params.push(("X-Amz-Algorithm".into(), "AWS4-HMAC-SHA256".into()));
        params.push(("X-Amz-Credential".into(), format!("{}/{scope}", self.key)));
        params.push(("X-Amz-Date".into(), stamp.clone()));
        params.push(("X-Amz-Expires".into(), expires_secs.to_string()));
        params.push(("X-Amz-SignedHeaders".into(), "host".into()));
        let query = Self::canonical_query(&params);
        let path = encode(&path, true);
        let canonical = format!("{method}\n{path}\n{query}\nhost:{host}\n\nhost\nUNSIGNED-PAYLOAD");
        let to_sign = format!(
            "AWS4-HMAC-SHA256\n{stamp}\n{scope}\n{}",
            sha256_hex(canonical.as_bytes())
        );
        let sig = hex::encode(hmac(&self.signing_key(&date), &to_sign));
        format!("{base}{path}?{query}&X-Amz-Signature={sig}")
    }

    /// A header-signed request; returns the response body on success.
    async fn send(
        &self,
        http: &reqwest::Client,
        method: reqwest::Method,
        object: &str,
        query: &[(&str, String)],
        headers: &[(&str, String)],
        body: Vec<u8>,
    ) -> Result<String> {
        let (base, path) = self.locate(object);
        let host = base
            .split_once("://")
            .map(|(_, h)| h)
            .unwrap_or(&base)
            .to_string();
        let now = Utc::now();
        let date = now.format("%Y%m%d").to_string();
        let stamp = now.format("%Y%m%dT%H%M%SZ").to_string();
        let scope = format!("{date}/{}/s3/aws4_request", self.region);
        let payload_hash = sha256_hex(&body);
        let params: Vec<(String, String)> = query
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect();
        let canonical_query = Self::canonical_query(&params);
        let mut hdrs: Vec<(String, String)> = headers
            .iter()
            .map(|(k, v)| (k.to_ascii_lowercase(), v.trim().to_string()))
            .collect();
        hdrs.push(("host".into(), host.clone()));
        hdrs.push(("x-amz-content-sha256".into(), payload_hash.clone()));
        hdrs.push(("x-amz-date".into(), stamp.clone()));
        hdrs.sort();
        let canonical_headers: String = hdrs.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();
        let signed: String = hdrs
            .iter()
            .map(|(k, _)| k.as_str())
            .collect::<Vec<_>>()
            .join(";");
        let path = encode(&path, true);
        let canonical = format!(
            "{}\n{path}\n{canonical_query}\n{canonical_headers}\n{signed}\n{payload_hash}",
            method.as_str()
        );
        let to_sign = format!(
            "AWS4-HMAC-SHA256\n{stamp}\n{scope}\n{}",
            sha256_hex(canonical.as_bytes())
        );
        let sig = hex::encode(hmac(&self.signing_key(&date), &to_sign));
        let url = if canonical_query.is_empty() {
            format!("{base}{path}")
        } else {
            format!("{base}{path}?{canonical_query}")
        };
        let mut rb = http.request(method, url).header(
            "Authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed}, Signature={sig}",
                self.key
            ),
        );
        for (k, v) in &hdrs {
            if k != "host" {
                rb = rb.header(k.as_str(), v.as_str());
            }
        }
        let resp = rb.body(body).send().await?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            bail!(
                "S3 request failed with {status}: {}",
                text.chars().take(300).collect::<String>()
            );
        }
        Ok(text)
    }

    pub async fn create_multipart(&self, http: &reqwest::Client, object: &str) -> Result<String> {
        let mut headers = vec![("content-type", "application/x-gzip".to_string())];
        if let Some(class) = &self.storage_class {
            headers.push(("x-amz-storage-class", class.clone()));
        }
        let body = self
            .send(
                http,
                reqwest::Method::POST,
                object,
                &[("uploads", String::new())],
                &headers,
                vec![],
            )
            .await?;
        xml_values(&body, "UploadId")
            .into_iter()
            .next()
            .ok_or_else(|| anyhow!("S3 did not return an UploadId"))
    }

    pub async fn list_parts(
        &self,
        http: &reqwest::Client,
        object: &str,
        upload_id: &str,
    ) -> Result<Vec<(String, u64)>> {
        let body = self
            .send(
                http,
                reqwest::Method::GET,
                object,
                &[("uploadId", upload_id.to_string())],
                &[],
                vec![],
            )
            .await?;
        let etags = xml_values(&body, "ETag");
        let numbers = xml_values(&body, "PartNumber");
        Ok(etags
            .into_iter()
            .zip(numbers)
            .map(|(e, n)| (e, n.parse().unwrap_or(0)))
            .collect())
    }

    pub async fn complete_multipart(
        &self,
        http: &reqwest::Client,
        object: &str,
        upload_id: &str,
        parts: &[(String, u64)],
    ) -> Result<()> {
        let mut xml = String::from("<CompleteMultipartUpload>");
        for (etag, number) in parts {
            xml.push_str(&format!(
                "<Part><ETag>{}</ETag><PartNumber>{number}</PartNumber></Part>",
                xml_escape(etag)
            ));
        }
        xml.push_str("</CompleteMultipartUpload>");
        self.send(
            http,
            reqwest::Method::POST,
            object,
            &[("uploadId", upload_id.to_string())],
            &[("content-type", "application/xml".into())],
            xml.into_bytes(),
        )
        .await?;
        Ok(())
    }

    pub async fn abort_multipart(
        &self,
        http: &reqwest::Client,
        object: &str,
        upload_id: &str,
    ) -> Result<()> {
        self.send(
            http,
            reqwest::Method::DELETE,
            object,
            &[("uploadId", upload_id.to_string())],
            &[],
            vec![],
        )
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xml_parsing() {
        let doc = "<InitiateMultipartUploadResult><Bucket>b</Bucket><UploadId>abc&amp;1</UploadId></InitiateMultipartUploadResult>";
        assert_eq!(xml_values(doc, "UploadId"), vec!["abc&1".to_string()]);
    }

    #[test]
    fn presigned_part_url_shape() {
        let s3 = S3 {
            region: "us-east-1".into(),
            key: "AK".into(),
            secret: "SK".into(),
            bucket: "backups".into(),
            endpoint: Some("http://127.0.0.1:9000".into()),
            path_style: true,
            storage_class: None,
        };
        let url = s3.presign(
            "PUT",
            "srv/b.tar.gz",
            &[("partNumber", "1".into()), ("uploadId", "u1".into())],
            3600,
        );
        assert!(url.starts_with(
            "http://127.0.0.1:9000/backups/srv/b.tar.gz?X-Amz-Algorithm=AWS4-HMAC-SHA256"
        ));
        assert!(url.contains("&partNumber=1&uploadId=u1&X-Amz-Signature="));
    }
}
