//! S3-compatible object storage (Amazon S3, Backblaze B2, Cloudflare R2, MinIO, ...)
//! over the REST API with SigV4 signing.
//!
//! Paths are `/bucket/key`. The root lists the buckets; "folders" are key prefixes
//! (`ListObjectsV2` with delimiter `/`) and empty folders are zero-byte `prefix/` objects.

use anyhow::{anyhow, bail, Context as _};
use bytes::Bytes;
use futures_util::stream::{FuturesUnordered, StreamExt};
use parking_lot::Mutex;
use reqwest::{Method, StatusCode};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::sigv4::{self, Credentials, EMPTY_SHA256};
use super::{tls, Caps, DynRead, DynWrite, Entry, NotFound, Progress, RemoteFs};

/// Objects up to this size are uploaded with one PUT, larger ones in parts of this size.
const PART_SIZE: u64 = 8 * 1024 * 1024;
const MAX_PARTS: u64 = 10_000;
/// Safety limit for huge flat "folders".
const MAX_LIST_PAGES: usize = 100;

#[derive(Clone, Debug)]
pub struct S3Config {
    /// `https://host[:port]`.
    pub endpoint: String,
    pub require_hybrid_tls: bool,
    pub region: String,
    pub access_key: String,
    pub secret_key: String,
    /// Bucket opened at start (empty = bucket list).
    pub bucket: String,
    pub path_style: bool,
    /// Amazon endpoint derived from the region: buckets in other regions are
    /// reached through their own regional endpoint.
    pub aws: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Endpoint {
    https: bool,
    host: String,
    port: Option<u16>,
}

fn parse_endpoint(url: &str) -> anyhow::Result<Endpoint> {
    let url = url.trim().trim_end_matches('/');
    let (https, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("http://") {
        (false, r)
    } else if url.contains("://") {
        bail!("unsupported endpoint URL \"{url}\" (use https://host)");
    } else {
        (true, url)
    };
    let authority = rest.split('/').next().unwrap_or("");
    if rest.len() > authority.len() {
        bail!("the endpoint URL must not contain a path: \"{url}\"");
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) if !h.ends_with(']') || authority.starts_with('[') => match p.parse::<u16>() {
            Ok(p) => (h.to_owned(), Some(p)),
            Err(_) if authority.starts_with('[') && authority.ends_with(']') => (authority.to_owned(), None),
            Err(_) => bail!("invalid port in endpoint \"{url}\""),
        },
        _ => (authority.to_owned(), None),
    };
    if host.is_empty() {
        bail!("missing host in endpoint \"{url}\"");
    }
    let default = if https { 443 } else { 80 };
    Ok(Endpoint {
        https,
        host: host.to_ascii_lowercase(),
        port: port.filter(|p| *p != default),
    })
}

impl Endpoint {
    fn authority(&self, host: &str) -> String {
        match self.port {
            Some(p) => format!("{host}:{p}"),
            None => host.to_owned(),
        }
    }
}

// --------------------------------------------------------------------------
// XML

#[derive(Debug, Default)]
pub struct XmlNode {
    pub name: String,
    pub text: String,
    pub children: Vec<XmlNode>,
}

impl XmlNode {
    pub fn child(&self, name: &str) -> Option<&XmlNode> {
        self.children.iter().find(|c| c.name == name)
    }

    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a XmlNode> + 'a {
        self.children.iter().filter(move |c| c.name == name)
    }

    pub fn text_of(&self, name: &str) -> Option<&str> {
        self.child(name).map(|c| c.text.as_str())
    }
}

/// Parse a small XML document into a tree (namespaces dropped, entities resolved).
pub fn parse_xml(xml: &str) -> anyhow::Result<XmlNode> {
    use quick_xml::events::Event;
    let mut reader = quick_xml::Reader::from_str(xml);
    let mut stack: Vec<XmlNode> = Vec::new();
    let name_of = |n: &[u8]| String::from_utf8_lossy(n).into_owned();
    loop {
        match reader.read_event().context("invalid XML")? {
            Event::Start(e) => stack.push(XmlNode {
                name: name_of(e.local_name().as_ref()),
                ..Default::default()
            }),
            Event::Empty(e) => {
                let node = XmlNode {
                    name: name_of(e.local_name().as_ref()),
                    ..Default::default()
                };
                match stack.last_mut() {
                    Some(parent) => parent.children.push(node),
                    None => return Ok(node),
                }
            }
            Event::Text(t) => {
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(&t.decode()?);
                }
            }
            Event::CData(t) => {
                if let Some(top) = stack.last_mut() {
                    // Escaped so that the final unescape restores it unchanged.
                    top.text.push_str(&quick_xml::escape::escape(t.decode()?.into_owned()));
                }
            }
            Event::GeneralRef(r) => {
                if let Some(top) = stack.last_mut() {
                    top.text.push('&');
                    top.text.push_str(&r.decode()?);
                    top.text.push(';');
                }
            }
            Event::End(_) => {
                let mut node = stack.pop().ok_or_else(|| anyhow!("invalid XML"))?;
                node.text = quick_xml::escape::unescape(&node.text)
                    .map(|t| t.into_owned())
                    .unwrap_or(node.text);
                match stack.last_mut() {
                    Some(parent) => parent.children.push(node),
                    None => return Ok(node),
                }
            }
            Event::Eof => bail!("unexpected end of XML"),
            _ => {}
        }
    }
}

