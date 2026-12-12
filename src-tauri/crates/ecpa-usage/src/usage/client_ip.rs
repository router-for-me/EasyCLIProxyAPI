//! Client IP for Request Details. The core captures the TCP peer (`client_ip`) and its
//! trusted-proxy result (`resolved_client_ip`) in the same usage event; ECPA only decides
//! whether to keep it, based on the listeners that were active when the event arrived.
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};

/// Whether a bind value accepts non-loopback connections, following Go `net.Listen` semantics:
/// an empty host binds every interface (dual-stack), a hostname binds one resolved address (IPv4 first).
pub(crate) fn listener_accepts_remote(host: &str) -> bool {
    let h = host.trim();
    let h = h.strip_prefix('[').and_then(|v| v.strip_suffix(']')).unwrap_or(h);
    if h.is_empty() { return true; }
    if h.eq_ignore_ascii_case("localhost") { return false; }
    if let Ok(ip) = h.split('%').next().unwrap_or(h).parse::<IpAddr>() { return !ip.to_canonical().is_loopback(); }
    // shortcut: blocking lookup per batch for hostname binds (ECPA only writes IPs/localhost); cache if hand-edited hostnames matter.
    let addrs: Vec<IpAddr> = (h, 0).to_socket_addrs().map(|a| a.map(|s| s.ip()).collect()).unwrap_or_default();
    addrs.iter().find(|a| a.is_ipv4()).or(addrs.first()).is_some_and(|a| !a.to_canonical().is_loopback())
}

/// Parses an address as sent by the core, dropping any port and IPv6 zone, unmapping IPv4-mapped IPv6.
pub(crate) fn normalize_ip(raw: &str) -> Option<IpAddr> {
    let s = raw.trim();
    if let Ok(addr) = s.parse::<SocketAddr>() { return Some(addr.ip().to_canonical()); }
    let s = s.strip_prefix('[').and_then(|v| v.strip_suffix(']')).unwrap_or(s);
    s.split('%').next()?.parse::<IpAddr>().ok().map(|ip| ip.to_canonical())
}

/// The address to store and what it means (`peer`, `forwarded`, `proxy-peer`), or `None` when collection is off.
/// A loopback peer is kept only while a non-loopback listener is active; a non-loopback peer proves one was.
pub(crate) fn recorded_client_ip(
    peer: Option<&str>, resolved: Option<&str>, forwarded_for: Option<&str>, listener_exposed: bool,
) -> Option<(String, &'static str)> {
    let peer = peer.and_then(normalize_ip)?;
    if !listener_exposed && peer.is_loopback() { return None; }
    // The core only resolves past the peer through its explicit `trusted-proxies` policy.
    if let Some(ip) = resolved.and_then(normalize_ip).filter(|ip| *ip != peer) { return Some((ip.to_string(), "forwarded")); }
    // Only a forwarding header naming another address that was not honored means "just the proxy is known".
    let claims_other = forwarded_for.is_some_and(|v| v.split(',').filter_map(normalize_ip).any(|ip| ip != peer));
    let kind = if claims_other { "proxy-peer" } else { "peer" };
    Some((peer.to_string(), kind))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listener_exposure_follows_core_bind_semantics() {
        for host in ["127.0.0.1", "127.8.9.10", "::1", "[::1]", "localhost", "LOCALHOST", "::ffff:127.0.0.1"] {
            assert!(!listener_accepts_remote(host), "{host}");
        }
        for host in ["", "  ", "0.0.0.0", "::", "[::]", "192.168.1.20", "fe80::1%eth0", "2001:db8::5"] {
            assert!(listener_accepts_remote(host), "{host:?}");
        }
        assert!(!listener_accepts_remote("unresolvable.invalid"));
    }

    #[test]
    fn addresses_are_normalized_without_port_or_mapping() {
        for (raw, want) in [
            ("192.168.1.7", "192.168.1.7"), (" 192.168.1.7:51234 ", "192.168.1.7"), ("::ffff:10.0.0.9", "10.0.0.9"),
            ("[2001:db8::1]:443", "2001:db8::1"), ("[2001:DB8::1]", "2001:db8::1"), ("fe80::1%en0", "fe80::1"), ("::1", "::1"),
        ] {
            assert_eq!(normalize_ip(raw).map(|ip| ip.to_string()).as_deref(), Some(want), "{raw}");
        }
        for raw in ["", "not-an-ip", "192.168.1", "@"] { assert_eq!(normalize_ip(raw), None, "{raw}"); }
    }

    #[test]
    fn collection_policy_covers_loopback_lan_ipv6_and_forwarding() {
        let rec = |peer, resolved, xff, exposed| recorded_client_ip(peer, resolved, xff, exposed).map(|(ip, k)| format!("{ip} {k}"));
        // Loopback-only listener: local requests are not collected.
        assert_eq!(rec(Some("127.0.0.1"), Some("127.0.0.1"), None, false), None);
        assert_eq!(rec(Some("::1"), None, None, false), None);
        // Wildcard listener: same-machine requests are collected too.
        assert_eq!(rec(Some("127.0.0.1"), Some("127.0.0.1"), None, true).as_deref(), Some("127.0.0.1 peer"));
        assert_eq!(rec(Some("::ffff:127.0.0.1"), None, None, true).as_deref(), Some("127.0.0.1 peer"));
        // LAN and IPv6 clients.
        assert_eq!(rec(Some("192.168.1.50"), Some("192.168.1.50"), None, true).as_deref(), Some("192.168.1.50 peer"));
        assert_eq!(rec(Some("2001:db8::7"), Some("2001:db8::7"), None, true).as_deref(), Some("2001:db8::7 peer"));
        // A non-loopback peer proves a non-loopback listener even if the bind changed before receipt.
        assert_eq!(rec(Some("192.168.1.50"), None, None, false).as_deref(), Some("192.168.1.50 peer"));
        // Untrusted X-Forwarded-For: the core kept the peer, so only the (proxy) peer is known.
        assert_eq!(rec(Some("192.168.1.50"), Some("192.168.1.50"), Some("203.0.113.9"), true).as_deref(), Some("192.168.1.50 proxy-peer"));
        // Trusted proxy (ECPA reverse proxy -> core trusts 127.0.0.1): the core's resolved client wins.
        assert_eq!(rec(Some("127.0.0.1"), Some("192.168.1.77"), Some("192.168.1.77"), true).as_deref(), Some("192.168.1.77 forwarded"));
        // A local client through that proxy: the trusted header names the peer itself.
        assert_eq!(rec(Some("127.0.0.1"), Some("127.0.0.1"), Some("127.0.0.1"), true).as_deref(), Some("127.0.0.1 peer"));
        // Unparseable forwarding values make no address claim.
        assert_eq!(rec(Some("192.168.1.50"), Some("192.168.1.50"), Some("unknown, spoofed.ip"), true).as_deref(), Some("192.168.1.50 peer"));
        // Without a trustworthy peer nothing is recorded, whatever the other fields say.
        assert_eq!(rec(None, Some("192.168.1.77"), Some("192.168.1.77"), true), None);
        assert_eq!(rec(Some("garbage"), None, None, true), None);
    }
}
