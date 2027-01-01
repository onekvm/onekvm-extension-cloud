mod userdata;
mod api_webrtc;
mod api_wire;
mod cloud;
mod video_codec;
mod config;
mod device_name;
mod endpoints;
mod mcp;
mod preview;
mod control;
mod login_confirm;
mod machine;
mod oauth;
mod session;
mod status;
mod storage;
mod ui_tunnel;

use std::{env, path::Path, sync::Arc, time::Duration};

use anyhow::{anyhow, bail, Context, Result};
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex, Notify};

use crate::{
    cloud::Client,
    config::Config,
    endpoints::Channel,
    status::RuntimeStatus,
    storage::{CloudCredential, CredentialStore, Identity},
};

const DEVICE_CAPABILITIES: &[&str] = &[
    "presence",
    "identity-ed25519",
    "login-confirm",
    "session",
    "webrtc",
    "cloud-ui-tunnel-v1",
    "cloud-api-v2",
];

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("onekvm-extension-cloud: {error:#}");
        std::process::exit(1);
    }
}

async fn run() -> Result<()> {
    let arguments: Vec<String> = env::args().skip(1).collect();
    if arguments.as_slice() == ["--health"] {
        return health();
    }
    if arguments.as_slice() == ["--status"] {
        println!(
            "{}",
            serde_json::to_string(&status::load(&storage::data_dir()))?
        );
        return Ok(());
    }
    if arguments.as_slice() == ["--confirm"] {
        return login_confirm::confirm().await;
    }
    if arguments.as_slice() == ["--cancel"] {
        return login_confirm::cancel().await;
    }
    if arguments
        .first()
        .is_some_and(|argument| argument == "--begin-oauth")
    {
        let Some(origin) = arguments.get(1) else {
            bail!("usage: onekvm-extension-cloud --begin-oauth <origin>");
        };
        if arguments.len() != 2 {
            bail!("usage: onekvm-extension-cloud --begin-oauth <origin>");
        }
        return oauth::begin_command(origin).await;
    }
    let run_once = match arguments.as_slice() {
        [] => false,
        [argument] if argument == "--once" => true,
        _ => bail!("usage: onekvm-extension-cloud [--health|--status|--once|--confirm|--cancel]"),
    };

    let root = storage::data_dir();
    storage::prepare_directory(&root).context("prepare extension data directory")?;
    let config = Config::load_runtime()?;
    let credential_store = CredentialStore::load(&root).context("load cloud credentials")?;
    let mut status = status_for_endpoint(config.endpoint(), &credential_store);
    if let Err(error) = config.validate() {
        let code = if config.validate_access().is_err() {
            "invalid_access_credentials"
        } else {
            "configuration_error"
        };
        status.set_error("Configuration error", &error.to_string(), code);
        status.publish(&root)?;
        return wait_for_configuration_change(error, run_once).await;
    }
    let client = match Client::configured(&config, &credential_store, &root) {
        Ok(client) => client,
        Err(error) => {
            status.set_error("Configuration error", &error.to_string(), error.code());
            status.publish(&root)?;
            return wait_for_configuration_change(error.into(), run_once).await;
        }
    };
    let identity = Identity::load_or_create(&root).context("load device identity")?;
    status.active_endpoint = client.origin();
    status.publish(&root)?;
    let credentials = Arc::new(Mutex::new(credential_store));
    let enrolled = Arc::new(Notify::new());
    let mut oauth_errors = None;
    if !run_once {
        let listener = oauth::bind_listener()?;
        let context = oauth::CallbackContext {
            root: root.clone(),
            client: client.clone(),
            public_key: identity.public_key_base64url(),
            manual_code_hash: config
                .binding_code(&client.origin())
                .map(enrollment_code_hash),
            credentials: Arc::clone(&credentials),
            enrolled: Arc::clone(&enrolled),
        };
        let (sender, receiver) = tokio::sync::mpsc::channel(1);
        tokio::spawn(async move {
            if let Err(error) = oauth::serve(listener, context).await {
                let _ = sender.send(error).await;
            }
        });
        oauth_errors = Some(receiver);
    }
    let mut session = None;
    let mut session_key = None;
    let mut backoff = 1;
    let mut sleep_for: u64;
    let device_names = Arc::new(Mutex::new(None));
    let (name_wake, mut name_wake_rx) = tokio::sync::watch::channel(());
    if !run_once {
        let watched = Arc::clone(&device_names);
        let wake = name_wake.clone();
        tokio::spawn(async move {
            loop {
                if let Err(error) = device_name::watch(Arc::clone(&watched), wake.clone()).await {
                    eprintln!("onekvm-extension-cloud: device name signal: {error:#}");
                    *watched.lock().await = None;
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
            }
        });
    }

    // Keep the signal subscription alive while a heartbeat is in progress.
    let mut shutdown = if run_once {
        None
    } else {
        Some(
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
                .context("listen for shutdown signal")?,
        )
    };
    loop {
        // TXT prefetch must never delay connecting to the last working host.
        client.refresh_routes();
        status.begin_connection_attempt();
        status.publish(&root)?;

        match heartbeat_cycle(
            &config,
            &client,
            &identity,
            &credentials,
            &device_names,
            &root,
            &mut status,
        )
        .await
        {
            Ok(cycle) => {
                backoff = 1;
                sleep_for = cycle.next_sleep;
                match cycle.target.filter(|_| !run_once) {
                    Some(target) => {
                        let key = target.key();
                        if session_key.as_ref() != Some(&key) {
                            stop_session(&mut session).await;
                            session = Some(tokio::spawn(session::run(target)));
                            session_key = Some(key);
                        }
                    }
                    None => {
                        stop_session(&mut session).await;
                        session_key = None;
                    }
                }
            }
            Err(error) => {
                let code = error
                    .downcast_ref::<cloud::Error>()
                    .map(cloud::Error::code)
                    .unwrap_or("request_failed");
                let unauthorized = error
                    .downcast_ref::<cloud::Error>()
                    .is_some_and(|error| error.is_unauthorized())
                    && code != "invalid_enrollment_code";
                if unauthorized {
                    stop_session(&mut session).await;
                    session_key = None;
                }
                let state = if unauthorized {
                    "Authentication failed"
                } else {
                    "Offline"
                };
                status.set_error(state, &format!("{error:#}"), code);
                sleep_for = if client.is_official()
                    && error
                        .downcast_ref::<cloud::Error>()
                        .is_some_and(cloud::Error::transport_failed)
                {
                    let wait = backoff;
                    backoff = (backoff * 2).min(config.heartbeat_interval());
                    wait
                } else {
                    config.heartbeat_interval()
                };
            }
        }
        status.publish(&root)?;

        let Some(shutdown) = &mut shutdown else {
            return Ok(());
        };
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(sleep_for)) => {}
            _ = name_wake_rx.changed() => {}
            _ = enrolled.notified() => {}
            error = recv_oauth_error(&mut oauth_errors) => {
                return Err(error).context("OAuth callback server");
            }
            _ = shutdown.recv() => {
                stop_session(&mut session).await;
                status.connection_state = "Disconnected".into();
                status.publish(&root)?;
                return Ok(());
            }
        }
    }
}

