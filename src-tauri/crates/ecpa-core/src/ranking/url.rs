use crate::ranking::{
    crypto::redact_text,
    protocol::RankingError,
    storage::DEFAULT_RANKING_SERVICE_URL,
};
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    time::Duration,
};
use url::Url;

const MAX_SERVICE_URL_LENGTH: usize = 512;
pub(crate) const DEFAULT_HTTP_TIMEOUT: Duration = Duration::from_secs(15);

/// Validates and normalizes the CPA Usage Ranking service URL.
///
/// Public endpoints must use HTTPS. Plaintext HTTP is permitted only for
/// loopback or private LAN addresses/hostnames. Userinfo, queries, fragments,
/// backslashes, control characters, and link-local/metadata/multicast IPs are rejected.
pub(crate) fn validate_and_normalize_service_url(raw: &str) -> Result<String, RankingError> {
    if raw.chars().any(|c| (c as u32) < 0x20 || (c as u32) == 0x7f) {
        return Err(RankingError::invalid_service_url(
            "URL contains control characters",
        ));
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(DEFAULT_RANKING_SERVICE_URL.to_string());
    }
    if trimmed.len() > MAX_SERVICE_URL_LENGTH {
        return Err(RankingError::invalid_service_url("URL is too long"));
    }
    if trimmed.contains(' ') || trimmed.contains('\\') {
        return Err(RankingError::invalid_service_url(
            "URL contains whitespace or backslashes",
        ));
    }
    let mut parsed = Url::parse(trimmed)
        .map_err(|_| RankingError::invalid_service_url("malformed URL"))?;
    let scheme = parsed.scheme().to_ascii_lowercase();
    if scheme != "https" && scheme != "http" {
        return Err(RankingError::invalid_service_url(
            "only https and local/LAN http URLs are supported",
        ));
    }
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.cannot_be_a_base()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || trimmed.ends_with('?')
    {
        return Err(RankingError::invalid_service_url(
            "userinfo, query parameters, and fragments are not allowed",
        ));
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| RankingError::invalid_service_url("host is required"))?;
    if host.is_empty() {
        return Err(RankingError::invalid_service_url("host is required"));
    }
    if let Some(port) = parsed.port() {
        if port == 0 {
            return Err(RankingError::invalid_service_url("invalid port"));
        }
    }
    if let Some(ip) = parse_host_ip(host) {
        if is_blocked_ip(ip) {
            return Err(RankingError::invalid_service_url(
                "target IP range is not allowed",
            ));
        }
        if scheme == "http" && !is_loopback_or_private(ip) {
            return Err(RankingError::invalid_service_url(
                "public ranking endpoints must use HTTPS",
            ));
        }
    }
    let trimmed_path = parsed.path().trim_end_matches('/').to_string();
    parsed.set_path(&trimmed_path);
    let mut out = parsed.to_string();
    if trimmed_path.is_empty() && out.ends_with('/') {
        out.pop();
    }
    Ok(out)
}

pub(crate) fn parse_host_ip(host: &str) -> Option<IpAddr> {
    let clean = host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.');
    let clean = clean.split('%').next().unwrap_or(clean);
    clean.parse::<IpAddr>().ok().map(unmap_ip)
}

fn unmap_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => IpAddr::V6(v6),
        },
        other => other,
    }
}

pub(crate) fn is_blocked_ip(ip: IpAddr) -> bool {
    match unmap_ip(ip) {
        IpAddr::V4(v4) => {
            v4.is_unspecified()
                || v4.is_link_local()
                || v4.is_multicast()
                || v4.is_broadcast()
                || v4 == Ipv4Addr::new(169, 254, 169, 254)
        }
        IpAddr::V6(v6) => {
            v6.is_unspecified()
                || v6.is_multicast()
                || is_ipv6_unicast_link_local(v6)
        }
    }
}

fn is_ipv6_unicast_link_local(v6: Ipv6Addr) -> bool {
    (v6.segments()[0] & 0xffc0) == 0xfe80
}

fn is_ipv6_unique_local(v6: Ipv6Addr) -> bool {
    (v6.segments()[0] & 0xfe00) == 0xfc00
}

pub(crate) fn is_loopback_or_private(ip: IpAddr) -> bool {
    match unmap_ip(ip) {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private(),
        IpAddr::V6(v6) => v6.is_loopback() || is_ipv6_unique_local(v6),
    }
}

pub(crate) fn origin_of(raw: &str) -> Result<String, RankingError> {
    let parsed = Url::parse(raw.trim())
        .map_err(|_| RankingError::protocol("invalid URL origin"))?;
    let scheme = parsed.scheme().to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(RankingError::protocol("unsupported URL scheme"));
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| RankingError::protocol("URL missing host"))?
        .to_ascii_lowercase();
    let default_port = if scheme == "https" { 443 } else { 80 };
    let port = parsed.port_or_known_default().unwrap_or(default_port);
    if port == default_port {
        Ok(format!("{scheme}://{host}"))
    } else {
        Ok(format!("{scheme}://{host}:{port}"))
    }
}

