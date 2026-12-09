# Client IP in Request Details

Usage Statistics → Usage Records → Request Details has an optional **Client IP** column
(Display settings). **Source** keeps its meaning: the credential or provider that served the request.

## Where the address comes from

The CPA core observes the inbound connection and puts the address in the same usage event as the
request (core v8.1.18, `sdk/api/handlers/handlers.go` → `internal/redisqueue/plugin.go`):

| Event field | Meaning |
| --- | --- |
| `client_ip` | TCP peer of the connection (`RemoteAddr` without port) |
| `resolved_client_ip` | Gin `ClientIP()`: honors `X-Forwarded-For` only when the immediate peer is in the core's `trusted-proxies` |
| `x_forwarded_for` | Raw header, never displayed |

No timestamp correlation is involved. ECPA stores a normalized IP (no port, IPv4-mapped IPv6
unmapped, zone dropped) in `recorded_client_ip`, with `recorded_client_ip_kind`:

- `peer`: the connection peer.
- `forwarded`: the core's trusted-proxy result differs from the peer. ECPA's HTTPS reverse proxy
  overwrites `X-Forwarded-For` with its own peer and the core is started with `trusted-proxies: [127.0.0.1]`,
  so reverse-proxied requests show the real client.
- `proxy-peer`: a forwarding header named a different address that was not trusted; only the proxy (or sender) is known.

## When it is collected

The decision is made when ECPA receives the event and is stored with the inbox row, so later
reprocessing keeps it. Listeners are the address the running core was started with plus ECPA's reverse
proxy's active socket (a saved setting or a failed bind does not count); queued events live only in that core's memory. A listener is non-loopback unless it
is `127.0.0.0/8`, `::1`, `::ffff:127.x` or `localhost`; an empty host, `0.0.0.0` and `::` (dual-stack)
are non-loopback, and a hostname uses its first resolved address (IPv4 first), as Go does. Core v8.1.18
joins host and port without brackets, so a bare `::` fails to bind; use `[::]` for dual-stack.

- Any non-loopback listener: every new request is recorded, including same-machine ones.
- Loopback-only: loopback peers are skipped. A non-loopback peer proves the core accepted it, so it is kept.
- Remote CPA targets: only events with a non-loopback peer are recorded. The management URL can
  go through a proxy or tunnel and does not reveal the request listener's bind address.

Older records and pending events received before this feature do not gain a recorded IP. Events
without `client_ip` and skipped requests show "—". Changing the bind address
does not rewrite stored values. The listener, upstream and management-polling addresses are never used.

## Known limit

While the reverse proxy is enabled the core trusts every `127.0.0.1` peer, not only ECPA's proxy, so a
local process holding a client API key can bypass the proxy and claim any address in `X-Forwarded-For`
(recorded as `forwarded`). Narrowing this needs a dedicated proxy source address or a core-side check.

## Remaining dependency

Cores whose usage events omit `client_ip` produce "—"; without `resolved_client_ip`, reverse-proxied
requests show `127.0.0.1` as `proxy-peer`. Both fields are produced by the core's
`requestDetail` in `internal/redisqueue/plugin.go`, outside this repository.