async fn stop_session(session: &mut Option<tokio::task::JoinHandle<()>>) {
    if let Some(handle) = session.take() {
        handle.abort();
        let _ = handle.await;
    }
}

struct Cycle {
    target: Option<session::SessionTarget>,
    next_sleep: u64,
}

async fn recv_oauth_error(
    receiver: &mut Option<tokio::sync::mpsc::Receiver<anyhow::Error>>,
) -> anyhow::Error {
    match receiver {
        Some(receiver) => receiver
            .recv()
            .await
            .unwrap_or_else(|| anyhow!("OAuth callback server stopped")),
        None => std::future::pending().await,
    }
}

async fn heartbeat_cycle(
    config: &Config,
    client: &Client,
    identity: &Identity,
    credentials: &Mutex<CredentialStore>,
    names: &Mutex<Option<String>>,
    root: &Path,
    status: &mut RuntimeStatus,
) -> Result<Cycle> {
    let (client, discovery) = client.connect(Channel::Http).await?;
    status.connected_via = client.transport_origin().to_owned();
    status.instance_name = discovery.name.clone();
    status.capabilities = discovery.capabilities.clone();
    status.auth_methods = discovery.auth_methods.clone();
    status.web_app_url = discovery.web_app_url.clone();
    status.device_access = discovery
        .device_access
        .clone()
        .unwrap_or_else(|| "auto".into());
    if !discovery.supports("device-enrollment") || !discovery.supports("device-heartbeat") {
        bail!("cloud instance does not advertise device enrollment and heartbeat support");
    }

    let endpoint_origin = client.origin();
    let code = config.binding_code(&endpoint_origin);
    let existing = {
        let guard = credentials.lock().await;
        guard
            .find(&endpoint_origin, &discovery.instance_id)
            .cloned()
    };
    let previous_hash = existing.as_ref().map(|c| c.enrollment_code_hash.as_str());
    let credential = if let Some((code, enrollment_hash)) = pending_binding(code, previous_hash) {
        status.connection_state = "Enrolling".into();
        status.publish(root)?;
        let attempt = if client.is_official() {
            Some(
                storage::EnrollmentAttempt::begin(root, &enrollment_hash)?
                    .ok_or(cloud::Error::EnrollmentUncertain)?,
            )
        } else {
            None
        };
        let result = client
            .enroll(
                &discovery,
                code,
                &cloud::enrollment_device_name(&machine::hostname()),
                &identity.public_key_base64url(),
            )
            .await;
        if let Err(error) = &result {
            if error.enrollment_rejected_or_unsent() {
                if let Some(attempt) = &attempt {
                    attempt.clear()?;
                }
            } else if attempt.is_some() {
                return Err(cloud::Error::EnrollmentUncertain.into());
            }
        }
        let result = result?;
        let credential = CloudCredential {
            endpoint_origin: endpoint_origin.clone(),
            instance_id: discovery.instance_id.clone(),
            device_id: result.device.id,
            device_credential: result.device_credential,
            enrollment_code_hash: enrollment_hash,
        };
        let mut guard = credentials.lock().await;
        guard
            .persist(root, credential.clone())
            .context("save cloud credential")?;
        if let Some(attempt) = attempt {
            attempt.clear()?;
        }
        credential
    } else if let Some(credential) = existing {
        credential
    } else {
        client.succeeded(Channel::Http);
        status.connection_state = if config.endpoint_mode == "official" {
            "Waiting for OneKVM Cloud sign-in".into()
        } else {
            "Waiting for enrollment code".into()
        };
        status.enrolled = Some(false);
        status.device_id = "—".into();
        status.clear_error();
        return Ok(waiting(config));
    };

    status.enrolled = Some(true);
    status.device_id = credential.device_id.clone();
    let mut capabilities = DEVICE_CAPABILITIES.to_vec();
    if config.zero_trust {
        capabilities.push("zero-trust");
    } else {
        if config.allow_screenshot {
            capabilities.push("screenshot");
        }
        if config.allow_readonly_stream {
            capabilities.push("readonly-stream");
        }
        if config.allow_mcp {
            capabilities.push("mcp");
        }
    }
    let signaled = names.lock().await.clone().unwrap_or_default();
    let local_name = if signaled.is_empty() {
        match crate::ui_tunnel::personalization_device_name().await {
            Ok(name) => name,
            Err(error) => {
                eprintln!("onekvm-extension-cloud: read personalization name: {error:#}");
                String::new()
            }
        }
    } else {
        signaled
    };
    let name_revision = crate::storage::load_name_revision(root);
    let result = client
        .heartbeat(
            &credential.device_credential,
            &capabilities,
            discovery.supports("device-ui"),
            &local_name,
            name_revision,
        )
        .await?;
    if result.device_id != credential.device_id {
        bail!("heartbeat response returned a different device identity");
    }
    if result.next_heartbeat_in == 0 {
        bail!("heartbeat response contains an invalid retry interval");
    }
    client.succeeded(Channel::Http);
    let stored_revision = crate::storage::load_name_revision(root);
    if result.name_revision >= stored_revision {
        let unchanged = result.name.is_empty() || result.name == local_name;
        let applied = unchanged
            || crate::ui_tunnel::set_personalization_device_name(&result.name)
                .await
                .is_ok();
        if applied {
            let _ = crate::storage::save_name_revision_at_least(root, result.name_revision);
        }
    }
    status.connection_state = "Online".into();
    status.last_heartbeat = result.accepted_at;
    status.clear_error();
    let next_sleep = config.next_heartbeat_sleep(result.next_heartbeat_in);
    if !discovery.supports("device-session") {
        return Ok(Cycle {
            target: None,
            next_sleep,
        });
    }
    Ok(Cycle {
        target: Some(session::SessionTarget {
            websocket_url: session::websocket_url(&discovery, client.transport_origin())?,
            credential: credential.device_credential,
            access_headers: client.access_headers(),
            official: client.is_official().then_some(client),
        }),
        next_sleep,
    })
}

