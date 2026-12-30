use super::{run, SessionTarget};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::{env, fs, process::Command, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::{TcpListener, TcpStream, UnixListener, UnixStream},
    time::timeout,
};
use tokio_tungstenite::{accept_async, tungstenite::Message, WebSocketStream};

type Cloud = WebSocketStream<TcpStream>;
type Core = WebSocketStream<UnixStream>;

#[tokio::test]
async fn live_preview_follows_its_signaling_connection() {
    // Config and the Core socket are discovered through process-wide variables.
    // Run the real session with isolated settings, also when tests run in parallel.
    if env::var_os("ONEKVM_PREVIEW_TEST_CHILD")
        != Some(env::current_dir().unwrap().into_os_string())
    {
        let dir = env::temp_dir().join(format!("cloud-preview-{}", rand::random::<u64>()));
        fs::create_dir(&dir).unwrap();
        let dir = fs::canonicalize(dir).unwrap();
        let result = Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "session::preview_tests::live_preview_follows_its_signaling_connection",
            ])
            .current_dir(&dir)
            .env("ONEKVM_PREVIEW_TEST_CHILD", &dir)
            .env("ONEKVM_EXTENSION_CONFIG", ".")
            .env("ONEKVM_CONTROL_SOCKET", "core.sock")
            .env("ONEKVM_EXTENSION_ID", "cloud")
            .env_remove("CREDENTIALS_DIRECTORY")
            .output();
        let ran = dir.join("core.sock").exists();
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
            return serde_json::from_str(&text).unwrap();
        }
    }
}

async fn connect(listener: &TcpListener) -> Cloud {
    let mut ws = accept_async(listener.accept().await.unwrap().0)
        .await
        .unwrap();
    assert_eq!(read(&mut ws).await["type"], "ui_hello");
    ws
}

async fn offer(ws: &mut Cloud) {
    let offer = json!({"type":"preview_offer", "session_visitor_ip":"2001:db8::8", "sdp":"v=0\r\na=rtpmap:102 H264/90000\r\n"});
    ws.send(Message::text(offer.to_string())).await.unwrap();
}

async fn open(ws: &mut Cloud, listener: &UnixListener, answer: bool) -> Core {
    offer(ws).await;
    #[allow(clippy::result_large_err)]
    let check = |request: &tokio_tungstenite::tungstenite::handshake::server::Request, response| {
        assert_eq!(request.headers()[super::visitor::HEADER], "2001:db8::8");
        Ok(response)
    };
    let mut core = tokio_tungstenite::accept_hdr_async(listener.accept().await.unwrap().0, check)
        .await
        .unwrap();
    let request = read(&mut core).await;
    assert_eq!(request["type"], "open");
    assert_eq!(request["version"], 1);
    assert_eq!(request["video_codec"], "h264");
    assert_eq!(request["audio"], false);
    if answer {
        core.send(Message::text(
            r#"{"type":"answer","version":1,"sdp":"v=0"}"#,
        ))
        .await
        .unwrap();
        assert_eq!(
            read(ws).await,
            json!({"type":"preview_answer","session_id":"preview","sdp":"v=0"})
        );
    }
    core
}

async fn closed(mut core: Core) {
    assert!(matches!(
        timeout(Duration::from_secs(1), core.next()).await.unwrap(),
        None | Some(Err(_)) | Some(Ok(Message::Close(_)))
    ));
}

async fn responsive(core: &mut Core) {
    core.send(Message::Ping(vec![1].into())).await.unwrap();
    assert_eq!(
        core.next().await.unwrap().unwrap(),
        Message::Pong(vec![1].into())
    );
}

async fn exercise() {
    let config = |zero_trust: bool| {
        let settings = json!({
            "service_enabled": true, "endpoint_mode": "official", "custom_endpoint": "",
            "enrollment_code": "", "heartbeat_seconds": 30,
            "allow_readonly_stream": true, "zero_trust": zero_trust
        });
        fs::write("config.json", settings.to_string()).unwrap();
    };
    config(true);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let local = UnixListener::bind("core.sock").unwrap();
    let target = SessionTarget {
        websocket_url: format!("ws://{}/device/v1", listener.local_addr().unwrap()),
        credential: "test-device-credential".into(),
        access_headers: Default::default(),
        official: None,
    };
    let first = tokio::spawn(run(target.clone()));
    let mut ws = connect(&listener).await;
    offer(&mut ws).await;
    assert_eq!(
        read(&mut ws).await,
        json!({"type":"stream_end","error":"unavailable"})
    );
    config(false);

    let active = open(&mut ws, &local, true).await;
    drop(ws);
    closed(active).await;
    let mut ws = connect(&listener).await;

    // A close while Core is answering must consume exactly one pending reply.
    let pending = open(&mut ws, &local, false).await;
    ws.send(Message::text(r#"{"type":"preview_close"}"#))
        .await
        .unwrap();
    closed(pending).await;
    assert_eq!(read(&mut ws).await["type"], "stream_end");
    let previous = open(&mut ws, &local, true).await;
    let mut replacement = open(&mut ws, &local, true).await;
    closed(previous).await;
    responsive(&mut replacement).await;

    // A binding change may start a new connection before the old task drops.
    let second = tokio::spawn(run(target));
    let mut other = connect(&listener).await;
    let mut fresh = open(&mut other, &local, true).await;
    first.abort();
    assert!(first.await.unwrap_err().is_cancelled());
    closed(replacement).await;
    responsive(&mut fresh).await;
    other
        .send(Message::text(r#"{"type":"preview_close"}"#))
        .await
        .unwrap();
    closed(fresh).await;
    let pending = open(&mut other, &local, false).await;
    other.close(None).await.unwrap();
    closed(pending).await;
    second.abort();
    let _ = second.await;
}
