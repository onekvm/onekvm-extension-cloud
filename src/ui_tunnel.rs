//! Device-scoped HTTP/WebSocket relay to the local Core Unix listener.
//! Cloud ownership grants transport; Core requires the user's device login.
use std::{collections::HashMap, path::PathBuf, sync::Arc, time::Duration};

use anyhow::{bail, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use tokio::{net::UnixStream, sync::mpsc, task::JoinHandle};
use tokio_tungstenite::{
    client_async,
    tungstenite::{client::IntoClientRequest, http::header, Message},
};
use url::Url;

use crate::session::{
    empty_envelope,
    visitor::{self, Visitor},
    Envelope,
};

mod media;

const CHUNK: usize = 48 << 10;

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Fields {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tunnel_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub method: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub path: String,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub headers: HashMap<String, Vec<String>>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub data: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub status: u16,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub binary: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub protocols: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub os_version: String,
}
fn is_zero(value: &u16) -> bool {
    *value == 0
}

pub fn parse_os_version(text: &str) -> String {
    text.lines()
        .find_map(|line| {
            let (name, value) = line.trim().split_once('=')?;
            if name != "VERSION_ID" {
                return None;
            }
            let value = value.trim().trim_matches(['"', '\'']);
            if value.is_empty()
                || value.len() > 128
                || !value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            {
                return None;
            }
            Some(value.to_string())
        })
        .unwrap_or_default()
}

pub fn os_version() -> String {
    std::fs::read_to_string("/etc/os-release")
        .map(|s| parse_os_version(&s))
        .unwrap_or_default()
}

struct Task {
    incoming: mpsc::Sender<Envelope>,
    acknowledgements: mpsc::Sender<()>,
    handle: JoinHandle<()>,
}
pub struct Tunnels {
    tasks: HashMap<String, Task>,
    cloud: mpsc::Sender<Envelope>,
    data_channel: bool,
}
impl Tunnels {
    pub fn new(cloud: mpsc::Sender<Envelope>) -> Self {
        Self {
            tasks: HashMap::new(),
            cloud,
            data_channel: false,
        }
    }

    pub fn data_channel(cloud: mpsc::Sender<Envelope>) -> Self {
        let mut tunnels = Self::new(cloud);
        tunnels.data_channel = true;
        tunnels
    }

    pub async fn handle(&mut self, message: Envelope, visitor: Visitor) {
        self.tasks.retain(|_, task| !task.handle.is_finished());
        let id = message.ui.tunnel_id.clone();
        if id.is_empty() || id.len() > 128 {
            return;
        }
        match message.kind.as_str() {
            "ui_http" | "ui_ws" => {
                if self.tasks.len() >= 64 || self.tasks.contains_key(&id) {
                    let _ = self
                        .cloud
                        .send(packet("ui_error", &id, Fields::default()))
                        .await;
                    return;
                }
                let (tx, rx) = mpsc::channel(128);
                let media_channel = self.data_channel
                    && message.kind == "ui_ws"
                    && matches!(
                        message.ui.path.split('?').next(),
                        Some("/api/stream/ws" | "/api/audio/ws")
                    );
                // Browser acknowledgements can arrive in a burst. Losing one
                // here would permanently consume a credit on the live stream.
                let (ack_tx, ack_rx) =
                    mpsc::channel(if media_channel { media::MAX_FRAMES } else { 1 });
                let cloud = self.cloud.clone();
                let task_id = id.clone();
                let handle = tokio::spawn(async move {
                    let result = if message.kind == "ui_http" {
                        relay_http(&message.ui, visitor, rx, ack_rx, &cloud).await
                    } else {
                        relay_ws(&message.ui, visitor, rx, ack_rx, &cloud, media_channel).await
                    };
                    if let Err(error) = result {
                        // Never log headers, bodies, cookies, or query parameters.
                        eprintln!(
                            "onekvm-extension-cloud: UI relay failed: {}",
                            error.root_cause()
                        );
                        let _ = cloud
                            .send(packet("ui_error", &task_id, Fields::default()))
                            .await;
                    } else {
                        let _ = cloud
                            .send(packet("ui_end", &task_id, Fields::default()))
                            .await;
                    }
                });
                self.tasks.insert(
                    id,
                    Task {
                        incoming: tx,
                        acknowledgements: ack_tx,
                        handle,
                    },
                );
            }
            "ui_close" => {
                if let Some(task) = self.tasks.remove(&id) {
                    task.handle.abort();
                }
            }
            "ui_response_ack" => {
                if let Some(task) = self.tasks.get(&id) {
                    let _ = task.acknowledgements.try_send(());
                }
            }
            "ui_body" | "ui_body_end" | "ui_ws_frame" => {
                if let Some(task) = self.tasks.get(&id) {
                    // With Content-Length, Hyper can finish the request body and
                    // drop its receiver while the response is still being produced.
                    // The separately framed end marker must not abort that response.
                    if message.kind == "ui_body_end" && task.incoming.is_closed() {
                        return;
                    }
                    let acknowledge = message.kind == "ui_body";
                    if task.incoming.try_send(message).is_err() {
                        task.handle.abort();
                        let _ = self
                            .cloud
                            .send(packet("ui_error", &id, Fields::default()))
                            .await;
                    } else if acknowledge {
                        let _ = self
                            .cloud
                            .send(packet("ui_body_ack", &id, Fields::default()))
                            .await;
                    }
                }
            }
            _ => {}
        }
    }
}
impl Drop for Tunnels {
    fn drop(&mut self) {
        for task in self.tasks.values() {
            task.handle.abort();
        }
    }
}

fn packet(kind: &str, id: &str, mut fields: Fields) -> Envelope {
    fields.tunnel_id = id.into();
    Envelope {
        kind: kind.into(),
        ui: fields,
        ..empty_envelope()
    }
}

// The relay always uses the device-local API socket. The kernel identifies the
// cloud service, while ordinary device cookies authorize the user's requests.
pub(crate) async fn personalization_device_name() -> Result<String> {
    let core = LocalCore::load()?;
    let response = core
        .http_client(false)?
        .get(core.url("/api/config/personalization")?)
        .send()
        .await
        .context("read device personalization")?;
    if !response.status().is_success() {
        bail!("device personalization was not available: {}", response.status());
    }
    let body: serde_json::Value = response.json().await.context("decode device personalization")?;
    Ok(body
        .get("device_name")
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .trim()
        .to_string())
}

pub(crate) async fn set_personalization_device_name(name: &str) -> Result<()> {
    let core = LocalCore::load()?;
    let client = core.http_client(false)?;
    let url = core.url("/api/config/personalization")?;
    let response = client
        .get(url.clone())
        .send()
        .await
        .context("read device personalization")?;
    if !response.status().is_success() {
        bail!("device personalization was not available: {}", response.status());
    }
    let mut body: serde_json::Value = response.json().await.context("decode device personalization")?;
    if body.get("device_name").and_then(|value| value.as_str()).unwrap_or("").trim() == name {
        return Ok(());
    }
    body["device_name"] = serde_json::Value::String(name.to_string());
    let saved = client
        .put(url)
        .json(&body)
        .send()
        .await
        .context("save device personalization")?;
    if !saved.status().is_success() {
        bail!("device name was not saved: {}", saved.status());
    }
    Ok(())
}

struct LocalCore {
    origin: Url,
    socket: PathBuf,
}
impl LocalCore {
    fn load() -> Result<Self> {
        Ok(Self {
            origin: Url::parse("http://localhost")?,
            socket: std::env::var_os("ONEKVM_CLOUD_CORE_SOCKET")
                .map(PathBuf::from)
                .unwrap_or_else(|| "/run/onekvm/extension-web.sock".into()),
        })
    }
    fn url(&self, path: &str) -> Result<Url> {
        if !allowed_path(path) {
            bail!("invalid Core UI path");
        }
        let url = self.origin.join(path)?;
        if url.origin() != self.origin.origin()
            || !(url.path().starts_with("/api/") || url.path().starts_with("/plugins/"))
        {
            bail!("Core UI path escaped origin");
        }
        Ok(url)
    }
    fn http_client(&self, _signaling: bool) -> Result<reqwest::Client> {
        Ok(reqwest::Client::builder()
            .no_proxy()
            .unix_socket(self.socket.clone())
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .build()?)
    }
}

fn allowed_path(path: &str) -> bool {
    (path.starts_with("/api/") || path.starts_with("/plugins/"))
        && !path.contains('\\')
        && !path.contains('\r')
        && !path.contains('\n')
}

fn headers(values: &HashMap<String, Vec<String>>) -> Result<http::HeaderMap> {
    let mut headers = http::HeaderMap::new();
    for (key, values) in values {
        // No cloud identity, forwarding headers or external destinations.
        if ![
            "accept",
            "content-type",
            "content-length",
            "range",
            "if-none-match",
            "if-modified-since",
            "if-range",
            "if-match",
            "last-event-id",
            "content-range",
            "x-onekvm-webrtc-session",
            "x-onekvm-update-id",
            "x-onekvm-allow-untrusted",
            "cookie",
        ]
        .contains(&key.to_ascii_lowercase().as_str())
        {
            continue;
        }
        let name = http::header::HeaderName::from_bytes(key.as_bytes())?;
        for value in values {
            headers.append(name.clone(), value.parse()?);
        }
    }
    Ok(headers)
}

async fn relay_http(
    fields: &Fields,
    visitor: Visitor,
    incoming: mpsc::Receiver<Envelope>,
    mut acknowledgements: mpsc::Receiver<()>,
    cloud: &mpsc::Sender<Envelope>,
) -> Result<()> {
    let core = LocalCore::load()?;
    let url = core.url(&fields.path)?;
    let method = reqwest::Method::from_bytes(fields.method.as_bytes())?;
    let mut headers = headers(&fields.headers)?;
    if (method == http::Method::POST && url.path() == "/api/webrtc/offer")
        || (method == http::Method::GET
            && url.path() == "/api/stream"
            && !headers
                .get(header::ACCEPT)
                .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"image/jpeg")))
    {
        visitor.attach(&mut headers);
    }
    let stream = futures_util::stream::unfold(incoming, |mut rx| async move {
        match rx.recv().await {
            Some(message) if message.kind == "ui_body" => {
                let data = STANDARD
                    .decode(message.ui.data)
                    .map(Bytes::from)
                    .map_err(std::io::Error::other);
                Some((data, rx))
            }
            _ => None,
        }
    });
    let mut response = core
        .http_client(fields.path.split('?').next() == Some("/api/webrtc/offer"))?
        .request(method, url)
        .headers(headers)
        .body(reqwest::Body::wrap_stream(stream))
        .send()
        .await?;
    let mut response_headers: HashMap<String, Vec<String>> = HashMap::new();
    for (key, value) in response.headers() {
        if key == visitor::HEADER {
            continue;
        }
        if let Ok(value) = value.to_str() {
            response_headers
                .entry(key.to_string())
                .or_default()
                .push(value.into());
        }
    }
    cloud
        .send(packet(
            "ui_headers",
            &fields.tunnel_id,
            Fields {
                status: response.status().as_u16(),
                headers: response_headers,
                ..Default::default()
            },
        ))
        .await?;
    while let Some(chunk) = response.chunk().await? {
        for data in chunk.chunks(CHUNK) {
            cloud
                .send(packet(
                    "ui_data",
                    &fields.tunnel_id,
                    Fields {
                        data: STANDARD.encode(data),
                        ..Default::default()
                    },
                ))
                .await?;
            tokio::time::timeout(Duration::from_secs(30), acknowledgements.recv())
                .await
                .context("UI response acknowledgement timed out")?
                .context("UI response acknowledgement channel closed")?;
        }
    }
    Ok(())
}

