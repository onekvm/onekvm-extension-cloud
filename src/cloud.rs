use std::{fmt, time::Duration};

use http::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{redirect::Policy, Method, StatusCode};
use serde::{de::DeserializeOwned, Deserialize};
use thiserror::Error;
use url::Url;

mod routing;
use crate::endpoints::Channel;
use routing::Route;

const MAX_RESPONSE_BYTES: usize = 1 << 20;

#[derive(Debug, Clone, Deserialize)]
pub struct Discovery {
    pub protocol: String,
    pub api_version: u32,
    pub instance_id: String,
    #[serde(default)]
    pub edition: Option<String>,
    pub name: String,
    pub api_base: String,
    #[serde(default)]
    pub websocket_url: String,
    #[serde(default)]
    pub web_app_url: String,
    #[serde(default)]
    pub auth_methods: Vec<String>,
    #[serde(default)]
    pub device_access: Option<String>,
    pub capabilities: Vec<String>,
}

impl Discovery {
    pub fn supports(&self, capability: &str) -> bool {
        self.capabilities.iter().any(|value| value == capability)
    }
}

#[derive(Debug, Deserialize)]
pub struct Device {
    pub id: String,
}

#[derive(Deserialize)]
pub struct EnrollmentResult {
    pub device: Device,
    pub device_credential: String,
}

#[derive(Debug, Deserialize)]
pub struct HeartbeatResult {
    pub device_id: String,
    pub accepted_at: String,
    pub next_heartbeat_in: u64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub name_revision: i64,
}

#[derive(Debug, Deserialize)]
pub struct LoginConfirm {
    pub id: String,
    pub status: String,
    #[serde(default)]
    pub challenge_id: String,
}

#[derive(Debug, Error)]
pub enum Error {
    #[error("invalid endpoint: {0}")]
    InvalidEndpoint(String),
    #[error("invalid Cloudflare Access service token: {0}")]
    InvalidAccessCredentials(String),
    #[error("this cloud requires a Cloudflare Access service identity")]
    AccessRequired,
    #[error("Cloudflare Access rejected the service identity")]
    AccessDenied,
    #[error("the cloud endpoint returned a browser challenge")]
    BrowserChallenge,
    #[error("binding result unknown, check the device in Cloud before using a new code")]
    EnrollmentUncertain,
    #[error("invalid discovery document: {0}")]
    InvalidDiscovery(String),
    #[error("cloud request failed: {0}")]
    Request(#[from] reqwest::Error),
    #[error("cloud API returned HTTP {status}")]
    Api { status: StatusCode, code: String },
    #[error("cloud gateway unavailable (HTTP {0})")]
    Gateway(StatusCode),
    #[error("cloud response exceeds 1 MiB")]
    ResponseTooLarge,
    // A type mismatch may include an echoed code or bearer in serde's error.
    #[error("cloud API returned an invalid response")]
    InvalidResponse,
}

impl Error {
    pub fn enrollment_rejected_or_unsent(&self) -> bool {
        match self {
            Self::Request(error) => error.is_connect(),
            Self::AccessRequired | Self::AccessDenied | Self::BrowserChallenge => true,
            Self::Api { status, .. } => matches!(
                status.as_u16(),
                400 | 401 | 403 | 404 | 409 | 410 | 422 | 429
            ),
            _ => false,
        }
    }

    pub fn transport_failed(&self) -> bool {
        match self {
            // JSON validation happens separately. A reqwest decode error here
            // is a failure while reading the response body (e.g. early EOF).
            Self::Request(error) => {
                error.is_connect()
                    || error.is_timeout()
                    || error.is_request()
                    || error.is_body()
                    || error.is_decode()
            }
            Self::Gateway(_) => true,
            _ => false,
        }
    }