fn status_for_endpoint(endpoint: &str, credentials: &CredentialStore) -> RuntimeStatus {
    let origin = Client::new(endpoint)
        .map(|client| client.origin())
        .unwrap_or_else(|_| endpoint.to_owned());
    let mut status = RuntimeStatus::new(&origin);
    if let Some(credential) = credentials.for_origin(&origin) {
        status.enrolled = Some(true);
        status.device_id = credential.device_id.clone();
    }
    status
}

async fn wait_for_configuration_change(error: anyhow::Error, run_once: bool) -> Result<()> {
    if run_once {
        return Err(error);
    }
    // The host restarts this service after settings are saved. Remaining alive
    // keeps a recoverable configuration error from becoming a host failure.
    tokio::signal::ctrl_c()
        .await
        .context("wait for configuration update")
}

fn waiting(config: &Config) -> Cycle {
    Cycle {
        target: None,
        next_sleep: config.heartbeat_interval(),
    }
}

fn pending_binding<'a>(
    code: Option<&'a str>,
    previous_hash: Option<&str>,
) -> Option<(&'a str, String)> {
    let code = code?;
    let hash = enrollment_code_hash(code);
    (previous_hash != Some(hash.as_str())).then_some((code, hash))
}

fn enrollment_code_hash(code: &str) -> String {
    let digest = Sha256::digest(code.trim().to_ascii_uppercase().as_bytes());
    format!("{digest:x}")
}

