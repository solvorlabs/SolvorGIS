//! Outbound HTTP for services and packages, with a private-network guard (hosted), byte limits,
//! verified range support and conditional requests.

use std::{
    io::Read,
    net::{IpAddr, ToSocketAddrs},
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail};
use reqwest::{
    blocking::{Client, Response},
    header::{self, HeaderMap},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

#[derive(Debug, Clone)]
pub struct NetPolicy {
    /// Allow loopback/private/link-local destinations (desktop: yes; hosted: development only).
    pub allow_private: bool,
    pub timeout: Duration,
    pub max_bytes: u64,
    pub user_agent: String,
}

impl Default for NetPolicy {
    fn default() -> Self {
        Self {
            allow_private: true,
            timeout: Duration::from_secs(30),
            max_bytes: 512 << 20,
            user_agent: "SolvorGIS/0.1".into(),
        }
    }
}

impl NetPolicy {
    pub fn hosted(allow_private: bool) -> Self {
        Self { allow_private, max_bytes: 256 << 20, ..Default::default() }
    }
}

fn private(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            v.is_private() || v.is_loopback() || v.is_link_local() || v.is_unspecified() || v.is_broadcast() || v.is_multicast()
                || v.octets()[0] == 100 && (64..128).contains(&v.octets()[1]) // CGNAT
                || v.octets()[0] == 169 && v.octets()[1] == 254
        }
        IpAddr::V6(v) => {
            v.is_loopback() || v.is_unspecified() || v.is_multicast()
                || (v.segments()[0] & 0xfe00) == 0xfc00 // unique local
                || (v.segments()[0] & 0xffc0) == 0xfe80 // link-local
                || v.to_ipv4_mapped().is_some_and(|m| private(&IpAddr::V4(m)))
        }
    }
}

/// Validate a URL against the policy (scheme, credentials, private destinations).
pub fn check_url(raw: &str, p: &NetPolicy) -> Result<Url> {
    let u = Url::parse(raw.trim()).map_err(|_| anyhow!("'{raw}' is not a valid URL"))?;
    if !matches!(u.scheme(), "http" | "https") {
        bail!("only http and https addresses are supported");
    }
    if !u.username().is_empty() || u.password().is_some() {
        bail!("addresses with embedded credentials are not accepted");
    }
    let host = u.host_str().ok_or_else(|| anyhow!("the address has no host"))?;
    if !p.allow_private {
        let port = u.port_or_known_default().unwrap_or(443);
        let addrs: Vec<IpAddr> = (host, port)
            .to_socket_addrs()
            .map_err(|_| anyhow!("the host {host} could not be found"))?
            .map(|a| a.ip())
            .collect();
        if addrs.is_empty() || addrs.iter().any(private) {
            bail!("{host} is on a private or local network, which the hosted service cannot reach");
        }
    }
    Ok(u)
}

