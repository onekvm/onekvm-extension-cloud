use std::{env, fmt, fs, path::PathBuf};

use anyhow::{bail, Context, Result};
use serde::Deserialize;

pub const OFFICIAL_ENDPOINT: &str = "https://cloud.onekvm.org";
pub const OFFICIAL_HEARTBEAT_SECONDS: u64 = 30;

#[derive(Clone, Deserialize)]
pub struct Config {
    pub service_enabled: bool,
    pub endpoint_mode: String,
    pub custom_endpoint: String,
    #[serde(default)]
    pub cloudflare_access_origin: String,
    #[serde(default)]
    // Retained for stored settings compatibility; discovery decides whether
    // Access is required, and a complete identity is used automatically.
    pub cloudflare_access_enabled: bool,
    #[serde(default)]
    pub cloudflare_access_client_id: String,
    #[serde(default)]
    pub cloudflare_access_client_secret: String,
    pub enrollment_code: String,
    #[serde(default)]
    pub enrollment_origin: String,
    pub heartbeat_seconds: u64,
    /// The cloud may ask this device for one still image.
    #[serde(default)]
    pub allow_screenshot: bool,
    /// The cloud may keep asking for stills and show them as a read-only view.
    /// This does not grant keyboard, mouse, or a logged-in device session.
    #[serde(default)]
    pub allow_readonly_stream: bool,
    /// The cloud may call this device's MCP plugin. The plugin's own token
    /// still protects direct network access.
    #[serde(default)]
    pub allow_mcp: bool,
    /// Remote view and MCP stay unavailable while this is on, even if their
    /// individual switches were saved on.
    #[serde(default)]
    pub zero_trust: bool,
}

impl fmt::Debug for Config {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Config")
            .field("service_enabled", &self.service_enabled)
            .field("endpoint_mode", &self.endpoint_mode)
            .field("custom_endpoint", &self.custom_endpoint)
            .field("cloudflare_access_enabled", &self.cloudflare_access_enabled)
            .field(
                "cloudflare_access_client_id_configured",
                &!self.cloudflare_access_client_id.trim().is_empty(),
            )
            .field(
                "cloudflare_access_client_secret_configured",
                &!self.cloudflare_access_client_secret.trim().is_empty(),
            )
            .field(
                "enrollment_code_configured",
                &!self.enrollment_code.trim().is_empty(),
            )
            .field("heartbeat_seconds", &self.heartbeat_seconds)
            .field("allow_screenshot", &self.allow_screenshot)
            .field("allow_readonly_stream", &self.allow_readonly_stream)
            .field("allow_mcp", &self.allow_mcp)
            .field("zero_trust", &self.zero_trust)
            .finish()
    }
}

impl Config {
    fn read() -> Result<Self> {
        let directory = env::var_os("ONEKVM_EXTENSION_CONFIG")
            .map(PathBuf::from)
            .context("ONEKVM_EXTENSION_CONFIG is not set")?;
        let data = fs::read(directory.join("config.json")).context("read config.json")?;
        serde_json::from_slice(&data).context("decode config.json")
    }

    // Older installations stored an unscoped Service Token for the former
    // endpoint. Only a pair saved for the current origin may leave this device.
    fn access_applies(&self) -> bool {
        self.endpoint_mode == "official" && self.cloudflare_access_origin == OFFICIAL_ENDPOINT
    }

    pub fn load() -> Result<Self> {
        let config = Self::read()?;
        config.validate()?;
        Ok(config)
    }

    pub fn load_runtime() -> Result<Self> {
        Self::read()
    }

    pub fn validate(&self) -> Result<()> {
        if !self.service_enabled {
            bail!("service is disabled");
        }
        if !(15..=300).contains(&self.heartbeat_seconds) {
            bail!("heartbeat_seconds must be from 15 to 300");
        }
        match self.endpoint_mode.as_str() {
            "official" => {}
            "custom" if self.custom_endpoint.trim().is_empty() => {
                bail!("custom_endpoint is required in custom mode")
            }
            "custom" => {}
            _ => bail!("endpoint_mode must be official or custom"),
        }
        self.validate_access()
    }

