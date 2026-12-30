use std::sync::Arc;

use anyhow::{Context, Result};
use futures_util::StreamExt;
use tokio::sync::{Mutex, watch};
use zbus::proxy;

#[proxy(
    interface = "org.onekvm.Core1.Status",
    default_service = "org.onekvm.Core1",
    default_path = "/org/onekvm/Core1/Status",
    gen_blocking = false
)]
trait DeviceName {
    #[zbus(signal, name = "DeviceNameChanged")]
    fn device_name_changed(&self, device_name: &str) -> zbus::Result<()>;
}

/// Listen for personalization renames. A dropped bus clears the cached name so
/// the next heartbeat reads it from Core again.
pub async fn watch(
    names: Arc<Mutex<Option<String>>>,
    wake: watch::Sender<()>,
) -> Result<()> {
    let connection = zbus::Connection::system()
        .await
        .context("connect to the system bus")?;
    let proxy = DeviceNameProxy::new(&connection)
        .await
        .context("open Core status")?;
    let mut signals = proxy
        .receive_device_name_changed()
        .await
        .context("subscribe to device name")?;
    while let Some(signal) = signals.next().await {
        let name = signal
            .args()
            .context("read device name signal")?
            .device_name
            .trim()
            .to_string();
        if name.is_empty() {
            continue;
        }
        *names.lock().await = Some(name);
        let _ = wake.send(());
    }
    anyhow::bail!("device name signal stream ended")
}
