//! Hardware model reported to OneKVM Cloud. The label matches the device UI:
//! vendor, product name, then a formatted board variant such as PCIe.
use std::{env, fs, path::Path};

const DEFAULT_PROFILE_PATH: &str = "/usr/share/onekvm/machine.json";
const DEFAULT_HARDWARE_PATH: &str = "/run/onekvm/hardware.json";

pub(crate) fn hostname() -> String {
    std::fs::read_to_string("/etc/hostname")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .or_else(env_hostname)
        .unwrap_or_else(|| "onekvm".into())
}

fn env_hostname() -> Option<String> {
    std::env::var("HOSTNAME")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

pub fn device_model() -> String {
    let profile = env_path("ONEKVM_MACHINE_PROFILE_PATH", DEFAULT_PROFILE_PATH);
    let hardware = env_path("ONEKVM_MACHINE_HARDWARE_PATH", DEFAULT_HARDWARE_PATH);
    read_device_model(Path::new(&profile), Path::new(&hardware))
}

pub fn read_device_model(profile_path: &Path, hardware_path: &Path) -> String {
    let Ok(bytes) = fs::read(profile_path) else {
        return String::new();
    };
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return String::new();
    };
    let vendor = string_field(&value, "vendor");
    let name = string_field(&value, "name");
    let machine = string_field(&value, "machine");
    let mut variant = string_field(&value, "variant");
    if machine == "nanokvm" {
        if let Some(hardware_variant) = loaded_hardware_variant(hardware_path) {
            variant = hardware_variant;
        }
    }
    compose_model(&vendor, &name, &machine, &variant)
}

fn env_path(key: &str, fallback: &str) -> String {
    env::var(key)
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| fallback.to_string())
}

fn string_field(value: &serde_json::Value, key: &str) -> String {
    value
        .get(key)
        .and_then(|item| item.as_str())
        .unwrap_or("")
        .trim()
        .to_string()
}

fn loaded_hardware_variant(path: &Path) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let variant = string_field(&value, "variant");
    match variant.to_ascii_lowercase().as_str() {
        "cube" | "pcie" | "lite" => Some(variant),
        _ => None,
    }
}

fn compose_model(vendor: &str, name: &str, machine: &str, variant: &str) -> String {
    let mut label = if !name.is_empty() {
        name.to_string()
    } else {
        machine.to_string()
    };
    if !vendor.is_empty()
        && !name.is_empty()
        && !name
            .to_ascii_lowercase()
            .starts_with(&vendor.to_ascii_lowercase())
    {
        label = format!("{vendor} {name}");
    }
    let variant = format_model_variant(variant.trim());
    let combined = match (label.is_empty(), variant.is_empty()) {
        (true, true) => String::new(),
        (true, false) => variant,
        (false, true) => label,
        (false, false) => format!("{label} {variant}"),
    };
    combined
        .chars()
        .filter(|char| !char.is_control())
        .take(128)
        .collect()
}

fn format_model_variant(variant: &str) -> String {
    match variant.to_ascii_lowercase().as_str() {
        "" => String::new(),
        "pcie" | "atx" => "PCIe".to_string(),
        "cube" => "Cube".to_string(),
        "desk" => "Desk".to_string(),
        _ => variant.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn temp_dir() -> std::path::PathBuf {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "onekvm-cloud-model-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn reads_the_profile_and_lets_hardware_replace_the_variant() {
        let dir = temp_dir();
        let profile = dir.join("machine.json");
        let hardware = dir.join("hardware.json");
        fs::write(
            &profile,
            r#"{"vendor":"Sipeed","name":"NanoKVM","machine":"nanokvm","variant":"lite"}"#,
        )
        .unwrap();
        fs::write(&hardware, r#"{"variant":"pcie","revision":"1"}"#).unwrap();
        assert_eq!(
            read_device_model(&profile, &hardware),
            "Sipeed NanoKVM PCIe"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_hardware_keeps_the_profile_variant() {
        let dir = temp_dir();
        let profile = dir.join("machine.json");
        fs::write(
            &profile,
            r#"{"vendor":"Sipeed","name":"NanoKVM","machine":"nanokvm","variant":"cube"}"#,
        )
        .unwrap();
        assert_eq!(
            read_device_model(&profile, &dir.join("missing.json")),
            "Sipeed NanoKVM Cube"
        );
        fs::write(dir.join("hardware.json"), r#"{"variant":"nope"}"#).unwrap();
        assert_eq!(
            read_device_model(&profile, &dir.join("hardware.json")),
            "Sipeed NanoKVM Cube"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pico_and_broken_files_stay_safe() {
        let dir = temp_dir();
        let profile = dir.join("machine.json");
        fs::write(
            &profile,
            r#"{"vendor":"Luckfox","name":"PicoKVM","machine":"picokvm"}"#,
        )
        .unwrap();
        assert_eq!(
            read_device_model(&profile, &dir.join("hardware.json")),
            "Luckfox PicoKVM"
        );
        fs::write(&profile, "not-json").unwrap();
        assert_eq!(read_device_model(&profile, &dir.join("hardware.json")), "");
        assert_eq!(
            read_device_model(&dir.join("missing.json"), &dir.join("hardware.json")),
            ""
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
