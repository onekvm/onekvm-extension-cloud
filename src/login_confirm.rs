use std::{
    fs,
    io::{self, Read},
    net::IpAddr,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{anyhow, bail, Context, Result};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::{
    cloud::{Client, Discovery, Error as CloudError},
    config::Config,
    storage,
};

const POLL_INTERVAL: Duration = Duration::from_secs(2);
const WAIT_LIMIT: Duration = Duration::from_secs(300);

#[derive(Deserialize)]
pub struct Challenge {
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub challenge_id: String,
    #[serde(default)]
    pub cancel_path: String,
    #[serde(default)]
    client_ip: serde_json::Value,
    #[serde(default)]
    step: String,
    prompt_id: Option<String>,
    #[serde(default)]
    remaining_seconds: u64,
    #[serde(default)]
    code: String,
}

pub fn read_challenge() -> Result<Challenge> {
    let mut raw = String::new();
    io::stdin()
        .read_to_string(&mut raw)
        .context("read confirmation challenge")?;
    parse_challenge(&raw)
}

pub fn parse_challenge(raw: &str) -> Result<Challenge> {
    let challenge: Challenge =
        serde_json::from_str(raw).context("decode confirmation challenge")?;
    if challenge.username.trim().is_empty() || challenge.username.len() > 64 {
        bail!("confirmation challenge is missing a local username");
    }
    if challenge.challenge_id.trim().is_empty() || challenge.challenge_id.len() > 128 {
        bail!("confirmation challenge is missing challenge_id");
    }
    Ok(challenge)
}

pub fn print_result(result: &str) {
    println!("{}", json!({"response": "", "result": result}));
}

pub async fn confirm() -> Result<()> {
    let challenge = read_challenge()?;
    match run_confirm(&challenge).await {
        Ok(result) => println!("{result}"),
        Err(_) => {
            eprintln!("onekvm-extension-cloud: login confirmation unavailable");
            print_result(if challenge.step.is_empty() {
                "deny"
            } else {
                "unavailable"
            });
        }
    }
    Ok(())
}

pub async fn cancel() -> Result<()> {
    let challenge = read_challenge()?;
    // Keep the local cancellation response inside the host's five-second
    // command deadline even if the remote cancellation is unreachable.
    let remote = tokio::time::timeout(Duration::from_millis(4500), cancel_remote(&challenge)).await;
    if !matches!(remote, Ok(Ok(()))) {
        eprintln!("onekvm-extension-cloud: could not cancel login confirmation");
    }
    print_result("cancelled");
    Ok(())
}

fn valid_prompt(id: &str) -> bool {
    id.starts_with("dlc_")
        && (12..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn remote_challenge(challenge: &Challenge) -> String {
    // The local MFA token must stay on the device, including for link-only logins.
    format!("{:x}", Sha256::digest(challenge.challenge_id.as_bytes()))
}

// This metadata comes from Core's authenticated request context. A missing
// address must never be replaced with the device's own connection address.
fn notification_ip(challenge: &Challenge, discovery: &Discovery) -> Option<IpAddr> {
    if !discovery.supports("device-login-ip") {
        return None;
    }
    let ip = challenge
        .client_ip
        .as_str()?
        .parse::<IpAddr>()
        .ok()?
        .to_canonical();
    if ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || matches!(ip, IpAddr::V4(v4) if v4.is_broadcast())
    {
        return None;
    }
    Some(ip)
}

async fn run_confirm(challenge: &Challenge) -> Result<serde_json::Value> {
    let (client, credential, discovery) = connected_client().await?;
    confirm_with(
        &client,
        &credential.device_credential,
        &discovery,
        challenge,
    )
    .await
}

async fn confirm_with(
    client: &Client,
    credential: &str,
    discovery: &Discovery,
    challenge: &Challenge,
) -> Result<serde_json::Value> {
    let mut client = client.clone();
    let action = match challenge.action.as_str() {
        "enroll" => "enroll",
        "login" | "" => "login",
        _ => bail!("unknown confirmation action"),
    };
    let remote_id = remote_challenge(challenge);
    let seconds = match (action, challenge.step.as_str()) {
        (_, "") => None,
        ("login", "begin") if !discovery.supports("device-login-code") => None,
        ("login", "begin") if (1..=120).contains(&challenge.remaining_seconds) => {
            Some(challenge.remaining_seconds)
        }
        ("login", "poll" | "verify") => {
            let Some(id) = challenge.prompt_id.as_deref().filter(|id| valid_prompt(id)) else {
                bail!("missing login prompt");
            };
            let result = if challenge.step == "verify" {
                if challenge.code.len() != 6 || !challenge.code.bytes().all(|b| b.is_ascii_digit())
                {
                    return Ok(json!({"result":"invalid_code"}));
                }
                client
                    .verify_login_code(credential, id, &remote_id, &challenge.code)
                    .await
            } else {
                client.get_login_confirm(credential, id).await
            };
            let confirm = match result {
                Ok(c) => c,
                Err(CloudError::Api { status, code })
                    if status.as_u16() == 400 && code == "invalid_code" =>
                {
                    return Ok(json!({"result":"invalid_code"}));
                }
                Err(CloudError::Api { status, .. }) if status.as_u16() == 429 => {
                    return Ok(json!({"result":"deny"}));
                }
                // A link can have won the race with the POST. Read its final decision.
                Err(CloudError::Api { status, .. })
                    if status.as_u16() == 404 && challenge.step == "verify" =>
                {
                    client.get_login_confirm(credential, id).await?
                }
                Err(error) => return Err(error.into()),
            };
            return decision(&confirm, id, &remote_id);
        }
        _ => bail!("unsupported confirmation step"),
    };
    let created = match client
        .create_login_confirm(
            credential,
            action,
            challenge.username.trim(),
            &remote_id,
            seconds,
            notification_ip(challenge, discovery),
        )
        .await
    {
        Ok(created) => created,
        Err(CloudError::Api { status, .. })
            if status.as_u16() == 429 && challenge.step == "begin" =>
        {
            return Ok(json!({"result":"rate_limited"}));
        }
        Err(error) => return Err(error.into()),
    };
    if !valid_prompt(&created.id) || created.status != "pending" {
        bail!("invalid confirmation response");
    }
    if seconds.is_some() {
        return Ok(json!({"result":"pending", "prompt_id":created.id}));
    }
    write_pending(&challenge.challenge_id, &created.id)?;
    let outcome = wait_for_decision(
        &mut client,
        credential,
        &created.id,
        &remote_id,
        &challenge.cancel_path,
    )
    .await;
    let _ = fs::remove_file(pending_path(&challenge.challenge_id));
    Ok(json!({"response":"", "result":outcome?}))
}

fn decision(
    confirm: &crate::cloud::LoginConfirm,
    id: &str,
    challenge_id: &str,
) -> Result<serde_json::Value> {
    if confirm.id != id || confirm.challenge_id != challenge_id {
        bail!("login confirmation mismatch");
    }
    Ok(json!({"result":match confirm.status.as_str() {
        "approved"=>"ok",
        "pending"=>"pending",
        "denied"=>"deny",
        "cancelled"=>"cancelled",
        "expired"=>"timeout",
        _=>bail!("invalid confirmation status"),
    }}))
}

async fn wait_for_decision(
    client: &mut Client,
    credential: &str,
    id: &str,
    challenge_id: &str,
    cancel_path: &str,
) -> Result<String> {
    let deadline = tokio::time::Instant::now() + WAIT_LIMIT;
    loop {
        if !cancel_path.trim().is_empty() && Path::new(cancel_path).exists() {
            let _ = client.cancel_login_confirm(credential, id).await;
            return Ok("cancelled".into());
        }
        let confirm = client.get_login_confirm(credential, id).await?;
        if confirm.id != id
            || (!confirm.challenge_id.is_empty() && confirm.challenge_id != challenge_id)
        {
            bail!("login confirmation mismatch");
        }
        match confirm.status.as_str() {
            "approved" => return Ok("ok".into()),
            "denied" => return Ok("deny".into()),
            "cancelled" => return Ok("cancelled".into()),
            "expired" => return Ok("timeout".into()),
            "pending" => {}
            other => bail!("unexpected login confirmation status {other}"),
        }
        if tokio::time::Instant::now() >= deadline {
            let _ = client.cancel_login_confirm(credential, id).await;
            return Ok("timeout".into());
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

async fn cancel_remote(challenge: &Challenge) -> Result<()> {
    if let Some(id) = challenge.prompt_id.as_deref().filter(|id| valid_prompt(id)) {
        let (client, credential, _) = connected_client().await?;
        client
            .cancel_login_confirm(&credential.device_credential, id)
            .await?;
        return Ok(());
    }
    let Some(id) = read_pending(&challenge.challenge_id)? else {
        return Ok(());
    };
    let (client, credential, _) = connected_client().await?;
    let _ = client
        .cancel_login_confirm(&credential.device_credential, &id)
        .await;
    let _ = fs::remove_file(pending_path(&challenge.challenge_id));
    Ok(())
}

async fn connected_client() -> Result<(Client, storage::CloudCredential, Discovery)> {
    let config = Config::load()?;
    let root = storage::data_dir();
    let credentials = storage::CredentialStore::load(&root)?;
    let service = Client::configured(&config, &credentials, &root)?;
    let (client, discovery) = service.connect(crate::endpoints::Channel::Http).await?;
    if !discovery.supports("device-login-confirm") {
        bail!("cloud instance does not advertise local-login confirmation");
    }
    let credential = credentials
        .find(&client.origin(), &discovery.instance_id)
        .cloned()
        .ok_or_else(|| anyhow!("device is not enrolled with this cloud instance"))?;
    Ok((client, credential, discovery))
}

fn pending_path(challenge_id: &str) -> PathBuf {
    let safe: String = challenge_id
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .take(128)
        .collect();
    storage::runtime_dir(&storage::data_dir()).join(format!("login-confirm-{safe}.json"))
}

fn write_pending(challenge_id: &str, id: &str) -> Result<()> {
    let root = storage::data_dir();
    storage::prepare_directory(&root)?;
    storage::write_json(&pending_path(challenge_id), &json!({"id": id}), 0o600)
        .context("store pending login confirmation")
}

fn read_pending(challenge_id: &str) -> Result<Option<String>> {
    #[derive(Deserialize)]
    struct Pending {
        id: String,
    }
    match fs::read(pending_path(challenge_id)) {
        Ok(data) => {
            let pending: Pending =
                serde_json::from_slice(&data).context("decode pending login confirmation")?;
            Ok(Some(pending.id))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    use tokio::net::{TcpListener, TcpStream};

    fn discovery() -> Discovery {
        serde_json::from_value(json!({
            "protocol": "onekvm-cloud", "api_version": 1, "instance_id": "test",
            "name": "Test", "api_base": "https://cloud.example.org/api/v1",
            "capabilities": ["device-login-confirm", "device-login-code", "device-login-ip"],
        }))
        .unwrap()
    }

    async fn read_request(
        listener: &TcpListener,
        method: &str,
        suffix: &str,
    ) -> (TcpStream, serde_json::Value) {
        let (socket, _) = listener.accept().await.unwrap();
        let mut stream = BufReader::new(socket);
        let mut line = String::new();
        stream.read_line(&mut line).await.unwrap();
        assert_eq!(
            line,
            format!("{method} /device/v1/login-confirms{suffix} HTTP/1.1\r\n")
        );
        let mut length = 0;
        let mut authorized = false;
        loop {
            line.clear();
            assert!(stream.read_line(&mut line).await.unwrap() > 0);
            if line.trim().is_empty() {
                break;
            }
            let lower = line.to_ascii_lowercase();
            if let Some(n) = lower.strip_prefix("content-length: ") {
                length = n.trim().parse().unwrap();
            }
            authorized |= lower.trim() == "authorization: bearer test-device";
        }
        assert!(authorized);
        let mut raw = vec![0; length];
        stream.read_exact(&mut raw).await.unwrap();
        let value = if raw.is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::from_slice(&raw).unwrap()
        };
        (stream.into_inner(), value)
    }

    #[test]
    fn parse_challenge_requires_username_and_id() {
        let challenge = parse_challenge(
            r#"{"version":1,"action":"login","username":"admin","challenge_id":"abc","cancel_path":"/tmp/x"}"#,
        )
        .unwrap();
        assert_eq!(challenge.username, "admin");
        assert_eq!(challenge.challenge_id, "abc");
        assert!(notification_ip(&challenge, &discovery()).is_none());
        assert!(parse_challenge(r#"{"username":"","challenge_id":"abc"}"#).is_err());
        assert!(parse_challenge(r#"{"username":"admin","challenge_id":""}"#).is_err());
    }

    #[test]
    fn only_canonical_unicast_addresses_are_forwarded() {
        let mut challenge =
            parse_challenge(r#"{"username":"alex","challenge_id":"local-token"}"#).unwrap();
        let discovery = discovery();
        for raw in [
            "",
            "localhost",
            "127.0.0.1",
            "::ffff:127.0.0.2",
            "::1",
            "0.0.0.0",
            "::",
            "224.0.0.1",
            "ff02::1",
            "255.255.255.255",
            "10.200.0.20:80",
            "10.200.0.20, 10.200.0.21",
            "fe80::1%eth0",
            "10.200.0.20\r\n",
        ] {
            challenge.client_ip = json!(raw);
            assert!(notification_ip(&challenge, &discovery).is_none(), "{raw}");
        }
        challenge.client_ip = json!(1234);
        assert!(notification_ip(&challenge, &discovery).is_none());
    }

    #[tokio::test]
    async fn login_ip_and_code_support_are_negotiated_independently() {
        for (action, step, code, ip, source, expected) in [
            ("login", "", false, true, "10.200.0.20", Some("10.200.0.20")),
            (
                "enroll",
                "",
                true,
                true,
                "fd00:0:0:0:0:0:0:1",
                Some("fd00::1"),
            ),
            (
                "login",
                "begin",
                false,
                true,
                "2001:db8::1",
                Some("2001:db8::1"),
            ),
            ("login", "begin", true, false, "192.168.200.22", None),
            ("login", "begin", true, true, "::1", None),
            ("enroll", "", false, false, "10.200.0.20", None),
        ] {
            let mut discovery = discovery();
            discovery.capabilities.retain(|value| match value.as_str() {
                "device-login-code" => code,
                "device-login-ip" => ip,
                _ => true,
            });
            let challenge = parse_challenge(
                &json!({
                    "action": action, "step": step, "remaining_seconds": 93,
                    "username":"alex", "challenge_id":"local-token", "client_ip":source,
                })
                .to_string(),
            )
            .unwrap();
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let client = Client::loopback(listener.local_addr().unwrap());
            let server = tokio::spawn(async move {
                let (mut stream, input) = read_request(&listener, "POST", "").await;
                assert_eq!(input["action"], action);
                assert_eq!(
                    input.get("client_ip"),
                    expected.map(|ip| json!(ip)).as_ref()
                );
                assert_eq!(
                    input.get("code_validity_seconds").is_some(),
                    step == "begin" && code
                );
                // Stop at the create request without persisting a pending login.
                stream
                    .write_all(
                        b"HTTP/1.1 429 Limited\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    )
                    .await
                    .unwrap();
            });
            let result = confirm_with(&client, "test-device", &discovery, &challenge).await;
            if step == "begin" {
                assert_eq!(result.unwrap(), json!({"result":"rate_limited"}));
            } else {
                assert!(result.is_err());
            }
            server.await.unwrap();
        }
    }

    #[test]
    fn decisions_are_bound_to_the_prompt_and_challenge() {
        let mut confirm = crate::cloud::LoginConfirm {
            id: "dlc_test-confirm".into(),
            challenge_id: "bound".into(),
            status: "approved".into(),
        };
        assert!(decision(&confirm, &confirm.id, "other").is_err());
        assert!(decision(&confirm, "different", "bound").is_err());
        for (status, result) in [
            ("pending", "pending"),
            ("approved", "ok"),
            ("denied", "deny"),
            ("expired", "timeout"),
            ("cancelled", "cancelled"),
        ] {
            confirm.status = status.into();
            assert_eq!(
                decision(&confirm, &confirm.id, "bound").unwrap(),
                json!({"result":result})
            );
        }
        confirm.status = "unknown".into();
        assert!(decision(&confirm, &confirm.id, "bound").is_err());
        for id in ["", "dlc_test", "dlc_../other/path", "dlc_query?x=123"] {
            assert!(!valid_prompt(id));
        }
    }

    #[tokio::test]
    async fn code_and_link_share_one_cloud_confirmation() {
        let discovery = discovery();
        let mut challenge = parse_challenge(r#"{"action":"login","username":"alex","challenge_id":"local-token","step":"begin","remaining_seconds":93,"client_ip":"::ffff:10.200.0.23"}"#).unwrap();
        let binding = remote_challenge(&challenge);
        assert_eq!(binding.len(), 64);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client = Client::loopback(listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let id = "dlc_test-confirm";
            for (method, suffix, status, body) in [
                ("POST", "", 429, json!({"error":{"code":"rate_limited"}})),
                ("POST", "", 201, json!({"id":id,"status":"pending"})),
                (
                    "GET",
                    "/dlc_test-confirm",
                    200,
                    json!({"id":id,"challenge_id":binding,"status":"pending"}),
                ),
                (
                    "POST",
                    "/dlc_test-confirm/verify",
                    400,
                    json!({"error":{"code":"invalid_code"}}),
                ),
                (
                    "POST",
                    "/dlc_test-confirm/verify",
                    404,
                    json!({"error":{"code":"not_found"}}),
                ),
                (
                    "GET",
                    "/dlc_test-confirm",
                    200,
                    json!({"id":id,"challenge_id":binding,"status":"approved"}),
                ),
            ] {
                let (mut stream, input) = read_request(&listener, method, suffix).await;
                if method == "POST" {
                    assert_eq!(input["challenge_id"], binding);
                    assert!(!input.to_string().contains("local-token"));
                    if suffix.is_empty() {
                        assert_eq!(input["code_validity_seconds"], 93);
                        assert_eq!(input["client_ip"], "10.200.0.23");
                        assert!(input.get("code").is_none());
                    } else {
                        assert_eq!(input["code"], "001234");
                        assert!(input.get("client_ip").is_none());
                    }
                } else {
                    assert!(input.is_null());
                }
                let body = body.to_string();
                stream.write_all(format!("HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
            }
        });
        assert_eq!(
            confirm_with(&client, "test-device", &discovery, &challenge)
                .await
                .unwrap(),
            json!({"result":"rate_limited"})
        );
        let begin = confirm_with(&client, "test-device", &discovery, &challenge)
            .await
            .unwrap();
        assert_eq!(
            begin,
            json!({"result":"pending","prompt_id":"dlc_test-confirm"})
        );
        challenge.prompt_id = Some("dlc_test-confirm".into());
        for (step, code, expected) in [
            ("poll", "", "pending"),
            ("verify", "bad", "invalid_code"),
            ("verify", "001234", "invalid_code"),
            ("verify", "001234", "ok"),
        ] {
            challenge.step = step.into();
            challenge.code = code.into();
            assert_eq!(
                confirm_with(&client, "test-device", &discovery, &challenge)
                    .await
                    .unwrap(),
                json!({"result":expected})
            );
        }
        server.await.unwrap();
    }
}
