use super::{run, visitor::HEADER, SessionTarget};
use crate::api_wire::Wire;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::{env, fs, process::Command, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpStream, UnixListener, UnixStream},
    time::timeout,
};
use tokio_tungstenite::{
    accept_async, accept_hdr_async,
    tungstenite::{handshake::server::Request, Message},
    WebSocketStream,
};

type Cloud = WebSocketStream<TcpStream>;
type Core = WebSocketStream<UnixStream>;

#[tokio::test]
async fn visitor_follows_only_the_opening_signal() {
    // Separate process for the Core socket environment, even in parallel tests.
    if env::var_os("ONEKVM_VISITOR_TEST_CHILD")
        != Some(env::current_dir().unwrap().into_os_string())
    {
        let dir = env::temp_dir().join(format!("cloud-visitor-{}", rand::random::<u64>()));
        fs::create_dir(&dir).unwrap();
        let dir = fs::canonicalize(dir).unwrap();
        let result = Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "session::visitor_tests::visitor_follows_only_the_opening_signal",
            ])
            .current_dir(&dir)
            .env("ONEKVM_VISITOR_TEST_CHILD", &dir)
            .env("ONEKVM_CONTROL_SOCKET", "control.sock")
            .env("ONEKVM_CLOUD_CORE_SOCKET", "web.sock")
            .env("ONEKVM_EXTENSION_ID", "cloud")
            .env_remove("CREDENTIALS_DIRECTORY")
            .output();
        let ran = dir.join("control.sock").exists() && dir.join("web.sock").exists();
        fs::remove_dir_all(&dir).unwrap();
        let output = result.unwrap();
        assert!(output.status.success() && ran, "{output:?}");
        return;
    }
    timeout(Duration::from_secs(10), exercise()).await.unwrap();
}

async fn read<S: AsyncRead + AsyncWrite + Unpin>(ws: &mut WebSocketStream<S>) -> Value {
    loop {
        if let Message::Text(text) = ws.next().await.unwrap().unwrap() {
            let frame: Value = serde_json::from_str(&text).unwrap();
            assert!(frame.get("session_visitor_ip").is_none());
            return frame;
        }
    }
}

async fn accept(listener: &UnixListener, expected: Option<&str>) -> Core {
    #[allow(clippy::result_large_err)]
    let check = |request: &Request, response| {
        assert_eq!(
            request.headers().get(HEADER).map(|v| v.to_str().unwrap()),
            expected
        );
        assert!(!request.headers().contains_key("x-real-ip"));
        assert!(!request.headers().contains_key("x-forwarded-for"));
        Ok(response)
    };
    accept_hdr_async(listener.accept().await.unwrap().0, check)
        .await
        .unwrap()
}

async fn api(
    cloud: &mut Cloud,
    control: &UnixListener,
    id: &str,
    ip: Option<&str>,
    attempt: u32,
) -> Core {
    let mut offer = json!({"type":"api_offer","purpose":if attempt==1 {"api-v2"} else {"api-resume"},
        "session_id":id, "attempt":attempt, "sdp":"v=0"});
    if let Some(ip) = ip {
        offer["session_visitor_ip"] = ip.into();
    }
    cloud.send(Message::text(offer.to_string())).await.unwrap();
    let mut peer = accept(control, None).await;
    assert_eq!(read(&mut peer).await["version"], 2);
    peer.send(Message::text(
        r#"{"type":"answer","version":2,"sdp":"v=0"}"#,
    ))
    .await
    .unwrap();
    assert_eq!(read(cloud).await["session_id"], id);
    peer.send(Message::text(
        r#"{"type":"data-channel-open","label":"onekvm.api"}"#,
    ))
    .await
    .unwrap();
    peer
}

async fn channel_socket(
    peer: &mut Core,
    sender: &mut Wire,
    web: &UnixListener,
    path: &str,
    expected: Option<&str>,
) -> Core {
    let mut bytes = json!({"type":"ui_ws","path":path,"tunnel_id":path,
        "session_visitor_ip":"192.0.2.9","headers":{"X-Real-IP":["192.0.2.8"],
        "X-Forwarded-For":["192.0.2.7"],"X-OneKVM-Session-Visitor-IP":["192.0.2.6"]}})
    .to_string()
    .into_bytes();
    bytes.push(b'\n');
    let data = STANDARD.encode(sender.send(&bytes, true).unwrap());
    let frame = json!({"type":"data-channel-message","label":"onekvm.api","data":data});
    peer.send(Message::text(frame.to_string())).await.unwrap();
    accept(web, expected).await
}

