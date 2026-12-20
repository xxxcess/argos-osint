//! Fixed, single-hop requests. There is no way to supply a URL, credentials,
//! device identifiers or arbitrary headers through the Watch API.

use std::net::IpAddr;
use std::time::Duration;

use anyhow::{bail, ensure, Result};
use reqwest::{Client, StatusCode};

const REQUEST_LIMIT: Duration = Duration::from_secs(6);

#[derive(Clone, Copy)]
pub(super) enum Request<'a> {
    DropV4,
    DropV6,
    Hash(&'a str),
}

impl Request<'_> {
    fn endpoint(self) -> Result<(&'static str, String, usize)> {
        Ok(match self {
            Self::DropV4 => (
                "www.spamhaus.org",
                "/drop/drop_v4.json".into(),
                2 * 1024 * 1024,
            ),
            Self::DropV6 => (
                "www.spamhaus.org",
                "/drop/drop_v6.json".into(),
                2 * 1024 * 1024,
            ),
            Self::Hash(hash) => {
                ensure!(valid_digest(hash), "A complete file digest is required");
                (
                    "hashlookup.circl.lu",
                    format!("/lookup/sha256/{hash}"),
                    128 * 1024,
                )
            }
        })
    }
}

pub(super) fn valid_digest(hash: &str) -> bool {
    hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
}

// Only the providers' public endpoints are eligible for the pinned transport.
// Addresses observed on the device never enter DNS resolution.
fn public_endpoint(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            !v4.is_private()
                && !v4.is_link_local()
                && !v4.is_loopback()
                && !v4.is_documentation()
                && !matches!(
                    v4.octets(),
                    [0 | 224..=255, ..]
                        | [100, 64..=127, ..]
                        | [192, 0, 0, _]
                        | [192, 88, 99, _]
                        | [198, 18..=19, ..]
                )
        }
        IpAddr::V6(v6) => {
            matches!(v6.segments(), [0x2000..=0x3fff, ..])
                && !matches!(
                    v6.segments(),
                    [0x2001, 0..=0x1ff | 0xdb8, ..] | [0x2002 | 0x3fff, ..]
                )
        }
    }
}

pub(super) async fn fetch(request: Request<'_>) -> Result<(StatusCode, Vec<u8>)> {
    tokio::time::timeout(REQUEST_LIMIT, fetch_once(request))
        .await
        .map_err(|_| anyhow::anyhow!("Provider timed out. Result unknown"))?
}

async fn fetch_once(request: Request<'_>) -> Result<(StatusCode, Vec<u8>)> {
    let (host, path, limit) = request.endpoint()?;
    let addresses: Vec<_> = tokio::net::lookup_host((host, 443))
        .await
        .map_err(|_| anyhow::anyhow!("Provider address unavailable"))?
        .filter(|addr| public_endpoint(addr.ip()))
        .take(16)
        .collect();
    ensure!(!addresses.is_empty(), "No public provider address");
    // The shared general-purpose pool doesn't pin addresses. Bind this
    // request to the validated answers while preserving TLS name checks.
    let client = Client::builder()
        .https_only(true)
        .user_agent("Fleetworks-Watch/1")
        .resolve_to_addrs(host, &addresses)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(REQUEST_LIMIT)
        .connect_timeout(Duration::from_secs(3))
        .build()
        .map_err(|_| anyhow::anyhow!("Provider transport unavailable"))?;
    // Reqwest errors can include the URL, including a reviewed digest.
    let mut response = client
        .get(format!("https://{host}{path}"))
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(|_| anyhow::anyhow!("Provider request failed. Result unknown"))?;
    let status = response.status();
    if status == StatusCode::TOO_MANY_REQUESTS {
        bail!("Provider rate limit reached. Result unknown");
    }
    ensure!(
        status == StatusCode::OK
            || (matches!(request, Request::Hash(_)) && status == StatusCode::NOT_FOUND),
        "Unexpected provider status. Result unknown"
    );
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| anyhow::anyhow!("Incomplete provider response"))?
    {
        ensure!(
            chunk.len() <= limit - body.len(),
            "Provider response exceeded size limit"
        );
        body.extend_from_slice(&chunk);
    }
    Ok((status, body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restricts_disclosure_to_single_digest_and_public_provider_addresses() {
        let digest = "1a".repeat(32);
        let (host, path, _) = Request::Hash(&digest).endpoint().expect("valid digest");
        assert_eq!(host, "hashlookup.circl.lu");
        assert_eq!(path, format!("/lookup/sha256/{digest}"));
        assert!(Request::Hash(&format!("{digest}?query"))
            .endpoint()
            .is_err());
        assert!(Request::Hash(&"/".repeat(64)).endpoint().is_err());
        for ip in [
            "0.0.0.0",
            "127.0.0.1",
            "100.64.0.1",
            "169.254.169.254",
            "192.168.0.4",
            "198.18.0.1",
            "203.0.113.1",
            "224.5.6.7",
            "::ffff:127.0.0.1",
            "::1",
            "fe80::1",
            "fc00::1",
            "2001:db8::1",
            "2002:7f00:1::1",
        ] {
            assert!(!public_endpoint(ip.parse().expect("test address")), "{ip}");
        }
    }
}
