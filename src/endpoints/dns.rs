//! TXT lookup uses the same resolver configuration as the device. The fixed
//! question never goes through a shell or a search-domain expansion.
use std::{
    collections::BTreeSet,
    ffi::{c_char, c_int},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use tokio::sync::watch;

use super::Host;
use crate::storage;

const TXT: u16 = 16;
const IN: u16 = 1;
const LABELS: [&[u8]; 3] = [b"cloud-access", b"onekvm", b"org"];
const RETRY: Duration = Duration::from_secs(10);
const MAX_RETRY: Duration = Duration::from_secs(300);
const FALLBACK_WAIT: Duration = Duration::from_millis(1500);

#[derive(Clone)]
pub(super) struct Resolver {
    cache: Arc<Mutex<Cache>>,
    membership: PathBuf,
    finished: watch::Sender<()>,
    lookup: fn() -> Option<Records>,
}

struct Cache {
    names: Vec<Host>,
    // A previous positive RRset can exclude a retired hint during a DNS
    // outage. It cannot introduce new candidates after the TTL.
    published: Option<BTreeSet<Host>>,
    unsaved: bool,
    refresh_at: Instant,
    retry: Duration,
    busy: bool,
}

struct Records {
    names: Vec<Host>,
    ttl: Duration,
}

impl Cache {
    fn update(&mut self, result: Option<Records>, now: Instant) {
        self.busy = false;
        if let Some(records) = result {
            self.names = records.names;
            // Bound resolver load for zero TTLs and allow operational changes
            // to reach devices even if a large TTL was published by mistake.
            self.refresh_at = now
                + records
                    .ttl
                    .clamp(Duration::from_secs(1), Duration::from_secs(3600));
            self.retry = RETRY;
        } else {
            self.names.clear();
            self.refresh_at = now + self.retry;
            self.retry = (self.retry * 2).min(MAX_RETRY);
        }
    }
}

fn read_membership(path: &Path) -> Option<BTreeSet<Host>> {
    let data = fs::read(path).ok()?;
    Some(
        serde_json::from_slice::<Vec<String>>(&data)
            .unwrap_or_default()
            .iter()
            .filter_map(|host| Host::parse(host))
            .collect(),
    )
}

impl Resolver {
    pub(super) fn new(root: &Path) -> Self {
        let membership = root.join("official-txt.json");
        Self {
            cache: Arc::new(Mutex::new(Cache {
                names: Vec::new(),
                published: read_membership(&membership),
                unsaved: false,
                refresh_at: Instant::now(),
                retry: RETRY,
                busy: false,
            })),
            membership,
            finished: watch::channel(()).0,
            lookup: query,
        }
    }

    // Another process (for example --confirm) may have learned a removal
    // while the daemon still has a positive answer within its TTL.
    pub(super) fn reload(&self) {
        let mut cache = self.cache.lock().unwrap();
        if cache.unsaved {
            return;
        }
        let Some(published) = read_membership(&self.membership) else {
            return;
        };
        if cache.published.as_ref() == Some(&published) {
            return;
        }
        cache.published = Some(published);
        cache.names.clear();
        cache.refresh_at = Instant::now();
    }

    pub(super) fn allows(&self, host: &Host) -> bool {
        host == &Host::builtin()
            || self
                .cache
                .lock()
                .unwrap()
                .published
                .as_ref()
                .is_none_or(|names| names.contains(host))
    }

    pub(super) fn refresh_due(&self) -> bool {
        Instant::now() >= self.cache.lock().unwrap().refresh_at
    }

    pub(super) fn cached(&self) -> Vec<Host> {
        let cache = self.cache.lock().unwrap();
        if Instant::now() < cache.refresh_at {
            cache.names.clone()
        } else {
            Vec::new()
        }
    }

    // libc's blocking DNS call is not cancellable. Allow one outstanding
    // lookup, off the async runtime, so it cannot hold up worker shutdown or
    // short-lived MFA commands. A late answer is useful on the next retry.
    pub(super) fn refresh(&self) {
        {
            let mut cache = self.cache.lock().unwrap();
            if cache.busy || Instant::now() < cache.refresh_at {
                return;
            }
            cache.busy = true;
        }
        let resolver = self.clone();
        if std::thread::Builder::new()
            .name("cloud-txt".into())
            .stack_size(256 * 1024)
            .spawn(move || resolver.resolve(resolver.lookup))
            .is_err()
        {
            self.complete(None);
        }
    }

    fn resolve(&self, lookup: impl FnOnce() -> Option<Records>) {
        // A short command can receive and persist a replacement RRset while
        // this thread is blocked in libc. A late reply to the older question
        // must not publish the retired alternatives again.
        let previous = read_membership(&self.membership);
        let answer = lookup();
        self.complete(if read_membership(&self.membership) == previous {
            answer
        } else {
            None
        });
    }

    fn complete(&self, records: Option<Records>) {
        if let Some(answer) = &records {
            let names = answer.names.iter().cloned().collect::<BTreeSet<_>>();
            let changed = {
                let cache = self.cache.lock().unwrap();
                cache.unsaved || cache.published.as_ref() != Some(&names)
            };
            if changed {
                // Only write on membership changes. Preserve removals across
                // processes, including short MFA commands and later NODATA.
                let hosts = names.iter().map(Host::as_str).collect::<Vec<_>>();
                let unsaved = storage::write_json(&self.membership, &hosts, 0o600).is_err();
                if unsaved {
                    eprintln!("onekvm-extension-cloud: could not save official TXT membership");
                }
                let mut cache = self.cache.lock().unwrap();
                cache.published = Some(names);
                cache.unsaved = unsaved;
            }
        }
        self.cache.lock().unwrap().update(records, Instant::now());
        self.finished.send_replace(());
    }

    pub(super) async fn alternatives(&self) -> Vec<Host> {
        let mut done = self.finished.subscribe();
        self.refresh();
        let busy = self.cache.lock().unwrap().busy;
        if busy {
            let _ = tokio::time::timeout(FALLBACK_WAIT, done.changed()).await;
        }
        self.cached()
    }
}

#[cfg_attr(target_env = "gnu", link(name = "resolv"))]
unsafe extern "C" {
    fn res_query(
        name: *const c_char,
        class: c_int,
        kind: c_int,
        answer: *mut u8,
        length: c_int,
    ) -> c_int;
}

fn query() -> Option<Records> {
    let mut answer = vec![0; u16::MAX as usize];
    // SAFETY: The absolute name is a static NUL-terminated string. res_query
    // writes at most the provided capacity and retains neither pointer.
    let length = unsafe {
        res_query(
            c"cloud-access.onekvm.org.".as_ptr(),
            IN.into(),
            TXT.into(),
            answer.as_mut_ptr(),
            answer.len() as c_int,
        )
    };
    parse(answer.get(..usize::try_from(length).ok()?)?)
}

fn number(packet: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(packet.get(at..at + 2)?.try_into().ok()?))
}