    pub fn is_unauthorized(&self) -> bool {
        matches!(self, Self::AccessDenied | Self::AccessRequired)
            || matches!(self, Self::Api { status, .. } if *status == StatusCode::UNAUTHORIZED)
    }

    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidEndpoint(_) => "invalid_endpoint",
            Self::InvalidAccessCredentials(_) => "invalid_access_credentials",
            Self::AccessRequired => "access_identity_required",
            Self::AccessDenied => "access_authentication_failed",
            Self::BrowserChallenge => "browser_challenge",
            Self::EnrollmentUncertain => "enrollment_uncertain",
            Self::InvalidDiscovery(_) => "incompatible_service",
            Self::InvalidResponse | Self::ResponseTooLarge => "invalid_response",
            Self::Gateway(_) => "service_unavailable",
            Self::Api { status, code } => {
                if status.is_server_error() {
                    "service_unavailable"
                } else if *status == StatusCode::TOO_MANY_REQUESTS {
                    "rate_limited"
                } else if code.contains("enrollment") || code.contains("enroll_code") {
                    "invalid_enrollment_code"
                } else if *status == StatusCode::UNAUTHORIZED || *status == StatusCode::FORBIDDEN {
                    "authentication_failed"
                } else if *status == StatusCode::NOT_FOUND {
                    "incompatible_service"
                } else {
                    "request_failed"
                }
            }
            Self::Request(error) if error.is_timeout() => "network_timeout",
            Self::Request(error) => {
                // reqwest's display omits the DNS/TLS cause. Inspect the source chain
                // while retaining the original error separately for diagnostics.
                let mut source = std::error::Error::source(error);
                while let Some(cause) = source {
                    let detail = cause.to_string().to_ascii_lowercase();
                    if detail.contains("certificate") || detail.contains("tls") {
                        return "tls_error";
                    }
                    if detail.contains("dns") || detail.contains("failed to lookup") {
                        return "dns_error";
                    }
                    source = cause.source();
                }
                if error.is_connect() {
                    "network_unreachable"
                } else {
                    "request_failed"
                }
            }
        }
    }
}

#[derive(Clone, Default)]
pub struct AccessHeaders(HeaderMap);

impl AccessHeaders {
    fn cloudflare(client_id: &str, client_secret: &str) -> Result<Self, Error> {
        let mut client_id = HeaderValue::from_str(client_id.trim())
            .map_err(|error| Error::InvalidAccessCredentials(error.to_string()))?;
        let mut client_secret = HeaderValue::from_str(client_secret.trim())
            .map_err(|error| Error::InvalidAccessCredentials(error.to_string()))?;
        if client_id.is_empty() || client_secret.is_empty() {
            return Err(Error::InvalidAccessCredentials(
                "client ID and secret must both be present".into(),
            ));
        }
        client_id.set_sensitive(true);
        client_secret.set_sensitive(true);
        let mut headers = HeaderMap::with_capacity(2);
        headers.insert(HeaderName::from_static("cf-access-client-id"), client_id);
        headers.insert(
            HeaderName::from_static("cf-access-client-secret"),
            client_secret,
        );
        Ok(Self(headers))
    }

    pub fn apply(&self, target: &mut HeaderMap) {
        target.extend(self.0.clone());
    }
}

impl fmt::Debug for AccessHeaders {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AccessHeaders")
            .field("configured", &!self.0.is_empty())
            .finish()
    }
}

#[derive(Clone)]
pub struct Client {
    endpoint: Url,
    http: reqwest::Client,
    access_headers: AccessHeaders,
    route: Option<Route>,
}

impl Client {
    #[cfg(test)]
    pub(crate) fn loopback(address: std::net::SocketAddr) -> Self {
        assert!(address.ip().is_loopback());
        Self {
            endpoint: Url::parse(&format!("http://{address}")).unwrap(),
            http: reqwest::Client::builder().no_proxy().build().unwrap(),
            access_headers: AccessHeaders::default(),
            route: None,
        }
    }

    pub fn new(endpoint: &str) -> Result<Self, Error> {
        Self::build(endpoint, AccessHeaders::default(), None)
    }

    #[cfg(test)]
    pub fn with_cloudflare_access(
        endpoint: &str,
        client_id: &str,
        client_secret: &str,
    ) -> Result<Self, Error> {
        Self::build(
            endpoint,
            AccessHeaders::cloudflare(client_id, client_secret)?,
            None,
        )
    }

    fn build(
        endpoint: &str,
        access_headers: AccessHeaders,
        route: Option<Route>,
    ) -> Result<Self, Error> {
        let mut endpoint = Url::parse(endpoint.trim())
            .map_err(|error| Error::InvalidEndpoint(error.to_string()))?;
        validate_endpoint(&endpoint)?;
        endpoint.set_path("/");
        let redirect_origin = endpoint.clone();
        let builder = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .user_agent(concat!(
                "onekvm-extension-cloud/",
                env!("CARGO_PKG_VERSION")
            ));
        let http = if route.is_some() {
            // No implicit POST replay (including 307/308) and no redirects
            // between peers, even if both are advertised official names.
            builder
                .connect_timeout(Duration::from_secs(3))
                .retry(reqwest::retry::never())
                .redirect(Policy::none())
        } else {
            builder.redirect(Policy::custom(move |attempt| {
                if same_origin(&redirect_origin, attempt.url()) && attempt.previous().len() < 5 {
                    attempt.follow()
                } else {
                    attempt.stop()
                }
            }))
        }
        .build()?;
        Ok(Self {
            endpoint,
            http,
            access_headers,
            route,
        })
    }

