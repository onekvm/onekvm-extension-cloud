use std::{
    env, fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{bail, Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
    sync::{Mutex, Notify},
};
use url::Url;

use crate::{
    cloud::{self, Client},
    config::Config,
    machine,
    storage::{self, CloudCredential, CredentialStore},
};

const PENDING_FILE: &str = "oauth-pending.json";
const PENDING_SECONDS: u64 = 600;
const HEADER_LIMIT: usize = 8192;
const HEADER_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Serialize)]
pub struct BeginResult {
    pub authorize_url: String,
}

#[derive(Clone)]
pub struct CallbackContext {
    pub root: PathBuf,
    pub client: Client,
    pub public_key: String,
    pub credentials: Arc<Mutex<CredentialStore>>,
    pub manual_code_hash: Option<String>,
    pub enrolled: Arc<Notify>,
}

#[derive(Clone)]
struct Pending {
    verifier: String,
    redirect_uri: String,
    endpoint_origin: String,
    instance_id: String,
}

impl Pending {
    fn accepts(&self, transport: &str, instance: &str) -> bool {
        // Legacy state did not carry an instance. It can only be exchanged
        // directly on the original origin, never via a newly discovered host.
        if self.instance_id.is_empty() {
            transport == self.endpoint_origin
        } else {
            instance == self.instance_id
        }
    }
}

#[derive(Deserialize, Serialize)]
struct StoredPending {
    version: u32,
    state_hash: String,
    verifier: String,
    redirect_uri: String,
    endpoint_origin: String,
    #[serde(default)]
    instance_id: String,
    expires_unix: u64,
}

struct Incoming {
    method: http::Method,
    uri: http::Uri,
}

struct Outgoing {
    status: u16,
    reason: &'static str,
    location: Option<String>,
    body: String,
}

pub async fn begin_command(origin: &str) -> Result<()> {
    let config = Config::load()?;
    if config.endpoint_mode != "official" {
        bail!("OneKVM Cloud account sign-in is only available for the official endpoint");
    }
    let root = storage::data_dir();
    storage::prepare_directory(&root).context("prepare extension data directory")?;
    let credentials = CredentialStore::load(&root).context("load cloud credentials")?;
    let service = Client::configured(&config, &credentials, &root)?;
    if credentials.enrolled_on(&service.origin()) {
        bail!("this official endpoint already has a device credential");
    }
    let (client, discovery) = service.connect(crate::endpoints::Channel::Http).await?;
    if !discovery.supports("device-oauth") {
        bail!("cloud instance does not advertise device OAuth");
    }
    let default_app = format!("{}/app", config.endpoint());
    let app = if discovery.web_app_url.is_empty() {
        &default_app
    } else {
        &discovery.web_app_url
    };
    let started = start(&root, origin, app, &client.origin(), &discovery.instance_id)?;
    println!("{}", serde_json::to_string(&started)?);
    Ok(())
}

pub fn bind_listener() -> Result<UnixListener> {
    let directory = env::var_os("ONEKVM_EXTENSION_SOCKET")
        .map(PathBuf::from)
        .context("ONEKVM_EXTENSION_SOCKET is not set")?;
    fs::create_dir_all(&directory).context("create extension socket directory")?;
    let path = directory.join("provider.sock");
    let _ = fs::remove_file(&path);
    let listener = UnixListener::bind(&path).context("listen on OAuth callback socket")?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o660))
        .context("secure OAuth callback socket")?;
    Ok(listener)
}

pub async fn serve(listener: UnixListener, context: CallbackContext) -> Result<()> {
    loop {
        let (stream, _) = listener
            .accept()
            .await
            .context("accept OAuth callback connection")?;
        let context = context.clone();
        tokio::spawn(async move {
            if let Err(error) = serve_connection(stream, &context).await {
                eprintln!("onekvm-extension-cloud: oauth callback connection failed: {error:#}");
            }
        });
    }
}

async fn serve_connection(mut stream: UnixStream, context: &CallbackContext) -> Result<()> {
    let response = match read_request(&mut stream).await {
        Ok(request) => handle(&request, context).await,
        Err(error) => {
            eprintln!("onekvm-extension-cloud: oauth callback request rejected: {error:#}");
            page(
                400,
                "Bad Request",
                "认领没有完成",
                "回调数据无效。请从设备重新开始。",
            )
        }
    };
    write_response(&mut stream, &response)
        .await
        .context("write OAuth callback response")?;
    Ok(())
}