fn health() -> Result<()> {
    let config = Config::load()?;
    let root = storage::data_dir();
    status::check_health(&root, config.heartbeat_interval()).context("cloud worker health")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enrollment_code_hash_is_normalized() {
        assert_eq!(
            enrollment_code_hash(" abc-def "),
            enrollment_code_hash("ABC-DEF")
        );
    }

    #[test]
    fn only_a_new_manual_code_starts_enrollment() {
        assert!(pending_binding(None, None).is_none());
        let (_, hash) = pending_binding(Some("abc"), None).unwrap();
        assert!(pending_binding(None, Some(&hash)).is_none());
        assert!(pending_binding(Some(" ABC "), Some(&hash)).is_none());
        assert!(pending_binding(Some("replacement"), Some(&hash)).is_some());
    }

    #[test]
    fn official_upgrade_does_not_report_a_previous_service_as_enrolled() {
        let mut store = CredentialStore::default();
        store.replace(CloudCredential {
            endpoint_origin: "https://previous.example.test/".into(),
            instance_id: "previous".into(),
            device_id: "fixture-device-old".into(),
            device_credential: "fixture-credential-old".into(),
            enrollment_code_hash: String::new(),
        });
        let status = status_for_endpoint(config::OFFICIAL_ENDPOINT, &store);
        assert_eq!(status.active_endpoint, "https://cloud.onekvm.org/");
        assert_ne!(status.enrolled, Some(true));
        assert_ne!(status.device_id, "fixture-device-old");
    }

    #[test]
    fn configuration_errors_preserve_existing_enrollment_status() {
        let mut credentials = CredentialStore::default();
        credentials.replace(CloudCredential {
            endpoint_origin: "https://cloud.example/".into(),
            instance_id: "instance-a".into(),
            device_id: "fixture-device".into(),
            device_credential: "fixture-credential".into(),
            enrollment_code_hash: String::new(),
        });

        let status = status_for_endpoint("https://cloud.example", &credentials);
        assert_eq!(status.active_endpoint, "https://cloud.example/");
        assert_eq!(status.enrolled, Some(true));
        assert_eq!(status.device_id, "fixture-device");
    }
}