    pub fn origin(&self) -> String {
        if self.route.is_some() {
            format!("{}/", crate::config::OFFICIAL_ENDPOINT)
        } else {
            self.endpoint.to_string()
        }
    }

    pub fn access_headers(&self) -> AccessHeaders {
        if self.route.as_ref().is_some_and(|route| !route.builtin()) {
            return AccessHeaders::default();
        }
        self.access_headers.clone()
    }

    async fn discovery(&self) -> Result<Discovery, Error> {
        let endpoint = self
            .endpoint
            .join("/.well-known/onekvm-cloud")
            .map_err(|error| Error::InvalidEndpoint(error.to_string()))?;
        let mut result: Discovery = self.send(Method::GET, endpoint, None, None).await?;
        if result.protocol != "onekvm-cloud" {
            return Err(Error::InvalidDiscovery("unsupported protocol".into()));
        }
        if result.api_version != 1 {
            return Err(Error::InvalidDiscovery(format!(
                "unsupported API major version {}",
                result.api_version
            )));
        }
        if result.instance_id.trim().is_empty() {
            return Err(Error::InvalidDiscovery("instance_id is missing".into()));
        }
        if let Some(route) = &self.route {
            route.validate(&mut result)?;
        }
        let api_base = Url::parse(&result.api_base)
            .map_err(|error| Error::InvalidDiscovery(error.to_string()))?;
        if !same_origin(&self.endpoint, &api_base)
            || !api_base.username().is_empty()
            || api_base.password().is_some()
            || api_base.query().is_some()
            || api_base.fragment().is_some()
        {
            return Err(Error::InvalidDiscovery(
                "api_base must use the configured endpoint origin".into(),
            ));
        }
        // Official app URLs were checked and canonicalized by Route above.
        if self.route.is_none() && !result.web_app_url.is_empty() {
            let app = Url::parse(&result.web_app_url)
                .map_err(|error| Error::InvalidDiscovery(error.to_string()))?;
            if !same_origin(&self.endpoint, &app)
                || !app.username().is_empty()
                || app.password().is_some()
                || app.query().is_some()
                || app.fragment().is_some()
            {
                return Err(Error::InvalidDiscovery(
                    "web_app_url must use the configured endpoint origin".into(),
                ));
            }
        }
        match result.device_access.as_deref() {
            Some("cloudflare-access") if self.access_headers().0.is_empty() => {
                return Err(Error::AccessRequired);
            }
            None | Some("none" | "cloudflare-access") => {}
            Some(_) => {
                return Err(Error::InvalidDiscovery(
                    "unsupported device access provider".into(),
                ))
            }
        }
        Ok(result)
    }

    pub async fn enroll(
        &self,
        discovery: &Discovery,
        code: &str,
        name: &str,
        identity_public_key: &str,
    ) -> Result<EnrollmentResult, Error> {
        let endpoint = api_endpoint(discovery, "/devices/enroll")?;
        self.submit_enrollment(
            endpoint,
            &serde_json::json!({
                "code": code.trim(),
                "name": name.trim(),
                "identity_public_key": identity_public_key,
            }),
        )
        .await
    }

    pub async fn redeem_oauth(
        &self,
        discovery: &Discovery,
        code: &str,
        verifier: &str,
        redirect_uri: &str,
        name: &str,
        identity_public_key: &str,
    ) -> Result<EnrollmentResult, Error> {
        if !discovery.supports("device-oauth") {
            return Err(Error::InvalidDiscovery(
                "cloud instance does not advertise device OAuth".into(),
            ));
        }
        let endpoint = api_endpoint(discovery, "/oauth/device/token")?;
        self.submit_enrollment(
            endpoint,
            &serde_json::json!({
                "client_id": "onekvm-device",
                "code": code,
                "code_verifier": verifier,
                "redirect_uri": redirect_uri,
                "name": name.trim(),
                "identity_public_key": identity_public_key,
            }),
        )
        .await
    }