fn parse_time(s: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(s.trim()).ok().map(|d| d.timestamp())
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct ObjectInfo {
    pub key: String,
    pub size: u64,
    pub mtime: Option<i64>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct ListPage {
    pub prefixes: Vec<String>,
    pub objects: Vec<ObjectInfo>,
    pub next_token: Option<String>,
}

pub fn parse_list_buckets(xml: &str) -> anyhow::Result<Vec<(String, Option<i64>)>> {
    let root = parse_xml(xml)?;
    if root.name != "ListAllMyBucketsResult" {
        bail!("unexpected S3 response <{}>", root.name);
    }
    Ok(root
        .child("Buckets")
        .map(|b| {
            b.all("Bucket")
                .filter_map(|b| Some((b.text_of("Name")?.to_owned(), b.text_of("CreationDate").and_then(parse_time))))
                .collect()
        })
        .unwrap_or_default())
}

pub fn parse_list_objects(xml: &str) -> anyhow::Result<ListPage> {
    let root = parse_xml(xml)?;
    if root.name != "ListBucketResult" {
        bail!("unexpected S3 response <{}>", root.name);
    }
    let truncated = root.text_of("IsTruncated").is_some_and(|t| t.trim() == "true");
    Ok(ListPage {
        prefixes: root
            .all("CommonPrefixes")
            .filter_map(|p| p.text_of("Prefix").map(str::to_owned))
            .collect(),
        objects: root
            .all("Contents")
            .filter_map(|c| {
                Some(ObjectInfo {
                    key: c.text_of("Key")?.to_owned(),
                    size: c.text_of("Size").and_then(|s| s.trim().parse().ok()).unwrap_or(0),
                    mtime: c.text_of("LastModified").and_then(parse_time),
                })
            })
            .collect(),
        next_token: root
            .text_of("NextContinuationToken")
            .filter(|t| truncated && !t.is_empty())
            .map(str::to_owned),
    })
}

#[derive(Debug, Default)]
pub struct S3Error {
    pub code: String,
    pub message: String,
    pub region: Option<String>,
}

pub fn parse_error(xml: &str) -> Option<S3Error> {
    let root = parse_xml(xml).ok()?;
    if root.name != "Error" {
        return None;
    }
    Some(S3Error {
        code: root.text_of("Code").unwrap_or_default().to_owned(),
        message: root.text_of("Message").unwrap_or_default().to_owned(),
        region: root.text_of("Region").map(str::to_owned),
    })
}

/// Split `/bucket/key/parts` into the bucket and the key (without leading slash).
pub fn split_path(path: &str) -> (Option<&str>, &str) {
    let p = path.trim_start_matches('/');
    if p.is_empty() {
        return (None, "");
    }
    match p.split_once('/') {
        Some((bucket, key)) => (Some(bucket), key.trim_end_matches('/')),
        None => (Some(p), ""),
    }
}

// --------------------------------------------------------------------------
// Client

enum Payload {
    Empty,
    Bytes(Bytes),
    /// Like `Bytes`, but progress is counted as the body is sent.
    Upload(Bytes, Progress, Arc<AtomicU64>),
}

impl Payload {
    fn upload(data: Bytes, progress: &Progress) -> Self {
        Self::Upload(data, progress.clone(), Arc::new(AtomicU64::new(0)))
    }
}

struct Req<'a> {
    method: Method,
    bucket: Option<&'a str>,
    key: &'a str,
    query: Vec<(&'a str, String)>,
    headers: Vec<(String, String)>,
    payload: Payload,
}

impl<'a> Req<'a> {
    fn new(method: Method, bucket: Option<&'a str>, key: &'a str) -> Self {
        Req {
            method,
            bucket,
            key,
            query: Vec::new(),
            headers: Vec::new(),
            payload: Payload::Empty,
        }
    }

    fn query(mut self, k: &'a str, v: impl Into<String>) -> Self {
        self.query.push((k, v.into()));
        self
    }

    fn header(mut self, k: &str, v: impl Into<String>) -> Self {
        self.headers.push((k.to_owned(), v.into()));
        self
    }

    fn body(mut self, payload: Payload) -> Self {
        self.payload = payload;
        self
    }
}

pub struct S3Fs {
    cfg: S3Config,
    endpoint: Endpoint,
    client: reqwest::Client,
    verifier: Arc<tls::Verifier>,
    /// Regions of buckets that live outside the configured region.
    bucket_regions: Mutex<HashMap<String, String>>,
}

fn dns_compatible(bucket: &str) -> bool {
    !bucket.is_empty()
        && !bucket.contains('.')
        && bucket.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

// Enqueueing a future does not poll it. Once a failure is observed, drain
// existing requests without starting a PUT for the first time during cleanup.
async fn queued_part(
    first_failed: &AtomicU32,
    progress: &Progress,
    number: u32,
    put: impl Future<Output = anyhow::Result<String>>,
) -> Option<(u32, anyhow::Result<String>)> {
    if first_failed.load(Ordering::Relaxed) != u32::MAX || progress.cancelled() {
        return None;
    }
    // The serial path checks cancellation after each successful PUT and
    // before starting the next read. Keep that boundary in part order,
    // even when a later PUT has already failed.
    let result = put.await
        .and_then(|tag| progress.check().map(|()| tag))
        .inspect_err(|_| { first_failed.fetch_min(number, Ordering::Relaxed); });
    Some((number, result))
}

impl S3Fs {
    pub fn new(cfg: S3Config) -> anyhow::Result<Self> {
        let endpoint = parse_endpoint(&cfg.endpoint)?;
        let (tls_config, verifier) = tls::client_config(&endpoint.host, endpoint.port.unwrap_or(443), cfg.require_hybrid_tls)?;
        let mut tls_config = Arc::unwrap_or_clone(tls_config);
        tls_config.alpn_protocols = vec![b"http/1.1".to_vec()];
        let client = reqwest::Client::builder()
            .https_only(cfg.require_hybrid_tls)
            .tls_backend_preconfigured(tls_config)
            .connect_timeout(Duration::from_secs(20))
            .read_timeout(Duration::from_secs(120))
            .user_agent(concat!("RustXterm/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(S3Fs {
            cfg,
            endpoint,
            client,
            verifier,
            bucket_regions: Mutex::new(HashMap::new()),
        })
    }

    pub fn verifier(&self) -> &Arc<tls::Verifier> {
        &self.verifier
    }

    pub fn home(&self) -> String {
        let bucket = self.cfg.bucket.trim().trim_matches('/');
        if bucket.is_empty() { "/".into() } else { format!("/{bucket}") }
    }

    fn region_for(&self, bucket: Option<&str>) -> String {
        bucket
            .and_then(|b| self.bucket_regions.lock().get(b).cloned())
            .unwrap_or_else(|| self.cfg.region.clone())
    }

    /// (host header, path) for a request.
    fn locate(&self, bucket: Option<&str>, key: &str, region: &str) -> (String, String) {
        let base_host = if self.cfg.aws && region != self.cfg.region {
            format!("s3.{region}.amazonaws.com")
        } else {
            self.endpoint.host.clone()
        };
        let key = sigv4::uri_encode(key, true);
        match bucket {
            None => (self.endpoint.authority(&base_host), "/".to_owned()),
            Some(b) if !self.cfg.path_style && dns_compatible(b) => {
                (self.endpoint.authority(&format!("{b}.{base_host}")), format!("/{key}"))
            }
            Some(b) => {
                let path = if key.is_empty() {
                    format!("/{}", sigv4::uri_encode(b, false))
                } else {
                    format!("/{}/{key}", sigv4::uri_encode(b, false))
                };
                (self.endpoint.authority(&base_host), path)
            }
        }
    }

    fn build(&self, req: &Req<'_>, region: &str) -> reqwest::RequestBuilder {
        let (host, path) = self.locate(req.bucket, req.key, region);
        let query: Vec<(&str, &str)> = req.query.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let query = sigv4::canonical_query(&query);
        let payload_hash = match &req.payload {
            Payload::Empty => EMPTY_SHA256.to_owned(),
            Payload::Bytes(b) | Payload::Upload(b, ..) => sigv4::sha256_hex(b),
        };
        let amz_date = chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
        let mut headers = req.headers.clone();
        headers.push(("host".into(), host.clone()));
        headers.push(("x-amz-date".into(), amz_date.clone()));
        headers.push(("x-amz-content-sha256".into(), payload_hash.clone()));
        let auth = sigv4::authorization(
            &sigv4::Request {
                method: req.method.as_str(),
                path: &path,
                query: &query,
                headers: &headers,
                payload_hash: &payload_hash,
            },
            &Credentials {
                access_key: &self.cfg.access_key,
                secret_key: &self.cfg.secret_key,
            },
            &amz_date,
            region,
            "s3",
        );
        let scheme = if self.endpoint.https { "https" } else { "http" };
        let url = if query.is_empty() {
            format!("{scheme}://{host}{path}")
        } else {
            format!("{scheme}://{host}{path}?{query}")
        };
        let mut rb = self.client.request(req.method.clone(), url);
        for (k, v) in headers.iter().filter(|(k, _)| k != "host") {
            rb = rb.header(k.as_str(), v.as_str());
        }
        rb = rb.header("authorization", auth);
        match &req.payload {
            Payload::Empty => rb,
            // Some S3 servers require Content-Length even for zero-byte folder markers.
            Payload::Bytes(b) => rb.header("content-length", b.len()).body(b.clone()),
            Payload::Upload(b, progress, sent) => {
                let sent = sent.clone();
                let data = b.clone();
                let len = data.len();
                let chunks = (0..len).step_by(64 * 1024);
                let progress = progress.clone();
                let stream = futures_util::stream::iter(chunks.map(move |start| {
                    if progress.cancelled() {
                        return Err(std::io::Error::other("cancelled"));
                    }
                    // Retries replay the body. Credit only newly sent bytes
                    // without rewinding progress from other parts or files.
                    let end = (start + 64 * 1024).min(len);
                    let offset = end as u64;
                    let previous = sent.fetch_max(offset, Ordering::Relaxed);
                    if previous < offset {
                        progress.add(offset - previous);
                    }
                    Ok(data.slice(start..end))
                }));
                rb.header("content-length", len.to_string()).body(reqwest::Body::wrap_stream(stream))
            }
        }
    }

    /// Send a request; S3 errors become `Err` (404s as [`NotFound`]). A bucket in
    /// another region is retried once against that region, and a request that hit
    /// a kept-alive connection the server had just closed is retried once.
    async fn send(&self, req: Req<'_>) -> anyhow::Result<reqwest::Response> {
        self.send_with_retry(req, || true).await
    }

    async fn send_with_retry(&self, req: Req<'_>, can_retry: impl Fn() -> bool) -> anyhow::Result<reqwest::Response> {
        let retry = || can_retry() && !matches!(&req.payload, Payload::Upload(_, p, _) if p.cancelled());
        let mut region = self.region_for(req.bucket);
        let (mut region_retried, mut conn_retried) = (false, false);
        loop {
            let resp = match self.build(&req, &region).send().await {
                Ok(resp) => resp,
                Err(e) if !conn_retried && is_stale_connection(&e) && retry() => {
                    conn_retried = true;
                    continue;
                }
                Err(e) => return Err(describe_reqwest(e)),
            };
            let status = resp.status();
            if status.is_success() {
                return Ok(resp);
            }
            let header_region = resp
                .headers()
                .get("x-amz-bucket-region")
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            let body = resp.text().await.unwrap_or_default();
            let err = parse_error(&body);
            let new_region = header_region.or_else(|| err.as_ref().and_then(|e| e.region.clone()));
            if let (false, Some(bucket), Some(r)) = (region_retried, req.bucket, new_region.filter(|r| *r != region))
                && matches!(status.as_u16(), 301 | 307 | 400)
                && retry()
            {
                self.bucket_regions.lock().insert(bucket.to_owned(), r.clone());
                region = r;
                region_retried = true;
                continue;
            }
            return Err(s3_error(status, err, &req));
        }
    }

    async fn list_buckets(&self) -> anyhow::Result<Vec<Entry>> {
        let resp = self.send(Req::new(Method::GET, None, "")).await?;
        let xml = resp.text().await?;
        Ok(parse_list_buckets(&xml)?
            .into_iter()
            .map(|(name, mtime)| Entry {
                name,
                is_dir: true,
                mtime,
                ..Default::default()
            })
            .collect())
    }

    async fn list_page(&self, bucket: &str, prefix: &str, token: Option<&str>, max_keys: Option<u32>) -> anyhow::Result<ListPage> {
        let mut req = Req::new(Method::GET, Some(bucket), "")
            .query("list-type", "2")
            .query("prefix", prefix)
            .query("delimiter", "/");
        if let Some(t) = token {
            req = req.query("continuation-token", t);
        }
        if let Some(m) = max_keys {
            req = req.query("max-keys", m.to_string());
        }
        let xml = self.send(req).await?.text().await?;
        parse_list_objects(&xml)
    }

    async fn put_bytes(&self, bucket: &str, key: &str, data: Bytes, progress: Option<&Progress>) -> anyhow::Result<()> {
        let payload = match progress {
            Some(p) => Payload::upload(data, p),
            None => Payload::Bytes(data),
        };
        self.send(Req::new(Method::PUT, Some(bucket), key).body(payload)).await?;
        Ok(())
    }

    async fn upload_part(&self, req: Req<'_>, number: u32, first_failed: &AtomicU32) -> anyhow::Result<String> {
        // Drain requests already in flight but never replay a part after
        // an earlier failure. Earlier parts can still determine the error.
        let response = self.send_with_retry(req, || number < first_failed.load(Ordering::Relaxed)).await?;
        let etag = response.headers().get("etag").and_then(|v| v.to_str().ok())
            .with_context(|| format!("S3 did not return an ETag for part {number}"))?;
        Ok(etag.to_owned())
    }

    async fn multipart_upload(&self, bucket: &str, key: &str, src: DynRead<'_>, size: u64, progress: &Progress) -> anyhow::Result<()> {
        let part_size = PART_SIZE.max(size.div_ceil(MAX_PARTS));
        let xml = self
            .send(Req::new(Method::POST, Some(bucket), key).query("uploads", ""))
            .await?
            .text()
            .await?;
        let root = parse_xml(&xml)?;
        let upload_id = root
            .text_of("UploadId")
            .filter(|u| !u.is_empty())
            .ok_or_else(|| anyhow!("S3 did not return an upload id"))?
            .to_owned();
        let result: anyhow::Result<()> = async {
            // Keep at most two standard parts in flight per object. For
            // unusually large objects avoid multiplying the bigger part size.
            let depth = (2 * PART_SIZE / part_size).max(1) as usize;
            let first_failed = AtomicU32::new(u32::MAX);
            let mut pending = FuturesUnordered::new();
            let mut etags = Vec::new();
            let mut part_error = None;
            let mut record = |part: Option<(u32, anyhow::Result<String>)>| {
                let Some((number, result)) = part else { return false };
                match result {
                    Ok(tag) => etags.push((number, tag)),
                    Err(e) if part_error.as_ref().is_none_or(|(n, _)| number < *n) => part_error = Some((number, e)),
                    Err(_) => (),
                }
                part_error.is_none()
            };
            let mut number = 1u32;
            let source: anyhow::Result<()> = async {
                'parts: loop {
                    if pending.len() == depth && !record(pending.next().await.unwrap()) {
                        break;
                    }
                    progress.check()?;
                    let mut buf = vec![0u8; part_size as usize];
                    let mut filled = 0;
                    while filled < buf.len() {
                        progress.check()?;
                        // Start earlier PUTs even when the source blocks. Handle
                        // a ready failure before admitting another part.
                        tokio::select! {
                            biased;
                            Some(part) = pending.next(), if !pending.is_empty() => {
                                if !record(part) {
                                    break 'parts;
                                }
                            }
                            read = src.read(&mut buf[filled..]) => {
                                let n = read?;
                                progress.check()?;
                                if n == 0 {
                                    break;
                                }
                                filled += n;
                            }
                        }
                    }
                    if filled == 0 && number > 1 {
                        break;
                    }
                    buf.truncate(filled);
                    let req = Req::new(Method::PUT, Some(bucket), key)
                        .query("partNumber", number.to_string())
                        .query("uploadId", upload_id.clone())
                        .body(Payload::upload(Bytes::from(buf), progress));
                    progress.check()?;
                    let put = self.upload_part(req, number, &first_failed);
                    pending.push(queued_part(&first_failed, progress, number, put));
                    number += 1;
                    if filled < part_size as usize {
                        break;
                    }
                }
                Ok(())
            }.await;
            if source.is_err() {
                first_failed.fetch_min(number, Ordering::Relaxed);
            }
            // Drain every submitted PUT before aborting. The lowest numbered
            // failing part precedes any read error from a later part.
            while let Some(part) = pending.next().await {
                record(part);
            }
            if let Some((_, error)) = part_error {
                return Err(error);
            }
            source?;
            progress.check()?;
            etags.sort_unstable_by_key(|(n, _)| *n);
            let mut body = String::from("<CompleteMultipartUpload>");
            for (n, etag) in &etags {
                body.push_str(&format!(
                    "<Part><PartNumber>{n}</PartNumber><ETag>{}</ETag></Part>",
                    quick_xml::escape::escape(etag.as_str())
                ));
            }
            body.push_str("</CompleteMultipartUpload>");
            let resp = self
                .send(
                    Req::new(Method::POST, Some(bucket), key)
                        .query("uploadId", upload_id.clone())
                        .body(Payload::Bytes(Bytes::from(body))),
                )
                .await?;
            // Errors can arrive inside a 200 response.
            let text = resp.text().await?;
            if let Some(e) = parse_error(&text) {
                bail!("S3 error {}: {}", e.code, e.message);
            }
            Ok(())
        }
        .await;
        if result.is_err() {
            let _ = self
                .send(Req::new(Method::DELETE, Some(bucket), key).query("uploadId", upload_id.clone()))
                .await;
        }
        result
    }

    async fn head_object(&self, bucket: &str, key: &str) -> anyhow::Result<bool> {
        match self.send(Req::new(Method::HEAD, Some(bucket), key)).await {
            Ok(_) => Ok(true),
            Err(e) if super::is_not_found(&e) => Ok(false),
            Err(e) => Err(e),
        }
    }
}

/// The connection was reset or closed under the request (typically a pooled
/// keep-alive connection the server had just dropped), as opposed to a refused
/// connection, a timeout or a TLS failure.
fn is_stale_connection(e: &reqwest::Error) -> bool {
    if e.is_timeout() || e.is_builder() || e.is_status() {
        return false;
    }
    let mut source = std::error::Error::source(e);
    while let Some(s) = source {
        if let Some(io) = s.downcast_ref::<std::io::Error>()
            && matches!(
                io.kind(),
                std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::ConnectionAborted
                    | std::io::ErrorKind::BrokenPipe
                    | std::io::ErrorKind::UnexpectedEof
            ) {
                return true;
            }
        if s.to_string().contains("connection closed before message completed") {
            return true;
        }
        source = s.source();
    }
    false
}

fn describe_reqwest(e: reqwest::Error) -> anyhow::Error {
    // The innermost cause (e.g. the TLS error) is the useful part.
    let mut msg = e.to_string();
    let mut source = std::error::Error::source(&e);
    while let Some(s) = source {
        msg = format!("{msg}: {s}");
        source = s.source();
    }
    anyhow!(msg)
}

fn s3_error(status: StatusCode, err: Option<S3Error>, req: &Req<'_>) -> anyhow::Error {
    let what = match req.bucket {
        Some(b) if req.key.is_empty() => format!("/{b}"),
        Some(b) => format!("/{b}/{}", req.key),
        None => "/".to_owned(),
    };
    if status == StatusCode::NOT_FOUND && err.as_ref().is_none_or(|e| e.code != "NoSuchUpload") {
        let detail = err.map(|e| format!(" ({})", e.code)).unwrap_or_default();
        return anyhow::Error::new(NotFound(format!("{what}{detail}")));
    }
    match err {
        Some(e) if !e.message.is_empty() => anyhow!("{}: {} ({})", e.code, e.message, status),
        Some(e) if !e.code.is_empty() => anyhow!("{} ({status})", e.code),
        _ => match status.as_u16() {
            403 => anyhow!("Access denied ({status})"),
            _ => anyhow!("S3 request failed: {status}"),
        },
    }
}

#[async_trait::async_trait]
impl RemoteFs for S3Fs {
    fn protocol(&self) -> &'static str {
        "S3"
    }

    fn caps(&self) -> Caps {
        Caps {
            rename_files: true,
            rename_dirs: false,
            ownership: false,
        }
    }

    fn check_remove(&self, path: &str) -> anyhow::Result<()> {
        match split_path(path) {
            (None, _) | (Some(_), "") => bail!("Deleting a whole bucket is not supported"),
            _ => Ok(()),
        }
    }

    async fn canonicalize(&self, path: &str) -> anyhow::Result<String> {
        Ok(super::resolve("/", path))
    }

    async fn list(&self, dir: &str) -> anyhow::Result<Vec<Entry>> {
        let (bucket, key) = split_path(dir);
        let Some(bucket) = bucket else {
            return match self.list_buckets().await {
                Ok(list) => Ok(list),
                // Keys limited to one bucket usually may not list buckets.
                Err(_) if !self.cfg.bucket.trim().is_empty() => Ok(vec![Entry {
                    name: self.cfg.bucket.trim().to_owned(),
                    is_dir: true,
                    ..Default::default()
                }]),
                Err(e) => Err(e.context("listing buckets")),
            };
        };
        let prefix = if key.is_empty() { String::new() } else { format!("{key}/") };
        let mut entries = Vec::new();
        let mut token: Option<String> = None;
        for _ in 0..MAX_LIST_PAGES {
            let page = self.list_page(bucket, &prefix, token.as_deref(), None).await?;
            for p in &page.prefixes {
                let name = p.strip_prefix(&prefix).unwrap_or(p).trim_end_matches('/');
                if !name.is_empty() {
                    entries.push(Entry {
                        name: name.to_owned(),
                        is_dir: true,
                        ..Default::default()
                    });
                }
            }
            for o in page.objects {
                let name = o.key.strip_prefix(&prefix).unwrap_or(&o.key);
                // Skip the folder's own marker object.
                if name.is_empty() || name.contains('/') {
                    continue;
                }
                entries.push(Entry {
                    name: name.to_owned(),
                    size: o.size,
                    mtime: o.mtime,
                    ..Default::default()
                });
            }
            token = page.next_token;
            if token.is_none() {
                break;
            }
        }
        Ok(entries)
    }

    async fn exists(&self, path: &str) -> anyhow::Result<bool> {
        match split_path(path) {
            (None, _) => Ok(true),
            (Some(bucket), "") => match self.send(Req::new(Method::HEAD, Some(bucket), "")).await {
                Ok(_) => Ok(true),
                Err(e) if super::is_not_found(&e) => Ok(false),
                Err(e) => Err(e),
            },
            (Some(bucket), key) => {
                if self.head_object(bucket, key).await? {
                    return Ok(true);
                }
                let page = self.list_page(bucket, &format!("{key}/"), None, Some(1)).await?;
                Ok(!page.objects.is_empty() || !page.prefixes.is_empty())
            }
        }
    }

    async fn read(&self, path: &str, dst: DynWrite<'_>, progress: &Progress) -> anyhow::Result<()> {
        let (Some(bucket), key) = split_path(path) else {
            bail!("not a file: {path}");
        };
        if key.is_empty() {
            bail!("not a file: {path}");
        }
        let mut resp = self.send(Req::new(Method::GET, Some(bucket), key)).await?;
        while let Some(chunk) = resp.chunk().await.map_err(describe_reqwest)? {
            progress.check()?;
            dst.write_all(&chunk).await?;
            progress.add(chunk.len() as u64);
        }
        Ok(())
    }

    async fn write(&self, path: &str, src: DynRead<'_>, size: u64, progress: &Progress) -> anyhow::Result<()> {
        let (Some(bucket), key) = split_path(path) else {
            bail!("Open a bucket first: files cannot be stored at the top level");
        };
        if key.is_empty() {
            bail!("Open a bucket first: files cannot be stored at the top level");
        }
        if size <= PART_SIZE {
            let mut data = Vec::with_capacity(size as usize);
            (&mut *src).take(PART_SIZE + 1).read_to_end(&mut data).await?;
            if data.len() as u64 <= PART_SIZE {
                progress.check()?;
                return self.put_bytes(bucket, key, Bytes::from(data), Some(progress)).await;
            }
            // The file grew: upload what was read plus the rest in parts.
            let mut chained = (&data[..]).chain(&mut *src);
            return self.multipart_upload(bucket, key, &mut chained, size, progress).await;
        }
        self.multipart_upload(bucket, key, src, size, progress).await
    }

    async fn mkdir(&self, path: &str) -> anyhow::Result<()> {
        match split_path(path) {
            (None, _) => bail!("invalid folder name"),
            (Some(bucket), "") => {
                let mut req = Req::new(Method::PUT, Some(bucket), "");
                let region = self.cfg.region.clone();
                if self.cfg.aws && region != "us-east-1" {
                    let body = format!(
                        "<CreateBucketConfiguration xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"><LocationConstraint>{region}</LocationConstraint></CreateBucketConfiguration>"
                    );
                    req = req.body(Payload::Bytes(Bytes::from(body)));
                }
                self.send(req).await.context("creating the bucket")?;
                Ok(())
            }
            (Some(bucket), key) => self.put_bytes(bucket, &format!("{key}/"), Bytes::new(), None).await,
        }
    }

    async fn remove_file(&self, path: &str) -> anyhow::Result<()> {
        self.check_remove(path)?;
        let (Some(bucket), key) = split_path(path) else { unreachable!() };
        self.send(Req::new(Method::DELETE, Some(bucket), key)).await?;
        Ok(())
    }

    async fn remove_dir(&self, path: &str) -> anyhow::Result<()> {
        self.check_remove(path)?;
        let (Some(bucket), key) = split_path(path) else { unreachable!() };
        // Folders only exist as their marker object (if any).
        match self.send(Req::new(Method::DELETE, Some(bucket), &format!("{key}/"))).await {
            Err(e) if !super::is_not_found(&e) => Err(e),
            _ => Ok(()),
        }
    }

    async fn rename(&self, from: &str, to: &str) -> anyhow::Result<()> {
        let (Some(fb), fk) = split_path(from) else { bail!("cannot rename buckets") };
        let (Some(tb), tk) = split_path(to) else { bail!("invalid target name") };
        if fk.is_empty() || tk.is_empty() {
            bail!("Buckets cannot be renamed");
        }
        // S3 has no rename: copy, then delete the original.
        let source = format!("/{}/{}", sigv4::uri_encode(fb, false), sigv4::uri_encode(fk, true));
        let resp = self
            .send(Req::new(Method::PUT, Some(tb), tk).header("x-amz-copy-source", source))
            .await?;
        let text = resp.text().await?;
        if let Some(e) = parse_error(&text) {
            bail!("copy failed: {}: {}", e.code, e.message);
        }
        self.send(Req::new(Method::DELETE, Some(fb), fk)).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_buckets_xml() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<ListAllMyBucketsResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/">
  <Owner><ID>abc</ID><DisplayName>me</DisplayName></Owner>
  <Buckets>
    <Bucket><Name>photos</Name><CreationDate>2023-01-02T03:04:05.000Z</CreationDate></Bucket>
    <Bucket><Name>a&amp;b</Name><CreationDate>2024-05-06T07:08:09Z</CreationDate></Bucket>
  </Buckets>
</ListAllMyBucketsResult>"#;
        let buckets = parse_list_buckets(xml).unwrap();
        assert_eq!(buckets.len(), 2);
        assert_eq!(buckets[0].0, "photos");
        assert_eq!(buckets[0].1, Some(1672628645));
        assert_eq!(buckets[1].0, "a&b");
    }

    #[test]
    fn list_objects_xml() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<ListBucketResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/">
  <Name>bucket</Name><Prefix>docs/</Prefix><KeyCount>4</KeyCount><MaxKeys>1000</MaxKeys>
  <Delimiter>/</Delimiter><IsTruncated>true</IsTruncated>
  <NextContinuationToken>1ueGcxLPRx1Tr/XYExHnhbYLgveDs2J/wm36Hy4vbOwM=</NextContinuationToken>
  <Contents><Key>docs/</Key><LastModified>2023-01-01T00:00:00.000Z</LastModified><ETag>"x"</ETag><Size>0</Size><StorageClass>STANDARD</StorageClass></Contents>
  <Contents><Key>docs/report &lt;final&gt;.pdf</Key><LastModified>2023-06-01T12:00:00.000Z</LastModified><ETag>&quot;abc&quot;</ETag><Size>12345</Size></Contents>
  <CommonPrefixes><Prefix>docs/2023/</Prefix></CommonPrefixes>
  <CommonPrefixes><Prefix>docs/drafts &amp; notes/</Prefix></CommonPrefixes>
</ListBucketResult>"#;
        let page = parse_list_objects(xml).unwrap();
        assert_eq!(page.prefixes, ["docs/2023/", "docs/drafts & notes/"]);
        assert_eq!(page.objects.len(), 2);
        assert_eq!(page.objects[1].key, "docs/report <final>.pdf");
        assert_eq!(page.objects[1].size, 12345);
        assert_eq!(page.objects[1].mtime, Some(1685620800));
        assert_eq!(page.next_token.as_deref(), Some("1ueGcxLPRx1Tr/XYExHnhbYLgveDs2J/wm36Hy4vbOwM="));

        let last = xml.replace("<IsTruncated>true</IsTruncated>", "<IsTruncated>false</IsTruncated>");
        assert_eq!(parse_list_objects(&last).unwrap().next_token, None);
        let empty = r#"<ListBucketResult><Name>b</Name><IsTruncated>false</IsTruncated></ListBucketResult>"#;
        assert_eq!(parse_list_objects(empty).unwrap(), ListPage::default());
        assert!(parse_list_objects("<Error><Code>AccessDenied</Code></Error>").is_err());
    }

    #[test]
    fn error_xml() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<Error><Code>AuthorizationHeaderMalformed</Code><Message>the region 'us-east-1' is wrong; expecting 'eu-west-1'</Message><Region>eu-west-1</Region><RequestId>X</RequestId></Error>"#;
        let e = parse_error(xml).unwrap();
        assert_eq!(e.code, "AuthorizationHeaderMalformed");
        assert_eq!(e.region.as_deref(), Some("eu-west-1"));
        assert!(e.message.contains("expecting 'eu-west-1'"));
        assert!(parse_error("<ListBucketResult/>").is_none());
        assert!(parse_error("not xml").is_none());
        let cdata = parse_xml("<a><b><![CDATA[x & <y>]]></b><c/></a>").unwrap();
        assert_eq!(cdata.text_of("b"), Some("x & <y>"));
        assert!(cdata.child("c").is_some());
    }

    #[test]
    fn paths_and_endpoints() {
        assert_eq!(split_path("/"), (None, ""));
        assert_eq!(split_path("/bucket"), (Some("bucket"), ""));
        assert_eq!(split_path("/bucket/a/b.txt"), (Some("bucket"), "a/b.txt"));
        assert_eq!(split_path("/bucket/a/"), (Some("bucket"), "a"));

        let ep = parse_endpoint("https://s3.us-west-004.backblazeb2.com/").unwrap();
        assert_eq!((ep.https, ep.host.as_str(), ep.port), (true, "s3.us-west-004.backblazeb2.com", None));
        let ep = parse_endpoint("http://127.0.0.1:9000").unwrap();
        assert_eq!((ep.https, ep.host.as_str(), ep.port), (false, "127.0.0.1", Some(9000)));
        assert_eq!(parse_endpoint("minio.local:443").unwrap().port, None);
        assert_eq!(parse_endpoint("https://[::1]:9000").unwrap().host, "[::1]");
        assert!(parse_endpoint("https://host/path").is_err());
        assert!(parse_endpoint("ftp://host").is_err());
        assert!(dns_compatible("my-bucket") && !dns_compatible("my.bucket") && !dns_compatible("Upper"));
    }

    fn test_fs(path_style: bool) -> S3Fs {
        S3Fs::new(S3Config {
            endpoint: "https://s3.eu-central-1.amazonaws.com".into(),
            region: "eu-central-1".into(),
            access_key: "AK".into(),
            secret_key: "SK".into(),
            bucket: String::new(),
            path_style,
            require_hybrid_tls: false,
            aws: true,
        })
        .unwrap()
    }

    #[test]
    fn folder_marker_put_has_explicit_zero_length() {
        let fs = test_fs(true);
        let marker = Req::new(Method::PUT, Some("bkt"), "folder/").body(Payload::Bytes(Bytes::new()));
        let request = fs.build(&marker, &fs.cfg.region).build().unwrap();
        assert_eq!(request.headers()["content-length"], "0");
    }

    #[test]
    fn request_location() {
        let virt = test_fs(false);
        assert_eq!(
            virt.locate(Some("bkt"), "a b/c.txt", "eu-central-1"),
            ("bkt.s3.eu-central-1.amazonaws.com".into(), "/a%20b/c.txt".into())
        );
        assert_eq!(
            virt.locate(Some("bkt"), "k", "us-west-2"),
            ("bkt.s3.us-west-2.amazonaws.com".into(), "/k".into())
        );
        assert_eq!(virt.locate(None, "", "eu-central-1"), ("s3.eu-central-1.amazonaws.com".into(), "/".into()));
        let path = test_fs(true);
        assert_eq!(
            path.locate(Some("bkt"), "x", "eu-central-1"),
            ("s3.eu-central-1.amazonaws.com".into(), "/bkt/x".into())
        );
        assert_eq!(path.locate(Some("bkt"), "", "eu-central-1").1, "/bkt");
        assert_eq!(virt.locate(Some("dotted.bucket"), "x", "eu-central-1").1, "/dotted.bucket/x");
        assert_eq!(virt.home(), "/");
    }
}