// The local Core WebSocket handshake authenticates the user's console access.
// Its lifetime covers the native WebRTC control channel; dropping the relay
// releases input even when a browser cannot flush its pagehide reports.
struct ControlLease(Option<Arc<crate::control::ControlClient>>);
impl Drop for ControlLease {
    fn drop(&mut self) {
        if let Some(control) = self.0.take() {
            tokio::spawn(async move {
                use crate::control::DeviceIo;
                let _ = control.release_input().await;
            });
        }
    }
}

async fn relay_ws(
    fields: &Fields,
    visitor: Visitor,
    incoming: mpsc::Receiver<Envelope>,
    acknowledgements: mpsc::Receiver<()>,
    cloud: &mpsc::Sender<Envelope>,
    media_channel: bool,
) -> Result<()> {
    let core = LocalCore::load()?;
    let mut url = core.url(&fields.path)?;
    url.set_scheme("ws").ok();
    let mut request = url.as_str().into_client_request()?;
    for (key, value) in headers(&fields.headers)?.iter() {
        request.headers_mut().append(key.clone(), value.clone());
    }
    if matches!(
        url.path(),
        "/api/stream/ws" | "/api/audio/ws" | "/api/camera/ws"
    ) {
        visitor.attach(request.headers_mut());
    }
    if !fields.protocols.is_empty() {
        request.headers_mut().insert(
            header::SEC_WEBSOCKET_PROTOCOL,
            fields.protocols.join(", ").parse()?,
        );
    }
    let local = UnixStream::connect(&core.socket).await?;
    let (stream, response) = client_async(request, local).await?;
    let lease = ControlLease(if fields.path.split('?').next() == Some("/api/hid/ws") {
        Some(Arc::new(crate::control::ControlClient::from_env()?))
    } else {
        None
    });
    let protocol = response
        .headers()
        .get(header::SEC_WEBSOCKET_PROTOCOL)
        .and_then(|v| v.to_str().ok());
    let kind = media::Stream::negotiated(media_channel, url.path(), protocol.unwrap_or_default());
    cloud
        .send(packet(
            "ui_ws_ready",
            &fields.tunnel_id,
            Fields {
                protocols: protocol.into_iter().map(String::from).collect(),
                ..Default::default()
            },
        ))
        .await?;
    relay_frames(
        stream,
        &fields.tunnel_id,
        kind,
        lease,
        incoming,
        acknowledgements,
        cloud,
    )
    .await
}