    pub fn validate_access(&self) -> Result<()> {
        if self.access_applies() {
            // An empty identity means automatic discovery, not an Access bypass.
            // Access-enabled clouds are rejected by the client until an identity
            // is configured. Validate a supplied identity as an inseparable pair.
            if self.cloudflare_access_client_id.trim().is_empty()
                != self.cloudflare_access_client_secret.trim().is_empty()
            {
                bail!("Cloudflare Access client ID and secret must be configured together");
            }
            if self.cloudflare_access_client_id.len() > 256 {
                bail!("Cloudflare Access client ID exceeds 256 bytes");
            }
            if self.cloudflare_access_client_secret.len() > 512 {
                bail!("Cloudflare Access client secret exceeds 512 bytes");
            }
        }
        Ok(())
    }

    pub fn endpoint(&self) -> &str {
        if self.endpoint_mode == "custom" {
            self.custom_endpoint.trim()
        } else {
            OFFICIAL_ENDPOINT
        }
    }

    /// Match the canonical client origin, including any non-default port.
    /// Before origin binding, only custom endpoints accepted manual codes.
    pub fn binding_code(&self, client_origin: &str) -> Option<&str> {
        let code = self.enrollment_code.trim();
        let matches = if self.enrollment_origin.is_empty() {
            self.endpoint_mode == "custom"
        } else {
            self.enrollment_origin == client_origin.trim_end_matches('/')
        };
        (matches && !code.is_empty()).then_some(code)
    }

    pub fn heartbeat_interval(&self) -> u64 {
        if self.endpoint_mode == "official" {
            OFFICIAL_HEARTBEAT_SECONDS
        } else {
            self.heartbeat_seconds
        }
    }

    pub fn cloudflare_access(&self) -> Option<(&str, &str)> {
        (self.access_applies()
            && !self.cloudflare_access_client_id.trim().is_empty()
            && !self.cloudflare_access_client_secret.trim().is_empty())
        .then_some((
            self.cloudflare_access_client_id.trim(),
            self.cloudflare_access_client_secret.trim(),
        ))
    }

    /// Official mode follows the interval reported by the endpoint. A stored
    /// setting cannot override it. Custom mode keeps the configured interval.
    pub fn next_heartbeat_sleep(&self, reported: u64) -> u64 {
        if self.endpoint_mode == "official" {
            if (15..=300).contains(&reported) {
                reported
            } else {
                OFFICIAL_HEARTBEAT_SECONDS
            }
        } else {
            self.heartbeat_seconds
        }
    }
}

pub fn media_allowed(config: &Config, purpose: &str) -> bool {
    if config.zero_trust {
        return false;
    }
    match purpose {
        "snapshot" => config.allow_screenshot,
        "stream" => config.allow_readonly_stream,
        _ => false,
    }
}

