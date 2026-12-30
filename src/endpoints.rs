//! Device transport hints for the single official service. No DNS result,
//! stored preference or discovery URL may change the logical credential key.
mod dns;

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};

use serde::{Deserialize, Serialize};

use crate::{config::OFFICIAL_ENDPOINT, storage};

#[derive(Debug, Clone, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct Host(String);

impl Host {
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        let name = raw.strip_suffix('.').unwrap_or(raw);
        if name.len() > 253 || !name.is_ascii() {
            return None;
        }
        let name = name.to_ascii_lowercase();
        if !name.ends_with(".onekvm.org")
            || !name.split('.').all(|label| {
                !label.is_empty()
                    && label.len() <= 63
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || c == b'-')
            })
        {
            return None;
        }
        match url::Host::parse(&name).ok()? {
            url::Host::Domain(domain) if domain == name => Some(Self(domain)),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn builtin() -> Self {
        Self(OFFICIAL_ENDPOINT.trim_start_matches("https://").to_owned())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    Http,
    Signaling,
}

#[derive(Serialize, Deserialize)]
struct Hint {
    instance_id: String,
    hostname: String,
}

#[derive(Default)]
struct History {
    good: Option<Host>,
    // Order failed hosts by the last attempt. Bounded rounds can then make
    // progress through a long RRset even if its wire order keeps changing.
    failed: BTreeMap<Host, u64>,
    serial: u64,
}

impl History {
    fn load(path: &Path, instance: Option<&str>) -> Self {
        let good = instance.and_then(|id| {
            let hint: Hint = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
            if hint.instance_id != id {
                return None;
            }
            Host::parse(&hint.hostname)
        });
        Self {
            good,
            ..Default::default()
        }
    }

    fn order(&self, peer: Option<Host>, names: Vec<Host>) -> Vec<Host> {
        let mut ordered = Vec::new();
        for name in self
            .good
            .clone()
            .into_iter()
            .chain(peer)
            .chain([Host::builtin()])
        {
            if !ordered.contains(&name) {
                ordered.push(name);
            }
        }
        let first = ordered.len();
        for name in names {
            if !ordered[..first].contains(&name) {
                ordered.push(name);
            }
        }
        ordered.sort_by_key(|host| self.failed.get(host).copied());
        ordered
    }

    fn failed(&mut self, host: &Host) {
        self.serial += 1;
        self.failed.insert(host.clone(), self.serial);
    }
}

struct State {
    root: PathBuf,
    instance: OnceLock<String>,
    dns: dns::Resolver,
    http: Mutex<History>,
    signaling: Mutex<History>,
}

#[derive(Clone)]
pub struct Official(Arc<State>);

impl Channel {
    fn file(self) -> &'static str {
        match self {
            Self::Http => "official-http.json",
            Self::Signaling => "official-wss.json",
        }
    }
}

impl Official {
    pub fn new(root: &Path, instance: Option<&str>) -> Self {
        let history =
            |channel: Channel| Mutex::new(History::load(&root.join(channel.file()), instance));
        let pinned = OnceLock::new();
        if let Some(id) = instance {
            let _ = pinned.set(id.to_owned());
        }
        Self(Arc::new(State {
            root: root.to_owned(),
            instance: pinned,
            dns: dns::Resolver::new(root),
            http: history(Channel::Http),
            signaling: history(Channel::Signaling),
        }))
    }

    pub fn accepts(&self, id: &str) -> bool {
        !id.trim().is_empty() && self.0.instance.get_or_init(|| id.to_owned()) == id
    }

    fn history(&self, channel: Channel) -> &Mutex<History> {
        match channel {
            Channel::Http => &self.0.http,
            Channel::Signaling => &self.0.signaling,
        }
    }

    pub fn refresh(&self) {
        self.0.dns.refresh();
    }

    fn peer(&self, channel: Channel) -> Option<Host> {
        let other = match channel {
            Channel::Signaling => Channel::Http,
            Channel::Http => Channel::Signaling,
        };
        self.history(other).lock().unwrap().good.clone()
    }

    pub fn preferred(&self, channel: Channel) -> Host {
        let current = self.history(channel).lock().unwrap().good.clone();
        current
            .filter(|host| self.0.dns.allows(host))
            .or_else(|| self.peer(channel).filter(|host| self.0.dns.allows(host)))
            .unwrap_or_else(Host::builtin)
    }

    fn sync_hints(&self) {
        self.0.dns.reload();
        // A healthy live connection stays open. Only its hint for future
        // connections is affected by a published removal. The other process
        // may save its verified hint *after* we notice its TXT update.
        for kind in [Channel::Http, Channel::Signaling] {
            let mut history = self.history(kind).lock().unwrap();
            if history
                .good
                .as_ref()
                .is_none_or(|host| !self.0.dns.allows(host))
            {
                let instance = self.0.instance.get().map(String::as_str);
                history.good = History::load(&self.0.root.join(kind.file()), instance)
                    .good
                    .filter(|host| self.0.dns.allows(host));
            }
        }
    }

    pub fn recheck(&self, host: &Host) -> bool {
        if *host == Host::builtin() {
            return false;
        }
        !self.permits(host) || self.0.dns.refresh_due()
    }

    pub fn permits(&self, host: &Host) -> bool {
        if *host == Host::builtin() {
            return true;
        }
        self.sync_hints();
        self.0.dns.allows(host)
    }

    pub async fn candidates(&self, channel: Channel, wait: bool) -> Vec<Host> {
        if !wait {
            self.sync_hints();
            let preferred = self.preferred(channel);
            // The built-in host is always usable without TXT. Re-check an
            // alternate on startup and each expiry before a new connection.
            if (preferred != Host::builtin() && self.0.dns.refresh_due())
                || self
                    .history(channel)
                    .lock()
                    .unwrap()
                    .failed
                    .contains_key(&preferred)
            {
                return Vec::new();
            }
            return vec![preferred];
        }
        let names = self.0.dns.alternatives().await;
        self.sync_hints();
        let peer = self.peer(channel);
        let mut history = self.history(channel).lock().unwrap();
        let mut hosts = history.order(peer, names);
        hosts.retain(|name| self.0.dns.allows(name));
        history.failed.retain(|name, _| hosts.contains(name));
        hosts
    }

    pub fn failed(&self, channel: Channel, host: &Host) {
        self.history(channel).lock().unwrap().failed(host);
        self.refresh();
    }

    pub fn succeeded(&self, channel: Channel, host: &Host) {
        if !self.permits(host) {
            return;
        }
        let Some(instance_id) = self.0.instance.get() else {
            return;
        };
        let mut history = self.history(channel).lock().unwrap();
        history.failed.remove(host);
        if history.good.as_ref() == Some(host) {
            return;
        }
        history.good = Some(host.clone());
        // Only transitions reach disk. A hint carries no bearer or Access
        // secret and is subject to fresh discovery before it can be used.
        let hint = Hint {
            instance_id: instance_id.clone(),
            hostname: host.0.clone(),
        };
        if storage::write_json(&self.0.root.join(channel.file()), &hint, 0o600).is_err() {
            eprintln!("onekvm-extension-cloud: could not save official endpoint preference");
        }
    }
}

#[cfg(test)]
mod tests;