async fn relay_frames(
    stream: tokio_tungstenite::WebSocketStream<UnixStream>,
    id: &str,
    kind: media::Stream,
    lease: ControlLease,
    mut incoming: mpsc::Receiver<Envelope>,
    mut acknowledgements: mpsc::Receiver<()>,
    cloud: &mpsc::Sender<Envelope>,
) -> Result<()> {
    let (mut sink, mut source) = stream.split();
    let mut window = media::Window::new(kind);
    let mut outgoing: Option<Message> = None;
    let ack_timeout = tokio::time::sleep(Duration::ZERO);
    tokio::pin!(ack_timeout);
    loop {
        let deadline = window.deadline();
        if let Some(at) = deadline {
            ack_timeout.as_mut().reset(at);
        }
        tokio::select! {
            ack = acknowledgements.recv(), if deadline.is_some() => {
                ack.context("UI response acknowledgement channel closed")?;
                window.acknowledge();
            }
            _ = &mut ack_timeout, if deadline.is_some() => {
                bail!("UI response acknowledgement timed out");
            }
            message = incoming.recv() => {
                let Some(message) = message else { break; };
                let data = STANDARD.decode(message.ui.data)?;
                if let Some(control) = &lease.0 {
                 if !message.ui.binary {
                  if let Ok(position) = serde_json::from_slice::<serde_json::Value>(&data) {
                   if position["type"] == "cloud_position" {
                    if let (Some(x),Some(y)) = (position["x"].as_u64(),position["y"].as_u64()) {
                     if x <= 32767 && y <= 32767 {control.observe_absolute_position(x as u16,y as u16);}
                    }
                    continue;
                   }
                  }
                 } else if data.len() == 6 && data[0] == 3 {
                  control.observe_absolute_position(u16::from_le_bytes([data[2],data[3]]),u16::from_le_bytes([data[4],data[5]]));
                 }
                }
                let frame = if message.ui.binary { Message::Binary(data.into()) } else { Message::Text(String::from_utf8(data)?.into()) };
                sink.send(frame).await?;
            }
            permit = cloud.reserve(), if outgoing.as_ref().is_some_and(|msg| window.fits(msg.len())) => {
                let permit = permit?;
                let message = outgoing.take().expect("outgoing frame");
                window.sent(message.len());
                permit.send(packet("ui_ws_frame", id, Fields {
                    binary: message.is_binary(),
                    data: STANDARD.encode(message.into_data()),
                    ..Default::default()
                }));
            }
            message = source.next(), if outgoing.is_none() && window.can_read() => {
                let Some(message) = message else { break };
                match message? {
                    frame @ (Message::Text(_) | Message::Binary(_)) => {
                        match window.action(&frame, cloud.capacity() > 0, tokio::time::Instant::now()) {
                            media::Action::Forward => outgoing = Some(frame),
                            media::Action::Skip => {}
                            media::Action::RequestKeyframe => {
                                sink.send(Message::Text("keyframe".into())).await?;
                            }
                        }
                    }
                    Message::Close(_) => break,
                    Message::Ping(data) => sink.send(Message::Pong(data)).await?,
                    _ => {}
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn video_flows_before_the_first_ack_and_input_flows_when_full() {
        use tokio_tungstenite::{tungstenite::protocol::Role, WebSocketStream};

        let (a, b) = UnixStream::pair().unwrap();
        let client = WebSocketStream::from_raw_socket(a, Role::Client, None).await;
        let mut core = WebSocketStream::from_raw_socket(b, Role::Server, None).await;
        let (cloud, mut received) = mpsc::channel(media::MAX_FRAMES);
        let (input, incoming) = mpsc::channel(1);
        let (acks, acknowledgements) = mpsc::channel(media::MAX_FRAMES);
        let relay = relay_frames(
            client,
            "stream",
            media::Stream::Video,
            ControlLease(None),
            incoming,
            acknowledgements,
            &cloud,
        );
        let exercise = async {
            for seq in 0..media::MAX_FRAMES {
                let mut frame = vec![0; 41];
                frame[..8].copy_from_slice(b"OKVF\x01\x01\x01\x00");
                frame[15] = seq as u8;
                frame[35] = 1;
                core.send(Message::Binary(frame.clone().into()))
                    .await
                    .unwrap();
                let packet = received.recv().await.unwrap();
                assert_eq!(packet.kind, "ui_ws_frame");
                assert!(packet.ui.binary);
                assert_eq!(STANDARD.decode(&packet.ui.data).unwrap(), frame);
            }
            let feedback = b"media_feedback_v1";
            let mut message = empty_envelope();
            message.ui.data = STANDARD.encode(feedback);
            input.send(message).await.unwrap();
            assert_eq!(
                core.next().await.unwrap().unwrap().into_data(),
                &feedback[..]
            );
            core.send(Message::Binary(vec![2; 21].into()))
                .await
                .unwrap();
            for _ in 0..media::MAX_FRAMES {
                acks.try_send(()).unwrap();
            }
            let response = received.recv().await.unwrap();
            assert_eq!(STANDARD.decode(response.ui.data).unwrap(), vec![2; 21]);
            drop(input);
        };
        tokio::time::timeout(Duration::from_secs(3), async {
            let (result, ()) = tokio::join!(relay, exercise);
            result.unwrap();
        })
        .await
        .expect("a live frame or control message stalled");
    }

    #[test]
    fn relay_requires_device_cookies_and_ignores_cloud_delegation() {
        let fields: Fields = serde_json::from_value(serde_json::json!({
            "cloud_user": "usr_owner",
            "headers": {
                "Cookie": ["onekvm_session=device-session; onekvm_mfa=pending"],
                "Authorization": ["Bearer cloud-session"],
                "X-OneKVM-Cloud-User": ["usr_owner"],
                "X-OneKVM-Cloud-Credential": ["legacy-credential"]
            }
        }))
        .unwrap();
        let values = headers(&fields.headers).unwrap();
        assert_eq!(
            values[header::COOKIE],
            "onekvm_session=device-session; onekvm_mfa=pending"
        );
        assert!(!values.contains_key(header::AUTHORIZATION));
        assert!(!values.contains_key("x-onekvm-cloud-user"));
        assert!(!values.contains_key("x-onekvm-cloud-credential"));
        assert!(headers(&HashMap::new()).unwrap().is_empty());
    }
    #[tokio::test]
    async fn request_end_after_body_consumption_keeps_response_alive() {
        let (cloud, mut messages) = mpsc::channel(8);
        let mut tunnels = Tunnels::new(cloud);
        let (incoming, receiver) = mpsc::channel(8);
        drop(receiver);
        tunnels.tasks.insert(
            "request".into(),
            Task {
                incoming,
                acknowledgements: mpsc::channel(1).0,
                handle: tokio::spawn(std::future::pending()),
            },
        );
        tunnels
            .handle(
                packet("ui_body_end", "request", Fields::default()),
                Visitor::default(),
            )
            .await;
        assert!(!tunnels.tasks["request"].handle.is_finished());
        assert!(messages.try_recv().is_err());
    }

    #[tokio::test]
    async fn response_ack_survives_request_body_receiver_closing() {
        let (cloud, _) = mpsc::channel(8);
        let mut tunnels = Tunnels::new(cloud);
        let (incoming, receiver) = mpsc::channel(8);
        drop(receiver);
        let (acknowledgements, mut acks) = mpsc::channel(1);
        tunnels.tasks.insert(
            "download".into(),
            Task {
                incoming,
                acknowledgements,
                handle: tokio::spawn(std::future::pending()),
            },
        );
        tunnels
            .handle(
                packet("ui_response_ack", "download", Fields::default()),
                Visitor::default(),
            )
            .await;
        assert_eq!(acks.try_recv(), Ok(()));
        assert!(!tunnels.tasks["download"].handle.is_finished());
    }

    #[test]
    fn os_release_is_separate_from_extension_version() {
        assert_eq!(
            parse_os_version("VERSION=\"0.1.0 (oe-migration)\"\nVERSION_ID=0.1.0\n"),
            "0.1.0"
        );
        assert_eq!(parse_os_version("VERSION_ID=\"0.2.0\""), "0.2.0");
        assert_eq!(parse_os_version("VERSION_ID=../../other"), "");
        assert_eq!(parse_os_version("VERSION=0.1.0"), "");
    }
    #[test]
    fn relay_does_not_accept_external_destinations() {
        let core = LocalCore {
            origin: Url::parse("http://localhost").unwrap(),
            socket: "/tmp/unused-core.sock".into(),
        };
        for path in [
            "https://other/api/config",
            "//other/api/config",
            "/api/../../other",
            "/api/%2e%2e/other",
            "/api/\\other",
        ] {
            assert!(core.url(path).is_err(), "{path}");
        }
        assert!(core.url("/api/status?view=all").is_ok());
        assert!(core.url("/plugins/example/socket").is_ok());
    }
}