// Match wire labels, not a dotted string assembled from untrusted bytes.
// Only records owned by the question itself may supply routes. A pointer
// jumps backwards to an earlier suffix and consumes two encoded bytes.
fn owner(packet: &[u8], cursor: &mut usize) -> Option<bool> {
    let mut pos = *cursor;
    let mut end = None;
    let mut matches = true;
    let mut labels = 0;
    for _ in 0..128 {
        let len = *packet.get(pos)?;
        match len {
            0 => {
                *cursor = end.unwrap_or(pos + 1);
                return Some(matches && labels == LABELS.len());
            }
            1..=63 => {
                let label = packet.get(pos + 1..pos + 1 + len as usize)?;
                matches &= LABELS
                    .get(labels)
                    .is_some_and(|s| s.eq_ignore_ascii_case(label));
                labels += 1;
                pos += 1 + len as usize;
            }
            192..=255 => {
                let pointer = usize::from(number(packet, pos)? & 0x3fff);
                if pointer < 12 || pointer >= pos {
                    return None;
                }
                end.get_or_insert(pos + 2);
                pos = pointer;
            }
            _ => return None,
        }
    }
    None
}

fn txt(mut data: &[u8]) -> Option<Host> {
    let mut name = Vec::new();
    while let Some((&len, tail)) = data.split_first() {
        let len = len as usize;
        if name.len() + len > 254 {
            return None;
        }
        name.extend_from_slice(tail.get(..len)?);
        data = &tail[len..];
    }
    Host::parse(std::str::from_utf8(&name).ok()?)
}

fn parse(packet: &[u8]) -> Option<Records> {
    // Standard, untruncated, successful reply with one IN TXT question.
    if number(packet, 2)? & 0xfa0f != 0x8000 || number(packet, 4)? != 1 {
        return None;
    }
    let mut pos = 12;
    if !owner(packet, &mut pos)? || number(packet, pos)? != TXT || number(packet, pos + 2)? != IN {
        return None;
    }
    pos += 4;
    let mut names = BTreeSet::new();
    let mut ttl = u32::MAX;
    for _ in 0..number(packet, 6)? {
        let relevant = owner(packet, &mut pos)?
            && number(packet, pos)? == TXT
            && number(packet, pos + 2)? == IN;
        let seconds = u32::from_be_bytes(packet.get(pos + 4..pos + 8)?.try_into().ok()?);
        let size = usize::from(number(packet, pos + 8)?);
        pos += 10;
        let data = packet.get(pos..pos + size)?;
        pos += size;
        if relevant {
            if let Some(host) = txt(data) {
                ttl = ttl.min(seconds);
                names.insert(host);
            }
        }
    }
    (!names.is_empty()).then(|| Records {
        names: names.into_iter().collect(),
        ttl: Duration::from_secs(ttl.into()),
    })
}

#[cfg(test)]
mod tests;