async fn read_request(stream: &mut UnixStream) -> Result<Incoming> {
    let buffer = tokio::time::timeout(HEADER_TIMEOUT, read_headers(stream))
        .await
        .context("timed out reading OAuth callback headers")??;
    parse_request(&buffer)
}

async fn read_headers(stream: &mut UnixStream) -> Result<Vec<u8>> {
    let mut buffer = Vec::with_capacity(1024);
    let mut chunk = [0_u8; 1024];
    loop {
        if header_end(&buffer).is_some() {
            return Ok(buffer);
        }
        if buffer.len() >= HEADER_LIMIT {
            bail!("OAuth callback headers exceed {HEADER_LIMIT} bytes");
        }
        let read = stream
            .read(&mut chunk)
            .await
            .context("read OAuth callback headers")?;
        if read == 0 {
            bail!("OAuth callback closed before the header terminator");
        }
        let room = HEADER_LIMIT - buffer.len();
        let take = read.min(room);
        buffer.extend_from_slice(&chunk[..take]);
        if take < read && header_end(&buffer).is_none() {
            bail!("OAuth callback headers exceed {HEADER_LIMIT} bytes");
        }
    }
}

fn header_end(buffer: &[u8]) -> Option<usize> {
    buffer.windows(4).position(|window| window == b"\r\n\r\n")
}

fn parse_request(buffer: &[u8]) -> Result<Incoming> {
    let end = header_end(buffer).context("OAuth callback request is incomplete")?;
    let head = &buffer[..end];
    let line_end = head
        .windows(2)
        .position(|window| window == b"\r\n")
        .unwrap_or(head.len());
    let line =
        std::str::from_utf8(&head[..line_end]).context("OAuth callback request line is invalid")?;
    let mut parts = line.split(' ');
    let method = parts
        .next()
        .context("OAuth callback request line is invalid")?;
    let target = parts
        .next()
        .context("OAuth callback request line is invalid")?;
    let version = parts
        .next()
        .context("OAuth callback request line is invalid")?;
    if parts.next().is_some() || (version != "HTTP/1.0" && version != "HTTP/1.1") {
        bail!("OAuth callback request line is invalid");
    }
    if !target.starts_with('/') || target.starts_with("//") {
        bail!("OAuth callback target must be an origin-form path");
    }
    let method =
        http::Method::from_bytes(method.as_bytes()).context("OAuth callback method is invalid")?;
    let uri = target
        .parse::<http::Uri>()
        .context("OAuth callback target is invalid")?;
    Ok(Incoming { method, uri })
}

fn start(
    root: &Path,
    origin: &str,
    app_url: &str,
    endpoint_origin: &str,
    instance_id: &str,
) -> Result<BeginResult> {
    let redirect_uri = callback_redirect(origin)?;
    let app = Url::parse(app_url).context("parse official app URL")?;
    if app.origin().ascii_serialization() != crate::config::OFFICIAL_ENDPOINT
        || !app.username().is_empty()
        || app.password().is_some()
        || app.query().is_some()
        || app.fragment().is_some()
        || app.path() != "/app"
    {
        bail!("invalid official authorization page");
    }
    let mut verifier_bytes = [0_u8; 32];
    let mut state_bytes = [0_u8; 32];
    rand::thread_rng().fill_bytes(&mut verifier_bytes);
    rand::thread_rng().fill_bytes(&mut state_bytes);
    let verifier = URL_SAFE_NO_PAD.encode(verifier_bytes);
    let state = URL_SAFE_NO_PAD.encode(state_bytes);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let expires_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs()
        .saturating_add(PENDING_SECONDS);
    storage::write_json(
        &storage::runtime_dir(root).join(PENDING_FILE),
        &StoredPending {
            version: 1,
            state_hash: hex_sha256(&state),
            verifier: verifier.clone(),
            redirect_uri: redirect_uri.clone(),
            endpoint_origin: endpoint_origin.to_owned(),
            instance_id: instance_id.to_owned(),
            expires_unix,
        },
        0o600,
    )
    .context("save OAuth state")?;
    let mut authorize = app;
    authorize
        .query_pairs_mut()
        .append_pair("device_oauth", "1")
        .append_pair("response_type", "code")
        .append_pair("client_id", "onekvm-device")
        .append_pair("redirect_uri", &redirect_uri)
        .append_pair("state", &state)
        .append_pair("code_challenge", &challenge)
        .append_pair("code_challenge_method", "S256");
    let authorize_url = authorize.to_string();
    if authorize_url.contains(&verifier) {
        bail!("OAuth authorize URL must not contain the verifier");
    }
    Ok(BeginResult { authorize_url })
}

