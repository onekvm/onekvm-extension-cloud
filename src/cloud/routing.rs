use std::{
    path::Path,
    time::{Duration, Instant},
};

use url::Url;

use super::{AccessHeaders, Client, Discovery, Error};
use crate::{
    config::{Config, OFFICIAL_ENDPOINT},
    endpoints::{Channel, Host, Official},
    storage::CredentialStore,
};

// Limit work in short-lived commands as well as the heartbeat worker. Each
// discovery GET has its own timeout. Failed hosts move to the end of the next
// round so even a set with many unreachable hosts can recover.
const MAX_DISCOVERIES: usize = 16;
const START_DISCOVERY_BEFORE: Duration = Duration::from_secs(9);

#[derive(Clone)]
pub(super) struct Route {
    pool: Official,
    host: Host,
}

impl Route {
    pub(super) fn builtin(&self) -> bool {
        self.host == Host::builtin()
    }

    pub(super) fn recheck(&self) -> bool {
        self.pool.recheck(&self.host)
    }

    pub(super) fn validate(&self, result: &mut Discovery) -> Result<(), Error> {
        if result
            .edition
            .as_deref()
            .is_some_and(|edition| edition != "official")
            || !result.supports("device-enrollment")
            || !result.supports("device-heartbeat")
        {
            return Err(Error::InvalidDiscovery(
                "incompatible official service".into(),
            ));
        }
        // The service can advertise its public canonical address or generate
        // URLs for the current ingress. Never dial an advertised third origin.
        self.check_url(&result.api_base, "https", "/api/v1")?;
        if !result.web_app_url.is_empty() {
            self.check_url(&result.web_app_url, "https", "/app")?;
            result.web_app_url = format!("{OFFICIAL_ENDPOINT}/app");
        }
        if !result.websocket_url.is_empty() {
            self.check_url(&result.websocket_url, "wss", "/device/v1")?;
        }
        result.api_base = format!("https://{}/api/v1", self.host.as_str());
        result.websocket_url = format!("wss://{}/device/v1", self.host.as_str());
        Ok(())
    }

    fn check_url(&self, raw: &str, scheme: &str, path: &str) -> Result<(), Error> {
        let invalid = || Error::InvalidDiscovery("invalid official service URL".into());
        let url = Url::parse(raw).map_err(|_| invalid())?;
        let host = url.host_str().ok_or_else(invalid)?;
        if host != self.host.as_str() && host != Host::builtin().as_str() {
            return Err(invalid());
        }
        // Match the *entire* v1 URL, including the unparsed authority. URL
        // parsers otherwise normalize away credentials such as an empty '@',
        // backslashes, escaped host bytes and traversal segments.
        let value = raw.strip_suffix('/').unwrap_or(raw);
        if !value.eq_ignore_ascii_case(&format!("{scheme}://{host}{path}"))
            && !value.eq_ignore_ascii_case(&format!("{scheme}://{host}:443{path}"))
            || url.path().strip_suffix('/').unwrap_or(url.path()) != path
        {
            return Err(invalid());
        }
        Ok(())
    }
}

impl Client {
    pub fn configured(
        config: &Config,
        credentials: &CredentialStore,
        root: &Path,
    ) -> Result<Self, Error> {
        if config.endpoint_mode != "official" {
            return Self::new(config.endpoint());
        }
        let access = match config.cloudflare_access() {
            Some((id, secret)) => AccessHeaders::cloudflare(id, secret)?,
            None => AccessHeaders::default(),
        };
        let existing = credentials.for_origin(&format!("{OFFICIAL_ENDPOINT}/"));
        let route = Route {
            pool: Official::new(
                root,
                existing.map(|credential| credential.instance_id.as_str()),
            ),
            host: Host::builtin(),
        };
        Self::build(OFFICIAL_ENDPOINT, access, Some(route))
    }

    pub fn is_official(&self) -> bool {
        self.route.is_some()
    }

    pub fn transport_origin(&self) -> &str {
        self.endpoint.as_str()
    }

    pub fn refresh_routes(&self) {
        if let Some(route) = &self.route {
            route.pool.refresh();
        }
    }

    pub fn failed(&self, channel: Channel) {
        if let Some(route) = &self.route {
            route.pool.failed(channel, &route.host);
        }
    }

    pub fn succeeded(&self, channel: Channel) {
        if let Some(route) = &self.route {
            route.pool.succeeded(channel, &route.host);
        }
    }

    // Every caller gets its own selection. A concurrent OAuth callback,
    // heartbeat or socket retry cannot retarget a request in progress.
    pub async fn connect(&self, channel: Channel) -> Result<(Self, Discovery), Error> {
        let Some(route) = &self.route else {
            return Ok((self.clone(), self.discovery().await?));
        };
        let mut tried = Vec::new();
        let mut last = None;
        let began = Instant::now();
        let mut wait = false;
        'round: loop {
            let candidates = route.pool.candidates(channel, wait).await;
            let preferred = route.pool.preferred(channel);
            for host in candidates {
                if tried.contains(&host) {
                    continue;
                }
                if tried.len() >= MAX_DISCOVERIES || began.elapsed() >= START_DISCOVERY_BEFORE {
                    break 'round;
                }
                if !route.pool.permits(&host) {
                    continue;
                }
                let mut selected = self.clone();
                selected
                    .endpoint
                    .set_host(Some(host.as_str()))
                    .map_err(|_| Error::InvalidEndpoint("invalid official hostname".into()))?;
                selected.route = Some(Route {
                    pool: route.pool.clone(),
                    host: host.clone(),
                });
                let result = selected.discovery().await;
                // Another command or a late TXT answer can withdraw this
                // host while the unauthenticated discovery GET is in flight.
                // Re-select before pinning an instance or sending a bearer.
                if !route.pool.permits(&host) {
                    tried.push(host);
                    wait = true;
                    continue 'round;
                }
                let outcome = result.and_then(|discovery| {
                    if !route.pool.accepts(&discovery.instance_id) {
                        return Err(Error::InvalidDiscovery("official instance changed".into()));
                    }
                    Ok(discovery)
                });
                match outcome {
                    Ok(discovery) => return Ok((selected, discovery)),
                    // Once a transport outage has started failover, an
                    // ineligible TXT candidate must not hide the next one.
                    Err(error)
                        if error.transport_failed()
                            || (host != preferred
                                && matches!(
                                    error,
                                    Error::InvalidDiscovery(_)
                                        | Error::InvalidResponse
                                        | Error::ResponseTooLarge
                                )) =>
                    {
                        selected.failed(channel);
                        tried.push(host);
                        // Preserve the transport error that triggered failover
                        // when an ineligible candidate is also encountered.
                        if last.is_none() || error.transport_failed() {
                            last = Some(error);
                        }
                    }
                    Err(error) => return Err(error),
                }
            }
            if wait {
                break;
            }
            wait = true;
        }
        Err(last.unwrap_or_else(|| Error::InvalidDiscovery("official host withdrawn".into())))
    }
}

#[cfg(test)]
mod tests;
