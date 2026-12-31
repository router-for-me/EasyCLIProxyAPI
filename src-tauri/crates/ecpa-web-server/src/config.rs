pub use ecpa_core::WebUiFileConfig;
use serde::Serialize;
use std::{
    env, fs,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    path::{Path, PathBuf},
};

pub const DEFAULT_WEB_HOST: &str = "127.0.0.1";
pub const DEFAULT_WEB_PORT: u16 = 9317;
pub const DEFAULT_SESSION_TTL_HOURS: u64 = 12;
pub const REMEMBERED_SESSION_TTL_HOURS: u64 = 24 * 30;
pub const WEBUI_CONFIG_FILE: &str = ecpa_core::GUI_CONFIG_FILE;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IpCidr {
    V4 { network: u32, prefix: u8 },
    V6 { network: u128, prefix: u8 },
}

fn cidr_mask(prefix: u8, bits: u8) -> u128 {
    if prefix == 0 {
        0
    } else {
        let all = if bits == 128 { u128::MAX } else { (1u128 << bits) - 1 };
        all & u128::MAX.checked_shl(u32::from(bits - prefix)).unwrap_or(0)
    }
}

fn parse_cidr_prefix(raw: Option<&str>, max: u8, label: &str, trimmed: &str) -> Result<u8, String> {
    let prefix = match raw {
        Some(p) => p.parse::<u8>().map_err(|_| format!("Invalid {label} prefix length '{p}' in '{trimmed}'"))?,
        None => max,
    };
    if prefix > max {
        return Err(format!("{label} prefix length {prefix} out of range in '{trimmed}'"));
    }
    Ok(prefix)
}

impl IpCidr {
    pub fn parse(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err("Empty CIDR entry".to_string());
        }
        let (addr_str, prefix_opt) = match trimmed.split_once('/') {
            Some((a, p)) => (a.trim(), Some(p.trim())),
            None => (trimmed, None),
        };
        let ip: IpAddr = addr_str
            .trim_matches(|c| c == '[' || c == ']')
            .parse()
            .map_err(|e| format!("Invalid IP address '{addr_str}' in CIDR '{trimmed}': {e}"))?;
        match ip {
            IpAddr::V4(v4) => {
                let prefix = parse_cidr_prefix(prefix_opt, 32, "IPv4", trimmed)?;
                Ok(Self::V4 { network: u32::from(v4) & (cidr_mask(prefix, 32) as u32), prefix })
            }
            IpAddr::V6(v6) => {
                let prefix = parse_cidr_prefix(prefix_opt, 128, "IPv6", trimmed)?;
                if let (Some(v4), Some(v4_prefix)) = (v6.to_ipv4_mapped(), prefix.checked_sub(96)) {
                    return Ok(Self::V4 {
                        network: u32::from(v4) & (cidr_mask(v4_prefix, 32) as u32),
                        prefix: v4_prefix,
                    });
                }
                Ok(Self::V6 { network: u128::from(v6) & cidr_mask(prefix, 128), prefix })
            }
        }
    }

    pub fn contains(self, ip: IpAddr) -> bool {
        match (self, ip) {
            (Self::V4 { network, prefix }, IpAddr::V4(v4)) => {
                (u32::from(v4) & (cidr_mask(prefix, 32) as u32)) == network
            }
            (Self::V4 { network, prefix }, IpAddr::V6(v6)) => v6
                .to_ipv4_mapped()
                .is_some_and(|v4| (u32::from(v4) & (cidr_mask(prefix, 32) as u32)) == network),
            (Self::V6 { network, prefix }, IpAddr::V6(v6)) => {
                (u128::from(v6) & cidr_mask(prefix, 128)) == network
            }
            (Self::V6 { .. }, IpAddr::V4(_)) => false,
        }
    }
}

pub fn normalize_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
        IpAddr::V4(v4) => IpAddr::V4(v4),
    }
}

pub fn parse_cidr_list(raw: &str) -> Result<Vec<IpCidr>, String> {
    raw.split(',').map(str::trim).filter(|e| !e.is_empty()).map(IpCidr::parse).collect()
}

