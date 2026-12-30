mod connection;
#[cfg(test)]
mod preview_tests;
mod relay_probe;
pub(crate) mod visitor;
#[cfg(test)]
mod visitor_tests;

use std::{collections::HashMap, time::Duration};

use anyhow::{bail, Context, Result};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use tokio::{
    sync::mpsc,
    time::{Instant, MissedTickBehavior},
};
use tokio_tungstenite::tungstenite::{protocol::frame::coding::CloseCode, Message};
use url::Url;

use crate::{
    cloud::{AccessHeaders, Client, Discovery},
    endpoints::Channel,
};

#[derive(Clone)]
pub struct SessionTarget {
    pub websocket_url: String,
    pub credential: String,
    pub access_headers: AccessHeaders,
    pub official: Option<Client>,
}

impl SessionTarget {
    pub fn key(&self) -> (String, String) {
        let service = self
            .official
            .as_ref()
            .map(Client::origin)
            .unwrap_or_else(|| self.websocket_url.clone());
        (service, self.credential.clone())
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Envelope {
    #[serde(flatten)]
    pub ui: crate::ui_tunnel::Fields,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub session_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub device_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sdp: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ice_servers: Vec<String>,
    #[serde(
        default,
        deserialize_with = "probe_flag",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub relay_probe_v1: bool,
    #[serde(
        default,
        deserialize_with = "probe_flag",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub relay_probe_v2: bool,
    #[serde(
        default,
        deserialize_with = "probe_flag",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub relay_probe_v3: bool,
    #[serde(
        default,
        deserialize_with = "probe_value",
        skip_serializing_if = "Option::is_none"
    )]
    pub relay_probe_run: Option<String>,
    #[serde(
        default,
        deserialize_with = "probe_value",
        skip_serializing_if = "Option::is_none"
    )]
    pub relay_probe_batch: Option<u64>,
    #[serde(skip_deserializing, skip_serializing_if = "Vec::is_empty")]
    pub relay_rtt_ms: Vec<u32>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub public_ip: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub purpose: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub name_revision: i64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keyframe: bool,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub timestamp: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt: Option<u32>,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub width: i32,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub height: i32,
}

// A missing flag is the legacy wire format. Only a literal true opts in.
fn probe_flag<'de, D: serde::Deserializer<'de>>(de: D) -> Result<bool, D::Error> {
    match bool::deserialize(de)? {
        true => Ok(true),
        false => Err(serde::de::Error::custom("expected a true relay probe flag")),
    }
}

// An omitted batch field is legal on older messages. An explicit null is not.
fn probe_value<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    de: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(de).map(Some)
}

fn is_zero_i64(value: &i64) -> bool {
    *value == 0
}

fn is_zero_i32(value: &i32) -> bool {
    *value == 0
}

pub fn websocket_url(discovery: &Discovery, origin: &str) -> Result<String> {
    let origin = Url::parse(origin).context("parse cloud origin")?;
    if !discovery.websocket_url.trim().is_empty() {
        let websocket =
            Url::parse(&discovery.websocket_url).context("parse discovery websocket_url")?;
        if websocket.scheme() != "wss" && websocket.scheme() != "ws" {
            bail!("discovery websocket_url must be a ws or wss URL");
        }
        if origin.scheme() == "https" && websocket.scheme() != "wss" {
            bail!("discovery websocket_url must use wss for HTTPS origins");
        }
        if !same_origin_host(&origin, &websocket) {
            bail!("discovery websocket_url must use the configured endpoint origin");
        }
        if !websocket.username().is_empty()
            || websocket.password().is_some()
            || websocket.query().is_some()
            || websocket.fragment().is_some()
        {
            bail!("discovery websocket_url contains forbidden URL components");
        }
        return Ok(websocket.to_string());
    }
    let mut websocket = origin;
    match websocket.scheme() {
        "https" => {
            websocket.set_scheme("wss").ok();
        }
        "http" => {
            websocket.set_scheme("ws").ok();
        }
        _ => bail!("unsupported cloud origin scheme"),
    }
    websocket.set_path("/device/v1");
    websocket.set_query(None);
    websocket.set_fragment(None);
    Ok(websocket.to_string())
}

