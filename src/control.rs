use std::{env, path::PathBuf, sync::Mutex};

use anyhow::{bail, Context, Result};
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper_util::rt::TokioIo;
use serde::Serialize;
use tokio::net::UnixStream;

pub const DEFAULT_CONTROL_SOCKET: &str = "/run/onekvm/extension-control.sock";

#[derive(Clone, Debug)]
pub struct Identity {
    pub extension_id: String,
}

impl Identity {
    pub fn load() -> Result<Self> {
        let extension_id = env::var("ONEKVM_EXTENSION_ID").unwrap_or_else(|_| "cloud".into());
        // Authentication comes from SO_PEERCRED and the service cgroup, not a bearer secret.
        Ok(Self { extension_id })
    }
}

pub trait DeviceIo: Send + Sync {
    fn keyboard(
        &self,
        modifier: u8,
        keys: &[u8],
    ) -> impl std::future::Future<Output = Result<()>> + Send;
    fn relative_mouse(
        &self,
        dx: i8,
        dy: i8,
        buttons: u8,
    ) -> impl std::future::Future<Output = Result<()>> + Send;
    fn absolute_mouse(
        &self,
        x: u16,
        y: u16,
        buttons: u8,
    ) -> impl std::future::Future<Output = Result<()>> + Send;
    fn release_input(&self) -> impl std::future::Future<Output = Result<()>> + Send;
}

pub struct ControlClient {
    socket: PathBuf,
    identity: Identity,
    hid: Mutex<HidState>,
}

struct HidState {
    modifier: u8,
    keys: Vec<u8>,
    buttons: u8,
    absolute_position: Option<(u16, u16)>,
}

impl ControlClient {
    pub fn new(identity: Identity, socket: impl Into<PathBuf>) -> Self {
        Self {
            socket: socket.into(),
            identity,
            hid: Mutex::new(HidState {
                modifier: 0,
                keys: Vec::new(),
                buttons: 0,
                absolute_position: None,
            }),
        }
    }

    pub fn from_env() -> Result<Self> {
        let socket = env::var("ONEKVM_CONTROL_SOCKET")
            .ok()
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| DEFAULT_CONTROL_SOCKET.into());
        Ok(Self::new(Identity::load()?, socket))
    }

    // Observing the native UI's mouse position does not inject an input report.
    // It lets a cloud control lease release buttons without moving the cursor.
    pub fn observe_absolute_position(&self, x: u16, y: u16) {
        if let Ok(mut hid) = self.hid.lock() {
            hid.absolute_position = Some((x.min(32767), y.min(32767)));
        }
    }

    async fn request(
        &self,
        method: http::Method,
        path: &str,
        body: Option<Bytes>,
        capability: &str,
    ) -> Result<(http::StatusCode, Vec<u8>)> {
        let _ = capability;
        let stream = UnixStream::connect(&self.socket)
            .await
            .with_context(|| format!("connect {}", self.socket.display()))?;
        let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
            .await
            .context("HTTP handshake with extension-control")?;
        tokio::spawn(async move {
            let _ = conn.await;
        });
        let mut builder = http::Request::builder()
            .method(method)
            .uri(format!("http://unix{path}"))
            .header(http::header::HOST, "unix")
            .header("X-OneKVM-Extension", self.identity.extension_id.as_str());
        let request_body = if let Some(body) = body {
            builder = builder.header(http::header::CONTENT_TYPE, "application/json");
            Full::new(body)
        } else {
            Full::new(Bytes::new())
        };
        let request = builder
            .body(request_body)
            .context("build control request")?;
        let response: http::Response<Incoming> = sender
            .send_request(request)
            .await
            .context("send control request")?;
        let status = response.status();
        let payload = response
            .into_body()
            .collect()
            .await
            .context("read control response")?
            .to_bytes();
        if payload.len() > 64 << 10 {
            bail!("control response exceeds 64 KiB");
        }
        if !status.is_success() {
            let message = String::from_utf8_lossy(&payload);
            bail!(
                "OneKVM {} endpoint returned {}: {}",
                path,
                status,
                message.trim()
            );
        }
        Ok((status, payload.to_vec()))
    }

    async fn post_json<T: Serialize>(&self, path: &str, value: &T) -> Result<()> {
        let body = serde_json::to_vec(value).context("encode control request")?;
        self.request(http::Method::POST, path, Some(Bytes::from(body)), "hid")
            .await?;
        Ok(())
    }
}

impl DeviceIo for ControlClient {
    async fn keyboard(&self, modifier: u8, keys: &[u8]) -> Result<()> {
        if keys.len() > 6 {
            bail!("keyboard report contains more than six keys");
        }
        let copy = keys.to_vec();
        self.post_json(
            "/api/hid/keyboard",
            &serde_json::json!({"modifiers": modifier, "keys": copy}),
        )
        .await?;
        let mut hid = self.hid.lock().expect("hid lock");
        hid.modifier = modifier;
        hid.keys = copy;
        Ok(())
    }

    async fn relative_mouse(&self, dx: i8, dy: i8, buttons: u8) -> Result<()> {
        self.post_json(
            "/api/hid/mouse",
            &serde_json::json!({"buttons": buttons, "x": dx, "y": dy, "wheel": 0}),
        )
        .await?;
        self.hid.lock().expect("hid lock").buttons = buttons;
        Ok(())
    }