pub(crate) fn validate_authorize_url(
    service_url: &str,
    authorize_url: &str,
) -> Result<(), RankingError> {
    let base = validate_and_normalize_service_url(service_url)?;
    if authorize_url
        .chars()
        .any(|c| c.is_whitespace() || c == '\\' || (c as u32) < 0x20)
    {
        return Err(RankingError::protocol(
            "invalid authorize_url returned by ranking service",
        ));
    }
    let base_origin = origin_of(&base)?;
    let auth_origin = origin_of(authorize_url)?;
    if base_origin != auth_origin {
        return Err(RankingError::protocol(
            "authorize_url origin does not match configured ranking service",
        ));
    }
    Ok(())
}

pub(crate) fn join_endpoint(service_url: &str, suffix: &str) -> String {
    format!(
        "{}/{}",
        service_url.trim().trim_end_matches('/'),
        suffix.trim_start_matches('/')
    )
}

/// Builds a scoped HTTP client for one ranking operation with SSRF, DNS-pinning (for local HTTP),
/// redirect confinement, and proxy awareness.
pub(crate) async fn build_scoped_http_client(
    service_url: &str,
    allow_same_origin_redirects: bool,
    timeout: Duration,
    proxy_url: Option<&str>,
) -> Result<reqwest::Client, RankingError> {
    let normalized = validate_and_normalize_service_url(service_url)?;
    let target = Url::parse(&normalized)
        .map_err(|_| RankingError::invalid_service_url("malformed ranking service URL"))?;
    let host = target
        .host_str()
        .ok_or_else(|| RankingError::invalid_service_url("host is required"))?
        .to_string();
    let port = target
        .port_or_known_default()
        .ok_or_else(|| RankingError::invalid_service_url("invalid port"))?;
    let is_http = target.scheme() == "http";
    let expected_origin = origin_of(&normalized)?;

    let redirect_policy = reqwest::redirect::Policy::custom(move |attempt| {
        if !allow_same_origin_redirects {
            return attempt.error(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "ranking_redirect_blocked: redirects are disabled on authenticated ranking endpoints",
            ));
        }
        if attempt.previous().len() >= 3 {
            return attempt.error(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "ranking_redirect_blocked: too many redirects",
            ));
        }
        match origin_of(attempt.url().as_str()) {
            Ok(next_origin) if next_origin == expected_origin => attempt.follow(),
            _ => attempt.error(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "ranking_redirect_blocked: cross-origin redirect refused",
            )),
        }
    });

    let mut builder = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(if timeout.is_zero() {
            DEFAULT_HTTP_TIMEOUT
        } else {
            timeout
        })
        .user_agent(crate::app_user_agent())
        .redirect(redirect_policy)
        .pool_max_idle_per_host(0);

    if is_http {
        // Plaintext HTTP must connect directly (never via outbound proxy) and resolve solely
        // to loopback or RFC1918/ULA private addresses, pinned onto the client.
        builder = builder.no_proxy();
        if parse_host_ip(&host).is_none() {
            let is_localhost = host.trim_end_matches('.').eq_ignore_ascii_case("localhost");
            let lookup = tokio::time::timeout(
                Duration::from_secs(5),
                tokio::net::lookup_host((host.as_str(), port)),
            )
            .await
            .map_err(|_| {
                RankingError::invalid_service_url(
                    "HTTP host resolution timed out while validating private address",
                )
            })?
            .map_err(|_| {
                RankingError::invalid_service_url(
                    "HTTP host did not resolve to a private address",
                )
            })?;
            let mut pinned: Vec<SocketAddr> = Vec::new();
            for addr in lookup {
                let ip = unmap_ip(addr.ip());
                if is_blocked_ip(ip) {
                    return Err(RankingError::invalid_service_url(
                        "public ranking endpoints must use HTTPS",
                    ));
                }
                if is_localhost && !ip.is_loopback() {
                    return Err(RankingError::invalid_service_url(
                        "localhost must resolve only to loopback addresses",
                    ));
                }
                if !is_loopback_or_private(ip) {
                    return Err(RankingError::invalid_service_url(
                        "public ranking endpoints must use HTTPS",
                    ));
                }
                pinned.push(addr);
            }
            if pinned.is_empty() {
                return Err(RankingError::invalid_service_url(
                    "HTTP host did not resolve to a private address",
                ));
            }
            builder = builder.resolve_to_addrs(&host, &pinned);
        }
    } else if let Some(proxy) = proxy_url.map(str::trim).filter(|s| !s.is_empty()) {
        builder = crate::apply_configured_proxy(builder, proxy).map_err(|err| {
            RankingError::request_failed(redact_text(&err, &[]))
        })?;
    } else {
        builder = builder.no_proxy();
        // Direct HTTPS dial: validate DNS does not resolve solely to blocked link-local/metadata IPs.
        if parse_host_ip(&host).is_none() {
            if let Ok(Ok(addrs)) = tokio::time::timeout(
                Duration::from_secs(5),
                tokio::net::lookup_host((host.as_str(), port)),
            )
            .await
            {
                let allowed: Vec<SocketAddr> = addrs
                    .filter(|addr| !is_blocked_ip(addr.ip()))
                    .collect();
                if !allowed.is_empty() {
                    builder = builder.resolve_to_addrs(&host, &allowed);
                }
            }
        }
    }

    builder
        .build()
        .map_err(|err| RankingError::request_failed(redact_text(&err.to_string(), &[])))
}