fn callback_redirect(origin: &str) -> Result<String> {
    let url = Url::parse(origin.trim()).context("parse device origin")?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !(url.path() == "/" || url.path().is_empty())
    {
        bail!("device origin must be an HTTPS origin");
    }
    Ok(format!(
        "{}/plugins/cloud/callback/oauth",
        url.origin().ascii_serialization()
    ))
}

#[derive(Debug)]
enum ConsumeError {
    Rejected,
}

fn consume(root: &Path, state: &str, now: SystemTime) -> Result<Pending, ConsumeError> {
    let path = storage::runtime_dir(root).join(PENDING_FILE);
    let data = fs::read(&path).map_err(|_| ConsumeError::Rejected)?;
    let stored: StoredPending =
        serde_json::from_slice(&data).map_err(|_| ConsumeError::Rejected)?;
    if stored.version != 1 || hex_sha256(state) != stored.state_hash {
        return Err(ConsumeError::Rejected);
    }
    // Concurrent callbacks may both have read the state. Only the one
    // that removes it may attempt the single-use token exchange.
    fs::remove_file(path).map_err(|_| ConsumeError::Rejected)?;
    let expires = UNIX_EPOCH + Duration::from_secs(stored.expires_unix);
    if now >= expires || stored.verifier.is_empty() || stored.redirect_uri.is_empty() {
        return Err(ConsumeError::Rejected);
    }
    Ok(Pending {
        verifier: stored.verifier,
        redirect_uri: stored.redirect_uri,
        endpoint_origin: stored.endpoint_origin,
        instance_id: stored.instance_id,
    })
}

async fn handle(request: &Incoming, context: &CallbackContext) -> Outgoing {
    if request.method != http::Method::GET || request.uri.path() != "/oauth" {
        return page(404, "Not Found", "未找到", "这个地址不是设备认领回调。");
    }
    let pairs = request
        .uri
        .query()
        .map(|query| {
            url::form_urlencoded::parse(query.as_bytes())
                .map(|(key, value)| (key.into_owned(), value.into_owned()))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let value = |name: &str| {
        pairs
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.clone())
            .unwrap_or_default()
    };
    let state = value("state");
    let code = value("code");
    let error = value("error");
    if state.len() > 128 || code.len() > 256 || error.len() > 64 {
        return page(
            400,
            "Bad Request",
            "认领没有完成",
            "回调数据无效。请从设备重新开始。",
        );
    }
    if error == "access_denied" {
        let _ = consume(&context.root, &state, SystemTime::now());
        return page(
            200,
            "OK",
            "已取消",
            "没有把这台设备加入 OneKVM Cloud。可以回到设备重新开始。",
        );
    }
    if code.is_empty() || state.is_empty() {
        return page(
            400,
            "Bad Request",
            "认领没有完成",
            "回调缺少必要数据。请从设备重新开始。",
        );
    }
    let pending = match consume(&context.root, &state, SystemTime::now()) {
        Ok(pending) => pending,
        Err(ConsumeError::Rejected) => {
            return page(
                400,
                "Bad Request",
                "认领没有完成",
                "这次认领无效或已过期。请从设备重新开始。",
            );
        }
    };
    if !context.client.is_official() || pending.endpoint_origin != context.client.origin() {
        return page(
            400,
            "Bad Request",
            "认领没有完成",
            "认领端点和当前设置不一致。请从设备重新开始。",
        );
    }
    let Some(location) = settings_location(&pending.redirect_uri) else {
        return page(
            400,
            "Bad Request",
            "认领没有完成",
            "设备地址无效。请从设备重新开始。",
        );
    };
    match complete(context, &pending, &code).await {
        Ok(()) => redirect(&location),
        Err(error) => {
            eprintln!("onekvm-extension-cloud: oauth enrollment failed: {error:#}");
            page(502, "Bad Gateway", "认领没有完成", failure_message(&error))
        }
    }
}

async fn complete(context: &CallbackContext, pending: &Pending, code: &str) -> Result<()> {
    let (client, discovery) = context
        .client
        .connect(crate::endpoints::Channel::Http)
        .await?;
    if !pending.accepts(client.transport_origin(), &discovery.instance_id) {
        bail!("OAuth instance changed");
    }
    let result = client
        .redeem_oauth(
            &discovery,
            code,
            &pending.verifier,
            &pending.redirect_uri,
            &cloud::enrollment_device_name(&machine::hostname()),
            &context.public_key,
        )
        .await?;
    let credential = CloudCredential {
        endpoint_origin: pending.endpoint_origin.clone(),
        instance_id: discovery.instance_id,
        device_id: result.device.id,
        device_credential: result.device_credential,
        // Browser approval supersedes a failed manual attempt. Only retry
        // manual binding if the user subsequently saves a different code.
        enrollment_code_hash: context.manual_code_hash.clone().unwrap_or_default(),
    };
    let mut credentials = context.credentials.lock().await;
    credentials
        .persist(&context.root, credential)
        .context("save cloud credential")?;
    drop(credentials);
    client.succeeded(crate::endpoints::Channel::Http);
    context.enrolled.notify_one();
    Ok(())
}

fn failure_message(error: &anyhow::Error) -> &'static str {
    if let Some(cloud::Error::Api { code, .. }) = error.downcast_ref::<cloud::Error>() {
        if code == "device_identity_in_use" {
            return "这台设备已经加入 OneKVM Cloud。如果要重新认领，先在云端移除旧设备。";
        }
    }
    "认领没有完成。请从设备重新开始。"
}