    async fn absolute_mouse(&self, x: u16, y: u16, buttons: u8) -> Result<()> {
        if x > 32767 || y > 32767 {
            bail!("absolute mouse coordinates are out of range");
        }
        self.post_json(
            "/api/hid/mouse/absolute",
            &serde_json::json!({"buttons": buttons, "x": x, "y": y}),
        )
        .await?;
        let mut hid = self.hid.lock().expect("hid lock");
        hid.buttons = buttons;
        hid.absolute_position = Some((x, y));
        Ok(())
    }

    async fn release_input(&self) -> Result<()> {
        let position = self.hid.lock().expect("hid lock").absolute_position;
        // Try every report even if one endpoint fails. Both mouse gadgets can
        // retain buttons, and releasing absolute input must not move the cursor.
        let (keyboard, relative, absolute) =
            tokio::join!(self.keyboard(0, &[]), self.relative_mouse(0, 0, 0), async {
                if let Some((x, y)) = position {
                    self.absolute_mouse(x, y, 0).await
                } else {
                    Ok(())
                }
            },);
        keyboard?;
        relative?;
        absolute
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir() -> PathBuf {
        std::env::temp_dir().join(format!(
            "onekvm-cloud-usb-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[tokio::test]
    async fn keyboard_post_uses_extension_control_socket() {
        use std::time::Duration;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::UnixListener;

        let root = temp_dir();
        std::fs::create_dir_all(&root).unwrap();
        let socket = root.join("control.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            let mut tmp = [0u8; 2048];
            loop {
                match tokio::time::timeout(Duration::from_millis(200), stream.read(&mut tmp)).await
                {
                    Ok(Ok(0)) | Err(_) => break,
                    Ok(Ok(n)) => buf.extend_from_slice(&tmp[..n]),
                    Ok(Err(error)) => panic!("{error}"),
                }
                let Some(header_end) = buf.windows(4).position(|window| window == b"\r\n\r\n")
                else {
                    continue;
                };
                let headers = String::from_utf8_lossy(&buf[..header_end]).to_ascii_lowercase();
                let body_len = headers.lines().find_map(|line| {
                    line.strip_prefix("content-length:")
                        .and_then(|value| value.trim().parse::<usize>().ok())
                });
                if body_len.is_none_or(|length| buf.len() >= header_end + 4 + length) {
                    break;
                }
            }
            let request = String::from_utf8_lossy(&buf).to_ascii_lowercase();
            assert!(request.contains("post"));
            assert!(request.contains("/api/hid/keyboard"));
            assert!(request.contains("x-onekvm-extension: cloud"));
            assert!(!request.contains("authorization:"));
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await
                .unwrap();
            let _ = stream.shutdown().await;
        });
        let client = ControlClient::new(
            Identity {
                extension_id: "cloud".into(),
            },
            socket,
        );
        client.keyboard(2, &[4, 5]).await.unwrap();
        server.await.unwrap();
        let hid = client.hid.lock().unwrap();
        assert_eq!((hid.modifier, hid.keys.clone()), (2, vec![4, 5]));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn release_keeps_absolute_position_and_tries_mouse_when_keyboard_fails() {
        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            net::UnixListener,
        };

        let root = temp_dir();
        std::fs::create_dir_all(&root).unwrap();
        let socket = root.join("release.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = tokio::spawn(async move {
            let mut requests = Vec::new();
            for _ in 0..4 {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut data = Vec::new();
                let mut buf = [0u8; 2048];
                let (path, body) = loop {
                    let n = stream.read(&mut buf).await.unwrap();
                    assert!(n > 0);
                    data.extend_from_slice(&buf[..n]);
                    let Some(end) = data.windows(4).position(|bytes| bytes == b"\r\n\r\n") else {
                        continue;
                    };
                    let headers = String::from_utf8_lossy(&data[..end]);
                    let length: usize = headers
                        .lines()
                        .find_map(|line| {
                            line.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|value| value.trim().parse().unwrap())
                        })
                        .unwrap();
                    if data.len() >= end + 4 + length {
                        break (
                            headers
                                .lines()
                                .next()
                                .unwrap()
                                .split_whitespace()
                                .nth(1)
                                .unwrap()
                                .parse::<http::Uri>()
                                .unwrap()
                                .path()
                                .to_owned(),
                            serde_json::from_slice::<serde_json::Value>(
                                &data[end + 4..end + 4 + length],
                            )
                            .unwrap(),
                        );
                    }
                };
                let status = if path.ends_with("/keyboard") {
                    "500 Internal Server Error"
                } else {
                    "200 OK"
                };
                stream
                    .write_all(
                        format!(
                            "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
                requests.push((path, body));
            }
            requests
        });
        let client = ControlClient::new(
            Identity {
                extension_id: "cloud".into(),
            },
            socket,
        );
        client.absolute_mouse(12345, 23456, 1).await.unwrap();
        assert!(client.release_input().await.is_err());
        let requests = server.await.unwrap();
        assert!(requests
            .iter()
            .any(|(path, body)| path == "/api/hid/keyboard"
                && *body == serde_json::json!({"modifiers":0,"keys":[]})));
        assert!(requests.iter().any(|(path, body)| path == "/api/hid/mouse"
            && *body == serde_json::json!({"buttons":0,"x":0,"y":0,"wheel":0})));
        assert!(requests
            .iter()
            .any(|(path, body)| path == "/api/hid/mouse/absolute"
                && *body == serde_json::json!({"buttons":0,"x":12345,"y":23456})));
        std::fs::remove_dir_all(root).unwrap();
    }
}