async fn exercise() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let web = UnixListener::bind("web.sock").unwrap();
    let control = UnixListener::bind("control.sock").unwrap();
    let device = tokio::spawn(run(SessionTarget {
        websocket_url: format!("ws://{}/device/v1", listener.local_addr().unwrap()),
        credential: "test-device-credential".into(),
        access_headers: Default::default(),
        official: None,
    }));
    let mut cloud = accept_async(listener.accept().await.unwrap().0)
        .await
        .unwrap();
    assert_eq!(read(&mut cloud).await["type"], "ui_hello");

    // Native WebRTC through the HTTP fallback. Only the metadata set by
    // Cloud survives, including when a request supplies a private header.
    for (path, expected) in [
        ("/api/webrtc/offer", true),
        ("/plugins/example/upload", false),
    ] {
        let msg = json!({"type":"ui_http","method":"POST","path":path,"tunnel_id":path,
            "session_visitor_ip":"2001:db8::75",
            "headers":{"X-OneKVM-Session-Visitor-IP":["192.0.2.1"],"Content-Length":["0"]}});
        cloud.send(Message::text(msg.to_string())).await.unwrap();
        cloud
            .send(Message::text(
                json!({"type":"ui_body_end","tunnel_id":path}).to_string(),
            ))
            .await
            .unwrap();
        let mut stream = web.accept().await.unwrap().0;
        let mut bytes = Vec::new();
        while !bytes.ends_with(b"\r\n\r\n") {
            bytes.push(stream.read_u8().await.unwrap());
        }
        let request = String::from_utf8(bytes).unwrap().to_lowercase();
        assert_eq!(
            request.contains("x-onekvm-session-visitor-ip: 2001:db8::75"),
            expected
        );
        assert!(!request.contains("192.0.2.1"));
        stream
            .write_all(b"HTTP/1.1 204 No Content\r\nX-OneKVM-Session-Visitor-IP: 192.0.2.7\r\n\r\n")
            .await
            .unwrap();
        let headers = read(&mut cloud).await;
        assert_eq!(headers["type"], "ui_headers");
        assert!(headers["headers"].get(HEADER).is_none());
        assert_eq!(read(&mut cloud).await["type"], "ui_end");
    }

    let mut a = api(&mut cloud, &control, "session_a", Some("203.0.113.42"), 1).await;
    let mut b = api(&mut cloud, &control, "session_b", Some("2001:db8::4"), 1).await;
    let mut old = api(&mut cloud, &control, "session_c", None, 1).await;
    let mut wire = Wire::default();
    let mut first = channel_socket(
        &mut a,
        &mut wire,
        &web,
        "/api/audio/ws",
        Some("203.0.113.42"),
    )
    .await;
    let _second = channel_socket(
        &mut b,
        &mut Wire::default(),
        &web,
        "/api/audio/ws",
        Some("2001:db8::4"),
    )
    .await;
    let _legacy =
        channel_socket(&mut old, &mut Wire::default(), &web, "/api/stream/ws", None).await;
    let mut resumed = api(&mut cloud, &control, "session_a", Some("192.0.2.55"), 2).await;
    let _next = channel_socket(
        &mut resumed,
        &mut wire,
        &web,
        "/api/camera/ws?stream=1",
        Some("203.0.113.42"),
    )
    .await;
    let _plugin = channel_socket(&mut resumed, &mut wire, &web, "/plugins/other/ws", None).await;
    cloud
        .send(Message::text(
            r#"{"type":"api_close","session_id":"session_a"}"#,
        ))
        .await
        .unwrap();
    assert!(matches!(
        first.next().await,
        None | Some(Err(_)) | Some(Ok(Message::Close(_)))
    ));
    device.abort();
    let _ = device.await;
}