fn settings_location(redirect_uri: &str) -> Option<String> {
    let url = Url::parse(redirect_uri).ok()?;
    let origin = url.origin().ascii_serialization();
    if !origin.starts_with("https://") {
        return None;
    }
    Some(format!("{origin}/#/settings/advanced/cloud/cloud"))
}

fn hex_sha256(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}

fn page(status: u16, reason: &'static str, title: &str, message: &str) -> Outgoing {
    let title = escape_html(title);
    let message = escape_html(message);
    let body = format!(
        "<!doctype html><html lang=\"zh-CN\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{title}</title><style>body{{font:16px/1.5 system-ui,sans-serif;max-width:36rem;margin:4rem auto;padding:0 1.25rem;color:#18212f}}p{{color:#596579}}</style></head><body><h1>{title}</h1><p>{message}</p></body></html>"
    );
    Outgoing {
        status,
        reason,
        location: None,
        body,
    }
}

fn redirect(location: &str) -> Outgoing {
    if !header_value_is_safe(location) {
        return page(
            400,
            "Bad Request",
            "认领没有完成",
            "设备地址无效。请从设备重新开始。",
        );
    }
    Outgoing {
        status: 303,
        reason: "See Other",
        location: Some(location.to_owned()),
        body: String::new(),
    }
}

fn header_value_is_safe(value: &str) -> bool {
    !value.is_empty()
        && value.starts_with("https://")
        && value.bytes().all(|byte| matches!(byte, 0x21..=0x7e))
}

fn escape_html(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            _ => escaped.push(character),
        }
    }
    escaped
}

fn encode_response(response: &Outgoing) -> Vec<u8> {
    if response
        .location
        .as_deref()
        .is_some_and(|location| !header_value_is_safe(location))
    {
        return encode_response(&page(
            400,
            "Bad Request",
            "认领没有完成",
            "设备地址无效。请从设备重新开始。",
        ));
    }
    let mut head = format!("HTTP/1.1 {} {}\r\n", response.status, response.reason);
    if let Some(location) = &response.location {
        head.push_str("location: ");
        head.push_str(location);
        head.push_str("\r\n");
    } else {
        head.push_str("content-type: text/html; charset=utf-8\r\n");
        head.push_str(
            "content-security-policy: default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; frame-ancestors 'none'\r\n",
        );
        head.push_str("x-content-type-options: nosniff\r\n");
        head.push_str("x-frame-options: DENY\r\n");
    }
    head.push_str("cache-control: no-store\r\n");
    head.push_str("referrer-policy: no-referrer\r\n");
    head.push_str(&format!("content-length: {}\r\n", response.body.len()));
    head.push_str("connection: close\r\n\r\n");
    let mut bytes = head.into_bytes();
    bytes.extend(response.body.as_bytes());
    bytes
}