pub fn client(p: &NetPolicy) -> Result<Client> {
    let guard = p.clone();
    Ok(Client::builder()
        .timeout(p.timeout)
        .user_agent(p.user_agent.clone())
        .redirect(reqwest::redirect::Policy::custom(move |a| {
            if a.previous().len() > 5 {
                return a.error("too many redirects");
            }
            match check_url(a.url().as_str(), &guard) {
                Ok(_) => a.follow(),
                Err(e) => a.error(e.to_string()),
            }
        }))
        .build()?)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Validators {
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

fn validators(h: &HeaderMap) -> Validators {
    let get = |k: header::HeaderName| h.get(k).and_then(|v| v.to_str().ok()).map(str::to_string);
    Validators { etag: get(header::ETAG), last_modified: get(header::LAST_MODIFIED) }
}

fn read_limited(mut r: Response, max: u64) -> Result<Vec<u8>> {
    if let Some(len) = r.content_length()
        && len > max
    {
        bail!("the response is {} MB, more than the {} MB limit", len >> 20, max >> 20);
    }
    let url = r.url().to_string();
    let mut buf = Vec::new();
    (&mut r).take(max + 1).read_to_end(&mut buf).map_err(|e| read_error(&url, e))?;
    if buf.len() as u64 > max {
        bail!("the response is larger than the {} MB limit", max >> 20);
    }
    Ok(buf)
}

fn status_error(r: &Response, url: &str) -> anyhow::Error {
    let s = r.status();
    let hint = match s.as_u16() {
        401 | 403 => " (the service needs credentials or refused access)",
        404 => " (not found)",
        429 => " (the service is rate limiting requests; try again later)",
        502..=504 => " (the service is unavailable or overloaded; try again later)",
        500..=599 => " (the service had an internal error)",
        _ => "",
    };
    anyhow!("{} answered HTTP {}{hint}", short(url), s.as_u16())
}

pub fn short(url: &str) -> String {
    Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(|h| format!("{h}{}", u.path())))
        .unwrap_or_else(|| url.chars().take(80).collect())
}

pub struct Fetched {
    pub bytes: Vec<u8>,
    pub content_type: String,
    pub validators: Validators,
    pub url: String,
}

pub fn get(url: &str, p: &NetPolicy) -> Result<Fetched> {
    let u = check_url(url, p)?;
    let r = client(p)?.get(u.clone()).send().map_err(|e| net_error(url, e))?;
    if !r.status().is_success() {
        return Err(status_error(&r, url));
    }
    let content_type =
        r.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    let validators = validators(r.headers());
    let final_url = r.url().to_string();
    Ok(Fetched { bytes: read_limited(r, p.max_bytes)?, content_type, validators, url: final_url })
}

pub fn post_json(url: &str, body: &Value, p: &NetPolicy) -> Result<Value> {
    let u = check_url(url, p)?;
    let r = client(p)?.post(u).json(body).send().map_err(|e| net_error(url, e))?;
    if !r.status().is_success() {
        return Err(status_error(&r, url));
    }
    let b = read_limited(r, p.max_bytes)?;
    serde_json::from_slice(&b).with_context(|| format!("{} did not return JSON", short(url)))
}

pub fn get_json(url: &str, p: &NetPolicy) -> Result<(Value, Validators)> {
    let f = get(url, p)?;
    let v =
        serde_json::from_slice(&f.bytes).with_context(|| format!("{} did not return JSON", short(url)))?;
    Ok((v, f.validators))
}

pub enum Conditional {
    NotModified,
    Fresh(Fetched),
}

/// GET with If-None-Match / If-Modified-Since.
pub fn get_conditional(url: &str, prev: &Validators, p: &NetPolicy) -> Result<Conditional> {
    let u = check_url(url, p)?;
    let mut req = client(p)?.get(u);
    if let Some(e) = &prev.etag {
        req = req.header(header::IF_NONE_MATCH, e);
    }
    if let Some(m) = &prev.last_modified {
        req = req.header(header::IF_MODIFIED_SINCE, m);
    }
    let r = req.send().map_err(|e| net_error(url, e))?;
    if r.status() == reqwest::StatusCode::NOT_MODIFIED {
        return Ok(Conditional::NotModified);
    }
    if !r.status().is_success() {
        return Err(status_error(&r, url));
    }
    let content_type =
        r.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    let validators = validators(r.headers());
    let final_url = r.url().to_string();
    Ok(Conditional::Fresh(Fetched {
        bytes: read_limited(r, p.max_bytes)?,
        content_type,
        validators,
        url: final_url,
    }))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RangeCheck {
    pub supports_ranges: bool,
    pub length: Option<u64>,
    pub etag: Option<String>,
    pub content_type: String,
}

/// Verify that the server answers byte-range requests correctly (206 + matching Content-Range).
pub fn verify_ranges(url: &str, p: &NetPolicy) -> Result<RangeCheck> {
    let u = check_url(url, p)?;
    let r = client(p)?.get(u).header(header::RANGE, "bytes=0-15").send().map_err(|e| net_error(url, e))?;
    let status = r.status();
    let cr = r.headers().get(header::CONTENT_RANGE).and_then(|v| v.to_str().ok()).map(str::to_string);
    let etag = r.headers().get(header::ETAG).and_then(|v| v.to_str().ok()).map(str::to_string);
    let content_type =
        r.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    if !(status.is_success() || status.as_u16() == 206) {
        return Err(status_error(&r, url));
    }
    let body = read_limited(r, 1 << 20)?;
    let ok = status.as_u16() == 206
        && body.len() == 16
        && cr.as_deref().is_some_and(|c| c.starts_with("bytes 0-15/"));
    let length = cr.as_deref().and_then(|c| c.rsplit('/').next()).and_then(|n| n.parse().ok());
    Ok(RangeCheck { supports_ranges: ok, length, etag, content_type })
}

/// Download a byte range (inclusive end).
pub fn get_range(url: &str, start: u64, end: Option<u64>, p: &NetPolicy) -> Result<Response> {
    let u = check_url(url, p)?;
    let range = match end {
        Some(e) => format!("bytes={start}-{e}"),
        None => format!("bytes={start}-"),
    };
    let r = client(p)?.get(u).header(header::RANGE, range).send().map_err(|e| net_error(url, e))?;
    if !(r.status().is_success()) {
        return Err(status_error(&r, url));
    }
    Ok(r)
}

fn net_error(url: &str, e: reqwest::Error) -> anyhow::Error {
    if e.is_timeout() {
        anyhow!("{} did not answer in time", short(url))
    } else if e.is_connect() {
        anyhow!("could not connect to {} (offline, or the service is down)", short(url))
    } else if e.is_redirect() {
        anyhow!("{} redirected too many times or to an address that is not allowed", short(url))
    } else if e.is_body() || e.is_decode() {
        anyhow!("the answer from {} ended early or was damaged; try again", short(url))
    } else if e.is_request() {
        anyhow!("{} closed the connection without answering (the service may be down)", short(url))
    } else {
        anyhow!("request to {} failed: {e}", short(url))
    }
}

fn read_error(url: &str, _e: std::io::Error) -> anyhow::Error {
    anyhow!("the answer from {} ended early or was damaged; try again", short(url))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_destinations_are_refused_for_hosted() {
        let hosted = NetPolicy::hosted(false);
        for u in [
            "http://127.0.0.1/x",
            "http://localhost:8080/",
            "http://10.1.2.3/",
            "http://[::1]/",
            "http://169.254.169.254/latest",
        ] {
            assert!(check_url(u, &hosted).is_err(), "{u}");
        }
        assert!(check_url("ftp://example.com/x", &NetPolicy::default()).is_err());
        assert!(check_url("http://user:pw@example.com/", &NetPolicy::default()).is_err());
        assert!(check_url("http://127.0.0.1:9/", &NetPolicy::default()).is_ok());
    }
}