pub fn default_private_proxy_cidrs() -> Vec<IpCidr> {
    vec![
        IpCidr::V4 { network: u32::from(Ipv4Addr::new(127, 0, 0, 0)), prefix: 8 },
        IpCidr::V4 { network: u32::from(Ipv4Addr::new(10, 0, 0, 0)), prefix: 8 },
        IpCidr::V4 { network: u32::from(Ipv4Addr::new(172, 16, 0, 0)), prefix: 12 },
        IpCidr::V4 { network: u32::from(Ipv4Addr::new(192, 168, 0, 0)), prefix: 16 },
        IpCidr::V6 { network: u128::from(Ipv6Addr::LOCALHOST), prefix: 128 },
        IpCidr::V6 { network: u128::from(Ipv6Addr::new(0xfc00, 0, 0, 0, 0, 0, 0, 0)), prefix: 7 },
    ]
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SettingSource { Cli, Env, File, #[default] Default }

#[derive(Clone, Debug, Default)]
pub struct CliArgs {
    pub host: Option<String>,
    pub port: Option<u16>,
    pub data_dir: Option<PathBuf>,
    pub password: Option<String>,
    pub trust_proxy: Option<bool>,
    pub trusted_proxy_cidrs: Option<String>,
    pub tls_cert: Option<PathBuf>,
    pub tls_key: Option<PathBuf>,
    pub static_dir: Option<PathBuf>,
    pub show_help: bool,
    pub show_version: bool,
}

#[derive(Clone, Debug)]
pub struct WebServerConfig {
    pub host: String,
    pub port: u16,
    pub host_source: SettingSource,
    pub port_source: SettingSource,
    pub data_dir: PathBuf,
    pub password_override: Option<String>,
    pub trust_proxy: bool,
    pub trusted_proxy_cidrs: Vec<IpCidr>,
    pub tls_cert: Option<PathBuf>,
    pub tls_key: Option<PathBuf>,
    pub static_dir: Option<PathBuf>,
    pub session_ttl_hours: u64,
    pub file_config: WebUiFileConfig,
}

pub fn normalize_listen_host(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    let unwrapped = trimmed.strip_prefix('[').and_then(|v| v.strip_suffix(']')).unwrap_or(trimmed);
    if unwrapped.is_empty() {
        return Err("Listen host cannot be empty. Expected an IP address such as 127.0.0.1, ::1, or 0.0.0.0".to_string());
    }
    if unwrapped.eq_ignore_ascii_case("localhost") {
        return Ok("localhost".to_string());
    }
    unwrapped.parse::<IpAddr>().map_err(|e| {
        format!("Invalid listen host '{trimmed}': {e}. Expected an IP address such as 127.0.0.1, ::1, or 0.0.0.0")
    })?;
    Ok(unwrapped.to_string())
}

impl WebServerConfig {
    pub fn socket_addr(&self) -> Result<SocketAddr, String> {
        let normalized = normalize_listen_host(&self.host)?;
        let ip = if normalized.eq_ignore_ascii_case("localhost") {
            IpAddr::V4(Ipv4Addr::LOCALHOST)
        } else {
            normalized.parse::<IpAddr>().map_err(|e| {
                format!("Invalid listen host '{}': {e}. Expected an IP address such as 127.0.0.1, ::1, or 0.0.0.0", self.host)
            })?
        };
        Ok(SocketAddr::new(ip, self.port))
    }

    pub fn tls_enabled(&self) -> bool { self.tls_cert.is_some() && self.tls_key.is_some() }
    pub fn config_path(&self) -> PathBuf { self.data_dir.join(WEBUI_CONFIG_FILE) }

    pub fn display_url(&self) -> String {
        let scheme = if self.tls_enabled() { "https" } else { "http" };
        if self.host.contains(':') && !self.host.starts_with('[') {
            format!("{scheme}://[{}]:{}", self.host, self.port)
        } else {
            format!("{scheme}://{}:{}", self.host, self.port)
        }
    }
}

pub fn is_loopback_host(host: &str) -> bool {
    let trimmed = host.trim().trim_matches(|c| c == '[' || c == ']');
    trimmed.eq_ignore_ascii_case("localhost") || trimmed.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

pub fn usage_text() -> &'static str {
    concat!(
        "EasyCLIProxyAPI Headless WebUI (ecpa-web)\n\nUSAGE:\n  ecpa-web [OPTIONS]\n\nOPTIONS:\n",
        "  --cpa-antigravity-cli          Launch Antigravity CLI with the configured CPA models instead of starting the server\n",
        "    [--config-dir <PATH>]        Use an alternate Antigravity CLI configuration directory\n",
        "  --host <ADDR>                  Listen IP address (default: 127.0.0.1, env: ECPA_WEB_HOST)\n",
        "  --port <PORT>                  Listen TCP port (default: 9317, env: ECPA_WEB_PORT)\n",
        "  --data-dir <PATH>              Data directory for config/DB/credentials (env: ECPA_DATA_DIR)\n",
        "  --password <PASS>              Set or reset standalone WebUI login password on startup (env: ECPA_WEB_PASSWORD)\n",
        "  --trust-proxy                  Trust forwarding headers from loopback/private proxy peers (env: ECPA_WEB_TRUST_PROXY=1)\n",
        "  --trusted-proxy-cidrs <CIDRS>  Comma-separated reverse-proxy IPs/CIDRs trusted for X-Forwarded-* (env: ECPA_WEB_TRUSTED_PROXY_CIDRS)\n",
        "  --tls-cert <PATH>              PEM certificate chain for built-in HTTPS (env: ECPA_WEB_TLS_CERT)\n",
        "  --tls-key <PATH>               PEM private key for built-in HTTPS (env: ECPA_WEB_TLS_KEY)\n",
        "  --static-dir <PATH>            Serve frontend assets from directory instead of embedded dist (env: ECPA_WEB_STATIC_DIR)\n",
        "  -h, --help                     Print this help message\n",
        "  -V, --version                  Print version information\n"
    )
}

fn parse_nonzero_port(raw: &str, label: &str) -> Result<u16, String> {
    let port = raw.parse::<u16>().map_err(|_| format!("Invalid {label} value: {raw}"))?;
    if port == 0 { return Err(format!("{label} must be between 1 and 65535")); }
    Ok(port)
}

pub fn parse_cli_args<I, S>(iter: I) -> Result<CliArgs, String>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let (mut args, mut it) = (CliArgs::default(), iter.into_iter().map(Into::into));
    while let Some(arg) = it.next() {
        let (flag, inline) = match arg.split_once('=') {
            Some((k, v)) if k.starts_with("--") => (k.to_string(), Some(v.to_string())),
            _ => (arg, None),
        };
        let mut req_val = || -> Result<String, String> {
            inline.clone().or_else(|| it.next()).filter(|v| !v.is_empty()).ok_or_else(|| format!("Option {flag} requires a value"))
        };
        match flag.as_str() {
            "-h" | "--help" => args.show_help = true,
            "-V" | "--version" => args.show_version = true,
            "--host" => args.host = Some(req_val()?),
            "--port" => args.port = Some(parse_nonzero_port(&req_val()?, "Option --port")?),
            "--data-dir" => args.data_dir = Some(PathBuf::from(req_val()?)),
            "--password" => {
                let value = req_val()?;
                if value.trim().is_empty() { return Err("Option --password cannot be empty or whitespace-only".to_string()); }
                args.password = Some(value);
            }
            "--no-auth" => return Err("Option --no-auth has been removed for security reasons (DNS rebinding protection). WebUI authentication is always enabled; use the auto-generated password or pass --password <PASS> (or ECPA_WEB_PASSWORD) on startup to set or reset it.".to_string()),
            "--trust-proxy" => args.trust_proxy = Some(true),
            "--trusted-proxy-cidrs" => args.trusted_proxy_cidrs = Some(req_val()?),
            "--tls-cert" => args.tls_cert = Some(PathBuf::from(req_val()?)),
            "--tls-key" => args.tls_key = Some(PathBuf::from(req_val()?)),
            "--static-dir" => args.static_dir = Some(PathBuf::from(req_val()?)),
            "--portable-update-ack" => { let _ = req_val()?; }
            "--preserve-core" | "--autostart" => {}
            other => return Err(format!("Unknown argument: {other}\n\n{}", usage_text())),
        }
    }
    Ok(args)
}

fn parse_bool_str(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

fn check_removed_no_auth_env(raw: Option<&str>) -> Result<(), String> {
    if raw.and_then(parse_bool_str) == Some(true) {
        return Err("Environment variable ECPA_WEB_NO_AUTH has been removed for security reasons (DNS rebinding protection). WebUI authentication is always enabled; use the auto-generated password or set --password <PASS> / ECPA_WEB_PASSWORD on startup to set or reset it.".to_string());
    }
    Ok(())
}

fn non_empty_env(key: &str) -> Option<String> {
    env::var(key).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

fn resolve_sourced<T>(cli: Option<T>, env_val: Option<T>, file_val: Option<T>, default: T) -> (T, SettingSource) {
    if let Some(v) = cli { (v, SettingSource::Cli) }
    else if let Some(v) = env_val { (v, SettingSource::Env) }
    else if let Some(v) = file_val { (v, SettingSource::File) }
    else { (default, SettingSource::Default) }
}

fn pick_path(cli: &Option<PathBuf>, env_key: &str, file: &Option<String>) -> Option<PathBuf> {
    cli.clone().or_else(|| non_empty_env(env_key).map(PathBuf::from)).or_else(|| file.as_deref().map(PathBuf::from))
}

pub fn load_file_config(path: &Path) -> Result<WebUiFileConfig, String> { ecpa_core::read_webui_config_from_path(path) }
pub fn save_file_config(path: &Path, config: &WebUiFileConfig) -> Result<(), String> { ecpa_core::write_webui_config_to_path(path, config) }

pub(crate) fn resolve_data_dir(cli: &CliArgs) -> Result<PathBuf, String> {
    let data_dir = match cli.data_dir.clone().or_else(|| non_empty_env("ECPA_DATA_DIR").map(PathBuf::from)) {
        Some(dir) => dir,
        None => ecpa_core::core_base_dir()?,
    };
    let data_dir = if data_dir.is_relative() {
        env::current_dir().map_err(|e| format!("Failed to resolve current working directory: {e}"))?.join(data_dir)
    } else {
        data_dir
    };
    Ok(data_dir)
}

pub fn resolve_config(cli: &CliArgs) -> Result<WebServerConfig, String> {
    resolve_config_at(cli, resolve_data_dir(cli)?)
}

pub(crate) fn resolve_config_at(cli: &CliArgs, data_dir: PathBuf) -> Result<WebServerConfig, String> {
    fs::create_dir_all(&data_dir).map_err(|e| format!("Failed to create data directory {}: {e}", data_dir.display()))?;

    let file_config = load_file_config(&data_dir.join(WEBUI_CONFIG_FILE))?;
    check_removed_no_auth_env(env::var("ECPA_WEB_NO_AUTH").ok().as_deref())?;

    let env_port = non_empty_env("ECPA_WEB_PORT").map(|raw| parse_nonzero_port(&raw, "ECPA_WEB_PORT")).transpose()?;
    let file_port = match file_config.port {
        Some(0) => return Err("config.toml [webui].port must be between 1 and 65535".to_string()),
        other => other,
    };
    let (raw_host, host_source) = resolve_sourced(cli.host.clone(), non_empty_env("ECPA_WEB_HOST"), file_config.host.clone(), DEFAULT_WEB_HOST.to_string());
    let host = normalize_listen_host(&raw_host)?;
    let (port, port_source) = resolve_sourced(cli.port, env_port, file_port, DEFAULT_WEB_PORT);

    let raw_cidrs = cli.trusted_proxy_cidrs.clone().or_else(|| non_empty_env("ECPA_WEB_TRUSTED_PROXY_CIDRS")).or_else(|| file_config.trusted_proxy_cidrs.clone());
    let trust_flag = cli.trust_proxy.or_else(|| env::var("ECPA_WEB_TRUST_PROXY").ok().and_then(|s| parse_bool_str(&s))).or(file_config.trust_proxy).unwrap_or(false);
    let trusted_proxy_cidrs = match raw_cidrs.as_deref() {
        Some(raw) if !raw.trim().is_empty() => parse_cidr_list(raw)?,
        _ if trust_flag => default_private_proxy_cidrs(),
        _ => Vec::new(),
    };
    let tls_cert = pick_path(&cli.tls_cert, "ECPA_WEB_TLS_CERT", &file_config.tls_cert);
    let tls_key = pick_path(&cli.tls_key, "ECPA_WEB_TLS_KEY", &file_config.tls_key);
    let static_dir = pick_path(&cli.static_dir, "ECPA_WEB_STATIC_DIR", &file_config.static_dir);
    validate_config(tls_cert.as_deref(), tls_key.as_deref())?;

    let resolved = WebServerConfig {
        host, port, host_source, port_source, data_dir,
        password_override: cli.password.clone().or_else(|| non_empty_env("ECPA_WEB_PASSWORD")),
        trust_proxy: !trusted_proxy_cidrs.is_empty(),
        trusted_proxy_cidrs, tls_cert, tls_key, static_dir,
        session_ttl_hours: file_config.session_ttl_hours.unwrap_or(DEFAULT_SESSION_TTL_HOURS).clamp(1, 24 * 365),
        file_config,
    };
    let _ = resolved.socket_addr()?;
    Ok(resolved)
}

pub fn validate_config(tls_cert: Option<&Path>, tls_key: Option<&Path>) -> Result<(), String> {
    if tls_cert.is_some() != tls_key.is_some() {
        return Err("Both --tls-cert and --tls-key must be specified together to enable built-in HTTPS".to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cli_flags_and_equals_syntax() {
        let parsed = parse_cli_args(["--host=0.0.0.0", "--port", "9400", "--data-dir", "/tmp/ecpa", "--trust-proxy", "--password=secret-pass"]).unwrap();
        assert_eq!(parsed.host.as_deref(), Some("0.0.0.0"));
        assert_eq!(parsed.port, Some(9400));
        assert_eq!(parsed.data_dir.as_deref(), Some(Path::new("/tmp/ecpa")));
        assert_eq!(parsed.trust_proxy, Some(true));
        assert_eq!(parsed.password.as_deref(), Some("secret-pass"));
    }

    #[test]
    fn rejects_removed_no_auth_flag_and_env() {
        let cli_err = parse_cli_args(["--no-auth"]).unwrap_err();
        assert!(cli_err.contains("--no-auth") && cli_err.contains("--password"));
        let env_err = check_removed_no_auth_env(Some("1")).unwrap_err();
        assert!(env_err.contains("ECPA_WEB_NO_AUTH") && env_err.contains("--password"));
        assert!(check_removed_no_auth_env(Some("true")).is_err());
        for ok in [Some("0"), Some("false"), None] { assert!(check_removed_no_auth_env(ok).is_ok()); }
        assert!(parse_cli_args(["--password", "   "]).is_err());
    }

    #[test]
    fn rejects_partial_tls_configuration() {
        assert!(validate_config(Some(Path::new("cert.pem")), None).is_err());
        assert!(validate_config(None, Some(Path::new("key.pem"))).is_err());
        assert!(validate_config(Some(Path::new("cert.pem")), Some(Path::new("key.pem"))).is_ok());
    }

    #[test]
    fn parses_cidr_lists_and_matches_ipv4_and_ipv6() {
        let cidrs = parse_cidr_list("127.0.0.1/32, 172.16.0.0/12, ::1, 2001:db8::/32").unwrap();
        assert_eq!(cidrs.len(), 4);
        for (ip, expected) in [("127.0.0.1", true), ("::ffff:127.0.0.1", true), ("172.18.0.1", true), ("8.8.8.8", false), ("::1", true), ("2001:db8::1", true)] {
            assert_eq!(cidrs.iter().any(|c| c.contains(ip.parse().unwrap())), expected, "ip={ip}");
        }
        assert!(parse_cidr_list("127.0.0.1/33").is_err() && parse_cidr_list("not-an-ip").is_err());
    }

    #[test]
    fn parses_and_matches_ipv4_mapped_ipv6_cidrs() {
        let host = IpCidr::parse("::ffff:127.0.0.1").unwrap();
        assert!(host.contains("127.0.0.1".parse().unwrap()));
        assert!(host.contains("::ffff:127.0.0.1".parse().unwrap()));
        assert!(!host.contains("127.0.0.2".parse().unwrap()));

        let subnet = IpCidr::parse("::ffff:10.0.0.0/104").unwrap();
        assert!(subnet.contains("10.1.2.3".parse().unwrap()));
        assert!(subnet.contains("::ffff:10.1.2.3".parse().unwrap()));
        assert!(!subnet.contains("11.0.0.1".parse().unwrap()));

        let all_v6 = IpCidr::parse("::/0").unwrap();
        assert!(all_v6.contains("::ffff:127.0.0.1".parse().unwrap()));
        assert!(all_v6.contains("2001:db8::1".parse().unwrap()));
        assert!(!all_v6.contains("127.0.0.1".parse().unwrap()));
    }

    #[test]
    fn normalizes_listen_host_and_loads_utf8_bom_config_toml_webui_section() {
        for (raw, expected) in [(" 0.0.0.0 ", Some("0.0.0.0")), ("[::]", Some("::")), ("LocalHost", Some("localhost")), ("", None), ("not-an-ip", None)] {
            assert_eq!(normalize_listen_host(raw).ok().as_deref(), expected);
        }
        let path = ecpa_core::unique_test_temp_path("ecpa-web-bom-test.toml");
        fs::write(&path, "\u{feff}host = \"127.0.0.1\"\nport = 8317\n\n[webui]\nhost = \"0.0.0.0\"\nport = 9321\n").unwrap();
        let parsed = load_file_config(&path).unwrap();
        assert_eq!((parsed.host.as_deref(), parsed.port), (Some("0.0.0.0"), Some(9321)));
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn parse_cli_args_ignores_portable_update_ack_flag() {
        let parsed = parse_cli_args(["--host", "192.168.100.184", "--portable-update-ack", "/tmp/update-started.ack", "--port", "9317"]).unwrap();
        assert_eq!((parsed.host.as_deref(), parsed.port), (Some("192.168.100.184"), Some(9317)));
        let inline = parse_cli_args(["--portable-update-ack=/tmp/update-started.ack", "--preserve-core"]).unwrap();
        assert!(inline.host.is_none() && parse_cli_args(["--management-key", "some-key"]).is_err());
    }
}