    async fn submit_enrollment(
        &self,
        endpoint: Url,
        body: &serde_json::Value,
    ) -> Result<EnrollmentResult, Error> {
        let result: EnrollmentResult = self
            .request(Method::POST, endpoint, None, Some(body))
            .await?;
        if result.device.id.trim().is_empty()
            || result.device_credential.trim().is_empty()
            || HeaderValue::from_str(&result.device_credential).is_err()
        {
            return Err(Error::InvalidResponse);
        }
        Ok(result)
    }

    async fn login_request(
        &self,
        method: Method,
        endpoint: Url,
        credential: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<LoginConfirm, Error> {
        let response = self
            .request(method, endpoint, Some(credential), body)
            .await?;
        self.succeeded(Channel::Http);
        Ok(response)
    }

    pub async fn create_login_confirm(
        &self,
        credential: &str,
        action: &str,
        username: &str,
        challenge_id: &str,
        code_validity_seconds: Option<u64>,
        client_ip: Option<std::net::IpAddr>,
    ) -> Result<LoginConfirm, Error> {
        let endpoint = self
            .endpoint
            .join("/device/v1/login-confirms")
            .map_err(|error| Error::InvalidEndpoint(error.to_string()))?;
        let mut payload = serde_json::json!({
            "action": action,
            "username": username,
            "challenge_id": challenge_id,
        });
        if let Some(seconds) = code_validity_seconds {
            payload["code_validity_seconds"] = seconds.into();
        }
        if let Some(ip) = client_ip {
            payload["client_ip"] = ip.to_string().into();
        }
        self.login_request(Method::POST, endpoint, credential, Some(&payload))
            .await
    }

    pub async fn verify_login_code(
        &self,
        credential: &str,
        id: &str,
        challenge_id: &str,
        code: &str,
    ) -> Result<LoginConfirm, Error> {
        let endpoint = self
            .endpoint
            .join(&format!("/device/v1/login-confirms/{id}/verify"))
            .map_err(|error| Error::InvalidEndpoint(error.to_string()))?;
        self.login_request(
            Method::POST,
            endpoint,
            credential,
            Some(&serde_json::json!({"challenge_id":challenge_id, "code":code})),
        )
        .await
    }

    pub async fn get_login_confirm(
        &mut self,
        credential: &str,
        id: &str,
    ) -> Result<LoginConfirm, Error> {
        // Legacy link-only approval can poll in one command for minutes.
        if self.route.as_ref().is_some_and(Route::recheck) {
            self.reconnect_login().await?;
        }
        let result = self.read_confirmation(credential, id).await;
        if self.route.is_some() && result.as_ref().is_err_and(Error::transport_failed) {
            self.reconnect_login().await?;
            return self.read_confirmation(credential, id).await;
        }
        result
    }

    async fn reconnect_login(&mut self) -> Result<(), Error> {
        let (client, discovery) = self.connect(Channel::Http).await?;
        if !discovery.supports("device-login-confirm") {
            return Err(Error::InvalidDiscovery(
                "login confirmation unavailable".into(),
            ));
        }
        *self = client;
        Ok(())
    }

    async fn read_confirmation(&self, credential: &str, id: &str) -> Result<LoginConfirm, Error> {
        let endpoint = self
            .endpoint
            .join(&format!("/device/v1/login-confirms/{id}"))
            .map_err(|error| Error::InvalidEndpoint(error.to_string()))?;
        self.login_request(Method::GET, endpoint, credential, None)
            .await
    }

    pub async fn cancel_login_confirm(
        &self,
        credential: &str,
        id: &str,
    ) -> Result<LoginConfirm, Error> {
        let endpoint = self
            .endpoint
            .join(&format!("/device/v1/login-confirms/{id}/cancel"))
            .map_err(|error| Error::InvalidEndpoint(error.to_string()))?;
        self.login_request(Method::POST, endpoint, credential, None)
            .await
    }

    pub async fn heartbeat(
        &self,
        credential: &str,
        capabilities: &[&str],
        report_os: bool,
        name: &str,
        name_revision: i64,
    ) -> Result<HeartbeatResult, Error> {
        let endpoint = self
            .endpoint
            .join("/device/v1/heartbeat")
            .map_err(|error| Error::InvalidEndpoint(error.to_string()))?;
        let mut body = serde_json::json!({"software_version": env!("CARGO_PKG_VERSION"), "capabilities": capabilities});
        if report_os {
            body["os_version"] = crate::ui_tunnel::os_version().into();
        }
        let model = crate::machine::device_model();
        if !model.is_empty() {
            body["model"] = model.into();
        }
        if !name.is_empty() {
            body["name"] = name.into();
        }
        body["name_revision"] = name_revision.into();
        self.request(Method::POST, endpoint, Some(credential), Some(&body))
            .await
    }

    async fn request<T: DeserializeOwned>(
        &self,
        method: Method,
        endpoint: Url,
        bearer: Option<&str>,
        body: Option<&serde_json::Value>,
    ) -> Result<T, Error> {
        let result = self.send(method, endpoint, bearer, body).await;
        if result.as_ref().is_err_and(Error::transport_failed) {
            self.failed(Channel::Http);
        }
        result
    }

    async fn send<T: DeserializeOwned>(
        &self,
        method: Method,
        endpoint: Url,
        bearer: Option<&str>,
        body: Option<&serde_json::Value>,
    ) -> Result<T, Error> {
        if !same_origin(&self.endpoint, &endpoint) {
            return Err(Error::InvalidDiscovery(
                "request outside the selected origin".into(),
            ));
        }
        let discovery = endpoint.path() == "/.well-known/onekvm-cloud";
        let mut request = self.request_builder(method, endpoint);
        if discovery && self.route.is_some() {
            request = request.timeout(Duration::from_secs(3));
        }
        if let Some(token) = bearer {
            request = request.bearer_auth(token);
        }
        if let Some(body) = body {
            request = request.json(body);
        }
        let mut response = request.send().await?;
        let status = response.status();
        let bytes = match response_bytes(&mut response).await {
            Ok(bytes) => bytes,
            // A truncated error body cannot turn a known authentication
            // failure or rate limit into a transport retry on a new origin.
            Err(_) if !status.is_success() => Vec::new(),
            Err(error) => return Err(error),
        };
        if !status.is_success() {
            if cloudflare_access_denied(status, response.headers(), &bytes) {
                return Err(if self.access_headers().0.is_empty() {
                    Error::AccessRequired
                } else {
                    Error::AccessDenied
                });
            }
            if response
                .headers()
                .get("cf-mitigated")
                .is_some_and(|value| value == "challenge")
            {
                return Err(Error::BrowserChallenge);
            }
            return Err(response_error(status, response.headers(), &bytes));
        }
        serde_json::from_slice(&bytes).map_err(|_| Error::InvalidResponse)
    }

    fn request_builder(&self, method: Method, endpoint: Url) -> reqwest::RequestBuilder {
        self.http
            .request(method, endpoint)
            .headers(self.access_headers().0)
            .header("Accept", "application/json")
    }
}

async fn response_bytes(response: &mut reqwest::Response) -> Result<Vec<u8>, Error> {
    if response
        .content_length()
        .is_some_and(|length| length > MAX_RESPONSE_BYTES as u64)
    {
        return Err(Error::ResponseTooLarge);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if bytes.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
            return Err(Error::ResponseTooLarge);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn cloudflare_access_denied(status: StatusCode, headers: &HeaderMap, body: &[u8]) -> bool {
    if !(status.is_redirection()
        || status == StatusCode::UNAUTHORIZED
        || status == StatusCode::FORBIDDEN)
    {
        return false;
    }
    // A browser challenge alone says nothing about the deployment's Access policy.
    if headers
        .get(http::header::LOCATION)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            let value = value.to_ascii_lowercase();
            value.contains("cloudflareaccess.com/") || value.contains("/cdn-cgi/access/")
        })
    {
        return true;
    }
    let body = String::from_utf8_lossy(body).to_ascii_lowercase();
    body.contains("cloudflare access") || body.contains("cloudflareaccess.com/")
}

pub fn enrollment_device_name(raw: &str) -> String {
    let name: String = raw.trim().chars().filter(|ch| !ch.is_control()).collect();
    let name = name.trim();
    if name.is_empty() {
        return "onekvm".into();
    }
    name.chars().take(128).collect()
}

fn api_endpoint(discovery: &Discovery, path: &str) -> Result<Url, Error> {
    let mut endpoint = Url::parse(&discovery.api_base)
        .map_err(|error| Error::InvalidDiscovery(error.to_string()))?;
    let joined = format!(
        "{}/{}",
        endpoint.path().trim_end_matches('/'),
        path.trim_start_matches('/')
    );
    endpoint.set_path(&joined);
    endpoint.set_query(None);
    endpoint.set_fragment(None);
    Ok(endpoint)
}

#[cfg(test)]
fn api_error(status: StatusCode, body: &[u8]) -> Error {
    response_error(status, &HeaderMap::new(), body)
}

fn response_error(status: StatusCode, headers: &HeaderMap, body: &[u8]) -> Error {
    #[derive(Deserialize)]
    struct Envelope {
        error: Detail,
    }
    #[derive(Deserialize)]
    struct Detail {
        code: String,
    }
    let code = match serde_json::from_slice::<Envelope>(body) {
        Ok(value) => value.error.code,
        Err(_) if gateway_failure(status, headers) => return Error::Gateway(status),
        Err(_) => "unknown_error".into(),
    };
    Error::Api { status, code }
}

pub fn gateway_failure(status: StatusCode, headers: &HeaderMap) -> bool {
    let content = headers
        .get(http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .unwrap_or_default()
        .trim();
    matches!(status.as_u16(), 502..=504 | 521..=526)
        && !headers.contains_key("cf-mitigated")
        && !content.eq_ignore_ascii_case("application/json")
        && !content.eq_ignore_ascii_case("application/problem+json")
}

fn validate_endpoint(endpoint: &Url) -> Result<(), Error> {
    if endpoint.scheme() != "https" {
        return Err(Error::InvalidEndpoint("HTTPS is required".into()));
    }
    if endpoint.host_str().is_none()
        || (endpoint.path() != "" && endpoint.path() != "/")
        || !endpoint.username().is_empty()
        || endpoint.password().is_some()
        || endpoint.query().is_some()
        || endpoint.fragment().is_some()
    {
        return Err(Error::InvalidEndpoint(
            "endpoint must be an HTTPS origin without credentials, path, query, or fragment".into(),
        ));
    }
    Ok(())
}

fn same_origin(left: &Url, right: &Url) -> bool {
    left.scheme() == right.scheme()
        && left.host_str().map(str::to_ascii_lowercase)
            == right.host_str().map(str::to_ascii_lowercase)
        && left.port_or_known_default() == right.port_or_known_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn discovery_uses_the_cloud_requirement_instead_of_the_endpoint_name() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        for (provider, identity, accepted) in [
            (None, false, true),
            (Some("none"), false, true),
            (Some("cloudflare-access"), false, false),
            (Some("cloudflare-access"), true, true),
        ] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let origin = format!("http://{}", listener.local_addr().unwrap());
            let mut document = serde_json::json!({
                "protocol": "onekvm-cloud", "api_version": 1, "instance_id": "test",
                "name": "Test", "api_base": format!("{origin}/api/v1"),
                "web_app_url": format!("{origin}/app"),
                "capabilities": ["device-ui", "device-oauth"],
            });
            if let Some(provider) = provider {
                document["device_access"] = provider.into();
            }
            let body = document.to_string();
            let server = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = [0; 8192];
                let received = stream.read(&mut request).await.unwrap();
                assert!(received > 0);
                stream
                    .write_all(
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
            });
            let access_headers = if identity {
                AccessHeaders::cloudflare("test.access", "secret").unwrap()
            } else {
                AccessHeaders::default()
            };
            let client = Client {
                endpoint: Url::parse(&origin).unwrap(),
                http: reqwest::Client::builder().no_proxy().build().unwrap(),
                access_headers,
                route: None,
            };
            let result = client.discovery().await;
            assert_eq!(
                result.is_ok(),
                accepted,
                "provider={provider:?}, identity={identity}"
            );
            if !accepted {
                assert!(matches!(result, Err(Error::AccessRequired)));
            }
            server.await.unwrap();
        }
    }

    #[test]
    fn cloud_failures_distinguish_enrollment_auth_and_service_outages() {
        let enrollment = api_error(
            StatusCode::UNAUTHORIZED,
            br#"{"error":{"code":"invalid_enrollment"}}"#,
        );
        assert_eq!(enrollment.code(), "invalid_enrollment_code");
        let unauthorized = api_error(StatusCode::UNAUTHORIZED, b"");
        assert_eq!(unauthorized.code(), "authentication_failed");
        let unavailable = api_error(StatusCode::BAD_GATEWAY, b"<html>proxy error</html>");
        assert_eq!(unavailable.code(), "service_unavailable");
        let limited = api_error(StatusCode::TOO_MANY_REQUESTS, b"");
        assert_eq!(limited.code(), "rate_limited");
        let forbidden = api_error(StatusCode::FORBIDDEN, b"");
        assert_eq!(forbidden.code(), "authentication_failed");
    }

    #[test]
    fn cloudflare_access_challenges_have_a_distinct_failure() {
        let mut headers = HeaderMap::new();
        headers.insert(
            http::header::LOCATION,
            "https://example.cloudflareaccess.com/cdn-cgi/access/login"
                .parse()
                .unwrap(),
        );
        assert!(cloudflare_access_denied(StatusCode::FOUND, &headers, b""));
        assert_eq!(Error::AccessDenied.code(), "access_authentication_failed");
        let mut challenge = HeaderMap::new();
        challenge.insert("cf-mitigated", "challenge".parse().unwrap());
        assert!(!cloudflare_access_denied(
            StatusCode::FORBIDDEN,
            &challenge,
            b"<title>Just a moment...</title>"
        ));
        assert!(!cloudflare_access_denied(
            StatusCode::FORBIDDEN,
            &HeaderMap::new(),
            br#"{"error":{"code":"forbidden"}}"#,
        ));
    }

    #[tokio::test]
    async fn real_request_timeout_has_a_stable_code() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (_stream, _) = listener.accept().await.unwrap();
            tokio::time::sleep(Duration::from_secs(1)).await;
        });
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_millis(50))
            .build()
            .unwrap();
        let failure = client
            .get(format!("http://{address}"))
            .send()
            .await
            .unwrap_err();
        assert_eq!(Error::Request(failure).code(), "network_timeout");
        server.abort();
    }

    #[test]
    fn enrollment_name_defaults_to_hostname_text() {
        assert_eq!(enrollment_device_name("onekvm"), "onekvm");
        assert_eq!(enrollment_device_name("  lab-107 \n"), "lab-107");
        assert_eq!(enrollment_device_name(" \n\t"), "onekvm");
        assert_eq!(
            enrollment_device_name(&"n".repeat(200)).chars().count(),
            128
        );
    }

    #[test]
    fn endpoint_requires_a_clean_https_origin() {
        assert!(Client::new("https://cloud.example.test").is_ok());
        assert!(Client::new("https://cloud.example.test:8443/").is_ok());
        assert!(Client::new("http://cloud.example.test").is_err());
        assert!(Client::new("https://user@cloud.example.test").is_err());
        assert!(Client::new("https://cloud.example.test/api").is_err());
        assert!(Client::new("https://cloud.example.test/?x=1").is_err());
    }

    #[test]
    fn cloudflare_access_headers_are_sensitive_and_reusable_for_websockets() {
        let client = Client::with_cloudflare_access(
            "https://cloud.example.test",
            "client-id.access",
            "client-secret",
        )
        .unwrap();
        let headers = client.access_headers();
        let mut websocket = HeaderMap::new();
        headers.apply(&mut websocket);

        let id = websocket.get("cf-access-client-id").unwrap();
        let secret = websocket.get("cf-access-client-secret").unwrap();
        assert_eq!(id, "client-id.access");
        assert_eq!(secret, "client-secret");
        assert!(id.is_sensitive());
        assert!(secret.is_sensitive());
        assert!(!format!("{headers:?}").contains("client-secret"));
        let http = client
            .request_builder(
                Method::GET,
                Url::parse("https://cloud.example.test/.well-known/onekvm-cloud").unwrap(),
            )
            .build()
            .unwrap();
        assert_eq!(
            http.headers().get("cf-access-client-id").unwrap(),
            "client-id.access"
        );
        assert_eq!(
            http.headers().get("cf-access-client-secret").unwrap(),
            "client-secret"
        );
        assert!(Client::with_cloudflare_access(
            "https://cloud.example.test",
            "client-id.access\nInjected: value",
            "client-secret",
        )
        .is_err());
    }

    #[test]
    fn origins_include_the_effective_port() {
        let left = Url::parse("https://cloud.example.test").unwrap();
        let same = Url::parse("https://CLOUD.example.test:443/api/v1").unwrap();
        let other = Url::parse("https://cloud.example.test:8443/api/v1").unwrap();
        assert!(same_origin(&left, &same));
        assert!(!same_origin(&left, &other));
    }
}