fn same_origin_host(left: &Url, right: &Url) -> bool {
    left.host_str().map(str::to_ascii_lowercase) == right.host_str().map(str::to_ascii_lowercase)
        && left.port_or_known_default() == right.port_or_known_default()
}

pub async fn run(target: SessionTarget) {
    let mut delay = Duration::from_secs(1);
    let mut next_probe = Instant::now();
    loop {
        let started = Instant::now();
        match serve(&target, &mut next_probe).await {
            Ok(()) => delay = Duration::from_secs(1),
            Err(error) => {
                eprintln!("onekvm-extension-cloud: device session: {error:#}");
                if started.elapsed() >= Duration::from_secs(60) {
                    delay = Duration::from_secs(1);
                }
                tokio::time::sleep(delay).await;
                delay = (delay * 2).min(Duration::from_secs(15));
                continue;
            }
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

async fn serve(target: &SessionTarget, next_probe: &mut Instant) -> Result<()> {
    let (stream, route) = connection::open(target).await?;
    let result = exchange(stream, next_probe, route.is_some()).await;
    if result.is_err() {
        if let Some(client) = route {
            client.failed(Channel::Signaling);
        }
    }
    result
}

async fn exchange(
    stream: connection::Socket,
    next_probe: &mut Instant,
    official: bool,
) -> Result<()> {
    let (mut sink, incoming) = stream.split();
    let (tx, mut rx) = mpsc::channel::<Envelope>(32);
    // Poll both halves in this task. Cancelling it drops the old TCP stream
    // before the next connection starts, even during a pending write.
    let writer = async move {
        let mut ping = tokio::time::interval(Duration::from_secs(20));
        ping.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            let frame = tokio::select! {
                message = rx.recv() => {
                    let Some(message) = message else { break; };
                    let payload = match serde_json::to_string(&message) {
                        Ok(payload) => payload,
                        Err(_) => continue,
                    };
                    Message::Text(payload.into())
                }
                _ = ping.tick() => Message::Ping(Vec::new().into()),
            };
            let send = sink.send(frame);
            let sent = if official {
                matches!(
                    tokio::time::timeout(Duration::from_secs(15), send).await,
                    Ok(Ok(()))
                )
            } else {
                send.await.is_ok()
            };
            if !sent {
                break;
            }
        }
    };
    tokio::select! {
        _ = writer => bail!("device signaling writer stopped"),
        result = receive(incoming, tx, next_probe, official) => result,
    }
}

async fn receive(
    mut incoming: futures_util::stream::SplitStream<connection::Socket>,
    tx: mpsc::Sender<Envelope>,
    next_probe: &mut Instant,
    official: bool,
) -> Result<()> {
    let mut ui = crate::ui_tunnel::Tunnels::new(tx.clone());
    let mut preview = crate::preview::LivePreview::default();
    let mut probes = relay_probe::Probes::new(next_probe);
    let mut api_sessions: HashMap<String, crate::api_webrtc::Session> = HashMap::new();
    let _ = tx
        .send(Envelope {
            kind: "ui_hello".into(),
            relay_probe_v1: true,
            relay_probe_v2: true,
            relay_probe_v3: true,
            ui: crate::ui_tunnel::Fields {
                os_version: crate::ui_tunnel::os_version(),
                ..Default::default()
            },
            ..empty_envelope()
        })
        .await;
    // Pings run every 20 seconds. A silently black-holed TCP connection
    // otherwise keeps the sole signaling slot indefinitely.
    let opened = Instant::now();
    let idle = Duration::from_secs(65);
    let deadline = tokio::time::sleep(idle);
    tokio::pin!(deadline);
    loop {
        let message = tokio::select! {
            message = incoming.next() => message,
            _ = &mut deadline, if official => bail!("device signaling timed out"),
            _ = probes.expire() => continue,
            reply = preview.next() => {
                if let Some(reply) = reply {
                    let _ = tx.send(reply).await;
                }
                continue;
            }
        };
        let message = message
            .context("device signaling disconnected")?
            .context("read device signaling message")?;
        deadline.as_mut().reset(Instant::now() + idle);
        if let Message::Close(frame) = message {
            let code = frame.map(|frame| frame.code).unwrap_or(CloseCode::Status);
            if official && connection::unavailable(code, opened.elapsed()) {
                bail!("device signaling unavailable");
            }
            return Ok(());
        }
        let Message::Text(text) = message else {
            continue;
        };
        let visitor::DeviceMessage {
            envelope,
            session_visitor_ip: visitor,
        } = match serde_json::from_str(&text) {
            Ok(message) => message,
            Err(_) => continue,
        };
        if envelope.kind.starts_with("ui_") {
            ui.handle(envelope, visitor).await;
            continue;
        }
        if envelope.kind == "relay_probe" {
            probes.handle(envelope, &tx);
            continue;
        }
        if envelope.kind == "api_offer" {
            let session_id = envelope.session_id.clone();
            api_sessions.retain(|_, session| !session.finished());
            if !valid_api_session(&session_id)
                || envelope.sdp.is_empty()
                || envelope.sdp.len() > 1 << 20
            {
                continue;
            }
            let answer = Envelope {
                kind: "api_answer".into(),
                error: "unavailable".into(),
                session_id: session_id.clone(),
                attempt: envelope.attempt,
                ..empty_envelope()
            };
            if envelope.purpose == "api-v2" && api_sessions.len() < 8 {
                api_sessions
                    .entry(session_id.clone())
                    .or_insert_with(|| crate::api_webrtc::Session::new(tx.clone(), visitor));
            }
            if !matches!(envelope.purpose.as_str(), "api-v2" | "api-resume")
                || !api_sessions
                    .get(&session_id)
                    .is_some_and(|session| session.offer(envelope))
            {
                let _ = tx.send(answer).await;
            }
            continue;
        }
        if envelope.kind == "api_close" {
            api_sessions.remove(&envelope.session_id);
            continue;
        }
        if envelope.kind == "preview_request" {
            let reply = crate::preview::answer(&envelope.session_id, "snapshot").await;
            let _ = tx.send(reply).await;
            continue;
        }
        if matches!(envelope.kind.as_str(), "preview_offer" | "preview_close") {
            let offer = (envelope.kind == "preview_offer").then_some((envelope.sdp, visitor));
            if let Some(reply) = preview.replace(offer) {
                let _ = tx.send(reply).await;
            }
            continue;
        }
        if envelope.kind == "set_device_name" {
            let name = envelope.name.trim();
            if !name.is_empty()
                && crate::ui_tunnel::set_personalization_device_name(name)
                    .await
                    .is_ok()
            {
                let _ = crate::storage::save_name_revision_at_least(
                    &crate::storage::data_dir(),
                    envelope.name_revision,
                );
            }
            continue;
        }
        if envelope.kind == "mcp_request" {
            let reply = crate::mcp::answer(&envelope.session_id, &envelope.ui.data).await;
            let _ = tx.send(reply).await;
            continue;
        }
        // Older clouds may still offer the privileged RPC console. Refuse it
        // on the device as well; only Core's ordinary authenticated UI is served.
        if envelope.kind == "offer" {
            let _ = tx
                .send(Envelope {
                    kind: "hangup".into(),
                    session_id: envelope.session_id,
                    error: "device login required; open the native device UI".into(),
                    ..empty_envelope()
                })
                .await;
        }
    }
}

fn valid_api_session(value: &str) -> bool {
    let length = value.len();
    (8..=128).contains(&length)
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

pub(crate) fn empty_envelope() -> Envelope {
    Envelope {
        ui: Default::default(),
        kind: String::new(),
        session_id: String::new(),
        device_id: String::new(),
        sdp: String::new(),
        candidate: None,
        ice_servers: Vec::new(),
        relay_probe_v1: false,
        relay_probe_v2: false,
        relay_probe_v3: false,
        relay_probe_run: None,
        relay_probe_batch: None,
        relay_rtt_ms: Vec::new(),
        public_ip: String::new(),
        error: String::new(),
        purpose: String::new(),
        name: String::new(),
        name_revision: 0,
        keyframe: false,
        timestamp: 0,
        attempt: None,
        width: 0,
        height: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn enrolled_cloud_cannot_open_a_console_without_device_login() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target = SessionTarget {
            websocket_url: format!("ws://{}/device/v1", listener.local_addr().unwrap()),
            credential: "test-device-credential".into(),
            access_headers: Default::default(),
            official: None,
        };
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            // Legacy Cloud sends no relay fields. Advertising the new capability
            // must leave the existing UI handshake and login requirement intact.
            ws.send(Message::Text(
                r#"{"type":"welcome","ice_servers":["stun:example.test:3478"]}"#.into(),
            ))
            .await
            .unwrap();
            ws.send(Message::Text(
                r#"{"type":"offer","session_id":"legacy","sdp":"v=0"}"#.into(),
            ))
            .await
            .unwrap();
            let mut hello = false;
            loop {
                let message = ws.next().await.unwrap().unwrap();
                let Message::Text(text) = message else {
                    continue;
                };
                let envelope: Envelope = serde_json::from_str(&text).unwrap();
                let raw: serde_json::Value = serde_json::from_str(&text).unwrap();
                assert!(raw.get("relay_rtt_ms").is_none());
                assert!(raw.get("relay_probe_run").is_none());
                assert!(raw.get("relay_probe_batch").is_none());
                if envelope.kind == "ui_hello" {
                    assert_eq!(raw["relay_probe_v1"], true);
                    assert_eq!(raw["relay_probe_v2"], true);
                    assert_eq!(raw["relay_probe_v3"], true);
                    assert_eq!(envelope.ui.os_version, crate::ui_tunnel::os_version());
                    hello = true;
                    continue;
                }
                assert!(raw.get("relay_probe_v1").is_none());
                assert!(raw.get("relay_probe_v2").is_none());
                assert!(raw.get("relay_probe_v3").is_none());
                if envelope.kind == "hangup" {
                    assert!(hello);
                    assert_eq!(envelope.session_id, "legacy");
                    assert!(envelope.error.contains("device login required"));
                    break;
                }
                assert_ne!(envelope.kind, "answer");
            }
            ws.close(None).await.unwrap();
        });
        tokio::time::timeout(Duration::from_secs(3), serve(&target, &mut Instant::now()))
            .await
            .unwrap()
            .unwrap();
        server.await.unwrap();
    }

    #[test]
    fn websocket_url_prefers_discovery_and_requires_same_origin() {
        let discovery = Discovery {
            protocol: "onekvm-cloud".into(),
            api_version: 1,
            instance_id: "inst".into(),
            edition: None,
            name: "Test".into(),
            api_base: "https://cloud.example.test/api/v1".into(),
            websocket_url: "wss://cloud.example.test/device/v1".into(),
            web_app_url: "https://cloud.example.test/app".into(),
            auth_methods: vec![],
            device_access: None,
            capabilities: vec!["device-session".into()],
        };
        assert_eq!(
            websocket_url(&discovery, "https://cloud.example.test/").unwrap(),
            "wss://cloud.example.test/device/v1"
        );
        let mut bad = discovery.clone();
        bad.websocket_url = "wss://attacker.example/device/v1".into();
        assert!(websocket_url(&bad, "https://cloud.example.test/").is_err());
        let mut derived = discovery;
        derived.websocket_url.clear();
        assert_eq!(
            websocket_url(&derived, "https://cloud.example.test/").unwrap(),
            "wss://cloud.example.test/device/v1"
        );
    }

    #[test]
    fn envelope_offer_round_trip_keeps_raw_sdp() {
        let payload = serde_json::to_vec(&Envelope {
            kind: "offer".into(),
            session_id: "ses_1".into(),
            sdp: "v=0".into(),
            ice_servers: vec!["stun:stun.l.google.com:19302".into()],
            ..empty_envelope()
        })
        .unwrap();
        let parsed: Envelope = serde_json::from_slice(&payload).unwrap();
        assert_eq!(parsed.kind, "offer");
        assert_eq!(parsed.sdp, "v=0");
        assert_eq!(parsed.ice_servers, ["stun:stun.l.google.com:19302"]);
        assert!(!parsed.relay_probe_v1);
        assert!(!parsed.relay_probe_v2);
        assert!(!parsed.relay_probe_v3);
        assert!(parsed.relay_probe_run.is_none() && parsed.relay_probe_batch.is_none());
        assert!(parsed.relay_rtt_ms.is_empty());
        assert!(!parsed.sdp.contains("base64"));
    }
}
