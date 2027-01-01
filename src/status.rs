use std::{
    fs, io,
    path::Path,
    time::{Duration, SystemTime},
};

use serde::{Deserialize, Serialize};

use crate::storage::{runtime_dir, write_json};

const RUNTIME_STATUS_FILE: &str = "runtime-status.json";
const SETTINGS_OUTPUT_FILE: &str = "settings-output.json";

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct RuntimeStatus {
    pub connection_state: String,
    pub active_endpoint: String,
    // The physical HTTP route is display-only. Settings, browser actions and
    // credential selection always use the logical active_endpoint.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub connected_via: String,
    pub instance_name: String,
    #[serde(default)]
    pub enrolled: Option<bool>,
    pub device_id: String,
    pub last_heartbeat: String,
    pub last_error: String,
    #[serde(default)]
    pub error_code: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub auth_methods: Vec<String>,
    #[serde(default)]
    pub web_app_url: String,
    #[serde(default)]
    pub device_access: String,
}

impl RuntimeStatus {
    pub fn new(endpoint: &str) -> Self {
        Self {
            connection_state: "Starting".into(),
            active_endpoint: endpoint.into(),
            connected_via: String::new(),
            instance_name: "—".into(),
            enrolled: Some(false),
            device_id: "—".into(),
            last_heartbeat: "Never".into(),
            last_error: "None".into(),
            error_code: String::new(),
            capabilities: Vec::new(),
            auth_methods: Vec::new(),
            web_app_url: String::new(),
            device_access: String::new(),
        }
    }

    pub fn set_error(&mut self, state: &str, error: &str, code: &str) {
        self.connection_state = state.into();
        self.last_error = truncate(&error.replace(['\r', '\n'], " "), 4096);
        self.error_code = code.into();
    }

    pub fn clear_error(&mut self) {
        self.last_error = "None".into();
        self.error_code.clear();
    }

    pub fn begin_connection_attempt(&mut self) {
        // A retry is not recovery, and routine heartbeats do not take us offline.
        if self.last_error == "None" && self.connection_state != "Online" {
            self.connection_state = "Connecting".into();
        }
    }

    pub fn publish(&self, root: &Path) -> io::Result<()> {
        write_json(&runtime_dir(root).join(RUNTIME_STATUS_FILE), self, 0o600)?;
        let output = serde_json::json!({
            "connection_state": self.connection_state,
            "active_endpoint": self.active_endpoint,
            "instance_name": self.instance_name,
            "enrolled": self.enrolled,
            "device_id": self.device_id,
            "last_heartbeat": self.last_heartbeat,
            "last_error": self.last_error,
            "error_code": self.error_code,
        });
        let path = std::env::var_os("ONEKVM_EXTENSION_SETTINGS_OUTPUT")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| runtime_dir(root).join(SETTINGS_OUTPUT_FILE));
        write_json(&path, &output, 0o640)
    }
}

pub fn load(root: &Path) -> RuntimeStatus {
    let path = runtime_dir(root).join(RUNTIME_STATUS_FILE);
    let Ok(data) = fs::read(&path) else {
        return RuntimeStatus {
            connection_state: "Not started".into(),
            active_endpoint: "—".into(),
            instance_name: "—".into(),
            enrolled: Some(false),
            device_id: "—".into(),
            last_heartbeat: "Never".into(),
            last_error: "None".into(),
            error_code: String::new(),
            ..RuntimeStatus::new("—")
        };
    };
    serde_json::from_slice(&data).unwrap_or_else(|_| RuntimeStatus {
        connection_state: "Configuration error".into(),
        active_endpoint: "—".into(),
        instance_name: "—".into(),
        enrolled: Some(false),
        device_id: "—".into(),
        last_heartbeat: "Never".into(),
        last_error: "runtime status is invalid".into(),
        error_code: "invalid_response".into(),
        ..RuntimeStatus::new("—")
    })
}

pub fn check_health(root: &Path, heartbeat_seconds: u64) -> io::Result<()> {
    let metadata = fs::metadata(runtime_dir(root).join(RUNTIME_STATUS_FILE))?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "runtime status is not a regular file",
        ));
    }
    let age = SystemTime::now()
        .duration_since(metadata.modified()?)
        .unwrap_or(Duration::ZERO);
    let maximum_age = Duration::from_secs(heartbeat_seconds.saturating_mul(3).max(90) + 30);
    if age > maximum_age {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "cloud worker status is stale",
        ));
    }
    Ok(())
}