pub fn mcp_allowed(config: &Config) -> bool {
    !config.zero_trust && config.allow_mcp
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> Config {
        Config {
            service_enabled: true,
            endpoint_mode: "official".into(),
            custom_endpoint: String::new(),
            cloudflare_access_origin: OFFICIAL_ENDPOINT.into(),
            cloudflare_access_enabled: true,
            cloudflare_access_client_id: "fixture-client".into(),
            cloudflare_access_client_secret: "fixture-secret".into(),
            enrollment_code: String::new(),
            enrollment_origin: String::new(),
            heartbeat_seconds: 30,
            allow_screenshot: false,
            allow_readonly_stream: false,
            allow_mcp: false,
            zero_trust: false,
        }
    }

    #[test]
    fn media_permissions_default_off_and_decode_when_present() {
        let value = config();
        assert!(!value.allow_screenshot);
        assert!(!value.allow_readonly_stream);
        assert!(!value.allow_mcp);
        assert!(!super::media_allowed(&value, "snapshot"));
        assert!(!super::media_allowed(&value, "stream"));
        let mut enabled = value;
        enabled.allow_screenshot = true;
        assert!(super::media_allowed(&enabled, "snapshot"));
        assert!(!super::media_allowed(&enabled, "stream"));
        enabled.allow_readonly_stream = true;
        assert!(super::media_allowed(&enabled, "stream"));
        assert!(!super::media_allowed(&enabled, "other"));
    }

    #[test]
    fn zero_trust_refuses_cloud_visible_features() {
        let mut value = config();
        value.allow_screenshot = true;
        value.allow_readonly_stream = true;
        value.allow_mcp = true;
        value.zero_trust = true;
        assert!(!super::media_allowed(&value, "snapshot"));
        assert!(!super::media_allowed(&value, "stream"));
        assert!(!super::mcp_allowed(&value));
        value.zero_trust = false;
        assert!(super::media_allowed(&value, "snapshot"));
        assert!(super::mcp_allowed(&value));
    }

    #[test]
    fn official_mode_uses_built_in_endpoint() {
        assert_eq!(config().endpoint(), OFFICIAL_ENDPOINT);
    }

    #[test]
    fn official_upgrades_ignore_old_tokens_and_binding_codes() {
        for origin in ["", "https://previous.example.test"] {
            let mut value = config();
            value.cloudflare_access_origin = origin.into();
            value.enrollment_origin = origin.into();
            value.enrollment_code = "old-code".into();
            assert_eq!(value.endpoint(), "https://cloud.onekvm.org");
            assert!(value.cloudflare_access().is_none());
            assert!(value.binding_code(&format!("{}/", value.endpoint())).is_none());
            value.cloudflare_access_client_secret.clear();
            assert!(value.validate().is_ok());
        }
    }

    #[test]
    fn manual_binding_tracks_the_selected_service() {
        let mut value = config();
        let official = format!("{OFFICIAL_ENDPOINT}/");
        assert_eq!(value.binding_code(&official), None);
        value.enrollment_code = " test ".into();
        assert_eq!(value.binding_code(&official), None);
        value.enrollment_origin = OFFICIAL_ENDPOINT.into();
        assert_eq!(value.binding_code(&official), Some("test"));
        value.endpoint_mode = "custom".into();
        let custom = "https://cloud.example:8443/";
        assert_eq!(value.binding_code(custom), None);
        value.enrollment_origin = "https://cloud.example:8443".into();
        assert_eq!(value.binding_code(custom), Some("test"));
        assert_eq!(value.binding_code("https://cloud.example/"), None);
        value.enrollment_origin.clear();
        assert_eq!(value.binding_code(custom), Some("test"));
        value.enrollment_code = "   ".into();
        assert_eq!(value.binding_code(custom), None);
    }

    #[test]
    fn custom_mode_requires_an_endpoint() {
        let mut value = config();
        value.endpoint_mode = "custom".into();
        assert!(value.validate().is_err());
        value.custom_endpoint = "https://cloud.example.test".into();
        assert!(value.validate().is_ok());
        assert_eq!(value.endpoint(), "https://cloud.example.test");
    }

    #[test]
    fn ignores_host_published_read_only_settings() {
        let value: Config = serde_json::from_value(serde_json::json!({
            "service_enabled": true,
            "endpoint_mode": "official",
            "custom_endpoint": "",
            "enrollment_code": "",
            "device_name": "kept for older configs",
            "heartbeat_seconds": 30,
            "active_endpoint": "https://cloud.example.test/",
            "connection_state": "Online"
        }))
        .unwrap();
        assert_eq!(value.endpoint(), OFFICIAL_ENDPOINT);
        assert!(value.validate().is_ok());
    }

    #[test]
    fn official_endpoint_discovers_access_requirements_and_validates_supplied_pairs() {
        let mut value = config();
        value.cloudflare_access_enabled = false;
        assert!(value.validate().is_ok());
        value.cloudflare_access_client_id.clear();
        value.cloudflare_access_client_secret.clear();
        assert!(value.validate().is_ok());
        assert!(value.cloudflare_access().is_none());

        value.cloudflare_access_enabled = true;
        value.cloudflare_access_client_secret = "fixture-secret".into();
        value.cloudflare_access_client_id.clear();
        assert!(value.validate().is_err());
        value.cloudflare_access_client_id = "fixture-client".into();
        value.cloudflare_access_client_secret.clear();
        assert!(value.validate().is_err());
        value.cloudflare_access_client_secret = "fixture-secret".into();
        assert!(value.validate().is_ok());
        assert_eq!(value.cloudflare_access(), Some(("fixture-client", "fixture-secret")));

        value.endpoint_mode = "custom".into();
        value.custom_endpoint = "https://cloud.example.test".into();
        value.cloudflare_access_client_secret.clear();
        assert!(value.validate().is_ok());
        assert!(value.cloudflare_access().is_none());
    }

    #[test]
    fn official_heartbeat_ignores_the_stored_interval() {
        let mut value = config();
        value.heartbeat_seconds = 120;
        assert_eq!(value.heartbeat_interval(), 30);
        assert_eq!(value.next_heartbeat_sleep(45), 45);
        assert_eq!(value.next_heartbeat_sleep(0), 30);
        value.endpoint_mode = "custom".into();
        value.custom_endpoint = "https://cloud.example.test".into();
        assert_eq!(value.heartbeat_interval(), 120);
        assert_eq!(value.next_heartbeat_sleep(45), 120);
    }
}