async fn write_response(stream: &mut UnixStream, response: &Outgoing) -> Result<()> {
    let bytes = encode_response(response);
    stream
        .write_all(&bytes)
        .await
        .context("write OAuth callback bytes")?;
    stream.flush().await.context("flush OAuth callback")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const OFFICIAL_APP: &str = "https://cloud.onekvm.org/app";

    fn temporary_directory() -> PathBuf {
        std::env::temp_dir().join(format!(
            "onekvm-cloud-oauth-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    fn test_context(root: &Path) -> CallbackContext {
        CallbackContext {
            root: root.to_path_buf(),
            client: Client::new(crate::config::OFFICIAL_ENDPOINT).unwrap(),
            public_key: "unused".into(),
            manual_code_hash: None,
            credentials: Arc::new(Mutex::new(CredentialStore::load(root).unwrap())),
            enrolled: Arc::new(Notify::new()),
        }
    }

    #[test]
    fn authorize_url_hides_the_verifier_and_uses_the_device_callback() {
        let root = temporary_directory();
        storage::prepare_directory(&root).unwrap();
        let started = start(
            &root,
            "https://192.168.200.20",
            OFFICIAL_APP,
            "https://cloud.onekvm.org/",
            "official-instance",
        )
        .unwrap();
        let url = Url::parse(&started.authorize_url).unwrap();
        let query: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(
            url.origin().ascii_serialization(),
            crate::config::OFFICIAL_ENDPOINT
        );
        assert_eq!(url.path(), "/app");
        assert_eq!(query.get("device_oauth").map(String::as_str), Some("1"));
        assert_eq!(
            query.get("code_challenge_method").map(String::as_str),
            Some("S256")
        );
        assert_eq!(
            query.get("redirect_uri").map(String::as_str),
            Some("https://192.168.200.20/plugins/cloud/callback/oauth")
        );
        let stored: StoredPending =
            serde_json::from_slice(&fs::read(root.join(PENDING_FILE)).unwrap()).unwrap();
        assert!(!started.authorize_url.contains(&stored.verifier));
        assert_eq!(hex_sha256(query.get("state").unwrap()), stored.state_hash);
        assert_eq!(
            URL_SAFE_NO_PAD.encode(Sha256::digest(stored.verifier.as_bytes())),
            query["code_challenge"]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn consume_accepts_one_matching_state() {
        let root = temporary_directory();
        storage::prepare_directory(&root).unwrap();
        let started = start(
            &root,
            "https://device.example",
            OFFICIAL_APP,
            "https://cloud.example/",
            "saved-instance",
        )
        .unwrap();
        let url = Url::parse(&started.authorize_url).unwrap();
        let state = url
            .query_pairs()
            .find(|(key, _)| key == "state")
            .unwrap()
            .1
            .into_owned();
        assert!(consume(&root, "wrong-state", SystemTime::now()).is_err());
        assert!(root.join(PENDING_FILE).exists());
        let pending = consume(&root, &state, SystemTime::now()).unwrap();
        assert_eq!(pending.instance_id, "saved-instance");
        assert_eq!(
            pending.redirect_uri,
            "https://device.example/plugins/cloud/callback/oauth"
        );
        assert!(consume(&root, &state, SystemTime::now()).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn legacy_approval_stays_at_its_original_origin_and_new_approval_requires_the_same_instance() {
        let mut pending = Pending {
            verifier: String::new(),
            redirect_uri: String::new(),
            endpoint_origin: "https://cloud.onekvm.org/".into(),
            instance_id: String::new(),
        };
        assert!(!pending.accepts("https://edge.onekvm.org/", "one"));
        assert!(pending.accepts("https://cloud.onekvm.org/", "one"));
        pending.instance_id = "one".into();
        assert!(!pending.accepts("https://cloud.onekvm.org/", "two"));
        assert!(pending.accepts("https://edge.onekvm.org/", "one"));
    }

    #[test]
    fn browser_authorization_remains_on_the_official_app() {
        for app in [
            "https://edge.onekvm.org/app",
            "http://cloud.onekvm.org/app",
            "https://cloud.onekvm.org/app?redirect",
            "https://user@cloud.onekvm.org/app",
            "https://cloud.onekvm.org/other",
        ] {
            assert!(start(
                &temporary_directory(),
                "https://device.example",
                app,
                "https://cloud.onekvm.org/",
                "one"
            )
            .is_err());
        }
    }

    #[test]
    fn http_origin_is_rejected() {
        assert!(callback_redirect("http://192.168.200.20").is_err());
        assert!(callback_redirect("https://user@192.168.200.20").is_err());
        assert!(callback_redirect("https://192.168.200.20/settings").is_err());
    }

    #[test]
    fn parses_the_extension_proxy_request_line() {
        let raw = b"GET /oauth?code=oac_example&state=abc HTTP/1.1\r\nHost: unix\r\nX-Forwarded-Prefix: /plugins/cloud/callback\r\n\r\n";
        let incoming = parse_request(raw).unwrap();
        assert_eq!(incoming.method, http::Method::GET);
        assert_eq!(incoming.uri.path(), "/oauth");
        assert_eq!(incoming.uri.query(), Some("code=oac_example&state=abc"));
        assert!(parse_request(b"GET http://unix/oauth HTTP/1.1\r\n\r\n").is_err());
        assert!(parse_request(b"GET //oauth HTTP/1.1\r\n\r\n").is_err());
    }

    #[test]
    fn redirect_rejects_header_injection() {
        let response = redirect("https://192.168.200.20/#/settings\r\nSet-Cookie: x");
        let text = String::from_utf8(encode_response(&response)).unwrap();
        assert!(text.starts_with("HTTP/1.1 400 Bad Request\r\n"));
        assert!(!text.to_ascii_lowercase().contains("set-cookie"));
        let location =
            settings_location("https://192.168.200.20/plugins/cloud/callback/oauth").unwrap();
        let redirected = String::from_utf8(encode_response(&redirect(&location))).unwrap();
        assert!(redirected.starts_with("HTTP/1.1 303 See Other\r\n"));
        assert!(redirected
            .contains("\r\nlocation: https://192.168.200.20/#/settings/advanced/cloud/cloud\r\n"));
        assert!(redirected.contains("\r\nconnection: close\r\n"));
    }

    #[tokio::test]
    async fn error_page_does_not_echo_the_authorization_code() {
        let root = temporary_directory();
        storage::prepare_directory(&root).unwrap();
        let context = test_context(&root);
        let request = parse_request(
            b"GET /oauth?code=oac_secret_value&state=not-saved HTTP/1.1\r\nHost: unix\r\n\r\n",
        )
        .unwrap();
        let response = handle(&request, &context).await;
        let text = String::from_utf8(encode_response(&response)).unwrap();
        assert!(text.starts_with("HTTP/1.1 400 Bad Request\r\n"));
        assert!(text.contains("content-security-policy:"));
        assert!(!text.contains("oac_secret_value"));
        assert!(!text.contains("not-saved"));
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn unix_callback_answers_the_proxy_path() {
        let root = temporary_directory();
        storage::prepare_directory(&root).unwrap();
        let path = root.join("provider.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let server = tokio::spawn(serve(listener, test_context(&root)));
        let mut stream = UnixStream::connect(&path).await.unwrap();
        stream
            .write_all(b"GET /nope HTTP/1.1\r\nHost: unix\r\n\r\n")
            .await
            .unwrap();
        let mut response = vec![0_u8; 2048];
        let read = tokio::time::timeout(Duration::from_secs(2), stream.read(&mut response))
            .await
            .unwrap()
            .unwrap();
        let text = String::from_utf8_lossy(&response[..read]);
        assert!(text.starts_with("HTTP/1.1 404 Not Found\r\n"));
        assert!(text.contains("这个地址不是设备认领回调。"));
        assert!(text.contains("\r\nconnection: close\r\n"));
        server.abort();
        fs::remove_dir_all(root).unwrap();
    }
}