fn truncate(value: &str, maximum_bytes: usize) -> String {
    if value.len() <= maximum_bytes {
        return value.into();
    }
    let mut end = maximum_bytes;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    value[..end].into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_status_file_is_not_started() {
        let root = std::env::temp_dir().join(format!("onekvm-cloud-status-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let status = load(&root);
        assert_eq!(status.connection_state, "Not started");
        assert_eq!(status.device_id, "—");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn published_status_round_trips() {
        let root =
            std::env::temp_dir().join(format!("onekvm-cloud-status-pub-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let mut status = RuntimeStatus::new("https://cloud.example.test/");
        status.connection_state = "Online".into();
        status.connected_via = "https://edge.example.test/".into();
        status.enrolled = Some(true);
        status.device_id = "dev_example".into();
        status.capabilities = vec!["device-ui".into()];
        status.device_access = "none".into();
        status.publish(&root).unwrap();
        let loaded = load(&root);
        assert_eq!(loaded.connection_state, "Online");
        assert_eq!(loaded.active_endpoint, "https://cloud.example.test/");
        assert_eq!(loaded.connected_via, "https://edge.example.test/");
        assert_eq!(loaded.enrolled, Some(true));
        assert_eq!(loaded.device_id, "dev_example");
        assert_eq!(loaded.capabilities, ["device-ui"]);
        assert_eq!(loaded.device_access, "none");
        // The host validates this separate output against the manifest before
        // loading the page. Negotiation metadata belongs to the status method.
        let manifest: serde_json::Value =
            serde_json::from_str(include_str!("../manifest.json.in")).unwrap();
        let output: serde_json::Value =
            serde_json::from_slice(&fs::read(root.join(SETTINGS_OUTPUT_FILE)).unwrap()).unwrap();
        for key in output.as_object().unwrap().keys() {
            assert_eq!(
                manifest["settings_schema"]["properties"][key]["readOnly"],
                true
            );
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn truncation_preserves_utf8() {
        let result = truncate(&"云".repeat(2000), 4096);
        assert!(result.len() <= 4096);
        assert!(result.is_char_boundary(result.len()));
    }

    #[test]
    fn old_status_without_new_fields_remains_readable() {
        let mut value =
            serde_json::to_value(RuntimeStatus::new("https://cloud.example.test")).unwrap();
        for field in [
            "error_code",
            "enrolled",
            "capabilities",
            "auth_methods",
            "web_app_url",
            "device_access",
        ] {
            value.as_object_mut().unwrap().remove(field);
        }
        let loaded: RuntimeStatus = serde_json::from_value(value).unwrap();
        assert_eq!(loaded.error_code, "");
        assert!(loaded.connected_via.is_empty());
        assert_eq!(loaded.enrolled, None);
        assert!(loaded.capabilities.is_empty());
        assert!(loaded.device_access.is_empty());
    }

    #[test]
    fn recovery_clears_both_error_and_code() {
        let mut status = RuntimeStatus::new("https://cloud.example.test");
        status.set_error(
            "Offline",
            "operation timed out\nrequest failed",
            "network_timeout",
        );
        assert_eq!(status.last_error, "operation timed out request failed");
        assert_eq!(status.error_code, "network_timeout");
        status.clear_error();
        assert_eq!(status.last_error, "None");
        assert_eq!(status.error_code, "");
    }

    #[test]
    fn retries_preserve_failures_and_routine_heartbeats_preserve_online() {
        let mut status = RuntimeStatus::new("https://cloud.example.test");
        status.begin_connection_attempt();
        assert_eq!(status.connection_state, "Connecting");
        status.set_error("Offline", "operation timed out", "network_timeout");
        status.begin_connection_attempt();
        assert_eq!(status.connection_state, "Offline");
        assert_eq!(status.last_error, "operation timed out");
        assert_eq!(status.error_code, "network_timeout");
        status.clear_error();
        status.connection_state = "Online".into();
        status.begin_connection_attempt();
        assert_eq!(status.connection_state, "Online");
    }
}
