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

impl IpCidr {
    pub fn parse(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err("Empty CIDR entry".to_string());
        }
        let (addr_str, prefix_opt) = match trimmed.split_once('/') {
            Some((addr, prefix)) => (addr.trim(), Some(prefix.trim())),
            None => (trimmed, None),
        };
        let ip: IpAddr = addr_str
            .trim_matches(|c| c == '[' || c == ']')
            .parse()
            .map_err(|error| format!("Invalid IP address '{addr_str}' in CIDR '{trimmed}': {error}"))?;
        match ip {
            IpAddr::V4(v4) => {
                let prefix = match prefix_opt {
                    Some(p) => p
                        .parse::<u8>()
                        .map_err(|_| format!("Invalid IPv4 prefix length '{p}' in '{trimmed}'"))?,
                    None => 32,
                };
                if prefix > 32 {
                    return Err(format!("IPv4 prefix length {prefix} out of range in '{trimmed}'"));
                }
                let mask = if prefix == 0 {
                    0
                } else {
                    u32::MAX.checked_shl(u32::from(32 - prefix)).unwrap_or(0)
                };
                Ok(Self::V4 {
                    network: u32::from(v4) & mask,
                    prefix,
                })
            }
            IpAddr::V6(v6) => {
                let prefix = match prefix_opt {
                    Some(p) => p
                        .parse::<u8>()
                        .map_err(|_| format!("Invalid IPv6 prefix length '{p}' in '{trimmed}'"))?,
                    None => 128,
                };
                if prefix > 128 {
                    return Err(format!("IPv6 prefix length {prefix} out of range in '{trimmed}'"));
                }
                let mask = if prefix == 0 {
                    0
                } else {
                    u128::MAX.checked_shl(u32::from(128 - prefix)).unwrap_or(0)
                };
                Ok(Self::V6 {
                    network: u128::from(v6) & mask,
                    prefix,
                })
            }
        }
    }

    pub fn contains(self, ip: IpAddr) -> bool {
        let ip = normalize_ip(ip);
        match (self, ip) {
            (Self::V4 { network, prefix }, IpAddr::V4(v4)) => {
                let mask = if prefix == 0 {
                    0
                } else {
                    u32::MAX.checked_shl(u32::from(32 - prefix)).unwrap_or(0)
                };
                (u32::from(v4) & mask) == network
            }
            (Self::V6 { network, prefix }, IpAddr::V6(v6)) => {
                let mask = if prefix == 0 {
                    0
                } else {
                    u128::MAX.checked_shl(u32::from(128 - prefix)).unwrap_or(0)
                };
                (u128::from(v6) & mask) == network
            }
            _ => false,
        }
    }
}

pub fn normalize_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6
            .to_ipv4_mapped()
            .map(IpAddr::V4)
            .unwrap_or(IpAddr::V6(v6)),
        IpAddr::V4(v4) => IpAddr::V4(v4),
    }
}

pub fn parse_cidr_list(raw: &str) -> Result<Vec<IpCidr>, String> {
    let mut cidrs = Vec::new();
    for entry in raw.split(',') {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            continue;
        }
        cidrs.push(IpCidr::parse(trimmed)?);
    }
    Ok(cidrs)
}

pub fn default_private_proxy_cidrs() -> Vec<IpCidr> {
    [
        IpCidr::V4 {
            network: u32::from(Ipv4Addr::new(127, 0, 0, 0)),
            prefix: 8,
        },
        IpCidr::V4 {
            network: u32::from(Ipv4Addr::new(10, 0, 0, 0)),
            prefix: 8,
        },
        IpCidr::V4 {
            network: u32::from(Ipv4Addr::new(172, 16, 0, 0)),
            prefix: 12,
        },
        IpCidr::V4 {
            network: u32::from(Ipv4Addr::new(192, 168, 0, 0)),
            prefix: 16,
        },
        IpCidr::V6 {
            network: u128::from(Ipv6Addr::LOCALHOST),
            prefix: 128,
        },
        IpCidr::V6 {
            network: u128::from(Ipv6Addr::new(0xfc00, 0, 0, 0, 0, 0, 0, 0)),
            prefix: 7,
        },
    ]
    .to_vec()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SettingSource {
    Cli,
    Env,
    File,
    #[default]
    Default,
}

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
    let unwrapped = trimmed
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(trimmed);
    if unwrapped.is_empty() {
        return Err(
            "Listen host cannot be empty. Expected an IP address such as 127.0.0.1, ::1, or 0.0.0.0"
                .to_string(),
        );
    }
    if unwrapped.eq_ignore_ascii_case("localhost") {
        return Ok("localhost".to_string());
    }
    unwrapped.parse::<IpAddr>().map_err(|error| {
        format!(
            "Invalid listen host '{trimmed}': {error}. Expected an IP address such as 127.0.0.1, ::1, or 0.0.0.0"
        )
    })?;
    Ok(unwrapped.to_string())
}

impl WebServerConfig {
    pub fn socket_addr(&self) -> Result<SocketAddr, String> {
        let normalized = normalize_listen_host(&self.host)?;
        let ip: IpAddr = if normalized.eq_ignore_ascii_case("localhost") {
            IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)
        } else {
            normalized.parse::<IpAddr>().map_err(|error| {
                format!(
                    "Invalid listen host '{}': {error}. Expected an IP address such as 127.0.0.1, ::1, or 0.0.0.0",
                    self.host
                )
            })?
        };
        Ok(SocketAddr::new(ip, self.port))
    }

    pub fn tls_enabled(&self) -> bool {
        self.tls_cert.is_some() && self.tls_key.is_some()
    }

    pub fn config_path(&self) -> PathBuf {
        self.data_dir.join(WEBUI_CONFIG_FILE)
    }

    pub fn display_url(&self) -> String {
        let scheme = if self.tls_enabled() { "https" } else { "http" };
        let host = if self.host.contains(':') && !self.host.starts_with('[') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        format!("{scheme}://{host}:{}", self.port)
    }
}

pub fn is_loopback_host(host: &str) -> bool {
    let trimmed = host.trim().trim_matches(|c| c == '[' || c == ']');
    if trimmed.eq_ignore_ascii_case("localhost") {
        return true;
    }
    trimmed
        .parse::<IpAddr>()
        .is_ok_and(|ip| ip.is_loopback())
}

pub fn usage_text() -> &'static str {
    concat!(
        "EasyCLIProxyAPI Headless WebUI (ecpa-web)\n\n",
        "USAGE:\n",
        "  ecpa-web [OPTIONS]\n\n",
        "OPTIONS:\n",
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

pub fn parse_cli_args<I, S>(iter: I) -> Result<CliArgs, String>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let mut args = CliArgs::default();
    let mut it = iter.into_iter().map(Into::into);
    while let Some(arg) = it.next() {
        let (flag, inline_value) = match arg.split_once('=') {
            Some((k, v)) if k.starts_with("--") => (k.to_string(), Some(v.to_string())),
            _ => (arg, None),
        };
        let next_val = |flag_name: &str, inline: Option<String>, it: &mut dyn Iterator<Item = String>| -> Result<String, String> {
            inline
                .or_else(|| it.next())
                .filter(|v| !v.is_empty())
                .ok_or_else(|| format!("Option {flag_name} requires a value"))
        };
        match flag.as_str() {
            "-h" | "--help" => args.show_help = true,
            "-V" | "--version" => args.show_version = true,
            "--host" => args.host = Some(next_val("--host", inline_value, &mut it)?),
            "--port" => {
                let raw = next_val("--port", inline_value, &mut it)?;
                let port = raw
                    .parse::<u16>()
                    .map_err(|_| format!("Invalid --port value: {raw}"))?;
                if port == 0 {
                    return Err("Option --port must be between 1 and 65535".to_string());
                }
                args.port = Some(port);
            }
            "--data-dir" => {
                args.data_dir = Some(PathBuf::from(next_val("--data-dir", inline_value, &mut it)?));
            }
            "--password" => {
                let value = next_val("--password", inline_value, &mut it)?;
                if value.trim().is_empty() {
                    return Err("Option --password cannot be empty or whitespace-only".to_string());
                }
                args.password = Some(value);
            }
            "--no-auth" => {
                return Err(
                    "Option --no-auth has been removed for security reasons (DNS rebinding protection). WebUI authentication is always enabled; use the auto-generated password or pass --password <PASS> (or ECPA_WEB_PASSWORD) on startup to set or reset it."
                        .to_string(),
                );
            }
            "--trust-proxy" => args.trust_proxy = Some(true),
            "--trusted-proxy-cidrs" => {
                args.trusted_proxy_cidrs =
                    Some(next_val("--trusted-proxy-cidrs", inline_value, &mut it)?);
            }
            "--tls-cert" => {
                args.tls_cert = Some(PathBuf::from(next_val("--tls-cert", inline_value, &mut it)?));
            }
            "--tls-key" => {
                args.tls_key = Some(PathBuf::from(next_val("--tls-key", inline_value, &mut it)?));
            }
            "--static-dir" => {
                args.static_dir =
                    Some(PathBuf::from(next_val("--static-dir", inline_value, &mut it)?));
            }
            "--portable-update-ack" => {
                let _ = next_val("--portable-update-ack", inline_value, &mut it)?;
            }
            "--preserve-core" | "--autostart" => {}
            other => {
                return Err(format!("Unknown argument: {other}\n\n{}", usage_text()));
            }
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

fn parse_env_bool(key: &str) -> Option<bool> {
    let raw = env::var(key).ok()?;
    parse_bool_str(&raw)
}

fn check_removed_no_auth_env(raw: Option<&str>) -> Result<(), String> {
    if raw.and_then(parse_bool_str) == Some(true) {
        return Err(
            "Environment variable ECPA_WEB_NO_AUTH has been removed for security reasons (DNS rebinding protection). WebUI authentication is always enabled; use the auto-generated password or set --password <PASS> / ECPA_WEB_PASSWORD on startup to set or reset it."
                .to_string(),
        );
    }
    Ok(())
}

fn non_empty_env(key: &str) -> Option<String> {
    env::var(key)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

pub fn load_file_config(path: &Path) -> Result<WebUiFileConfig, String> {
    ecpa_core::read_webui_config_from_path(path)
}

pub fn save_file_config(path: &Path, config: &WebUiFileConfig) -> Result<(), String> {
    ecpa_core::write_webui_config_to_path(path, config)
}

pub fn resolve_config(cli: &CliArgs) -> Result<WebServerConfig, String> {
    let data_dir = match cli
        .data_dir
        .clone()
        .or_else(|| non_empty_env("ECPA_DATA_DIR").map(PathBuf::from))
    {
        Some(dir) => dir,
        None => ecpa_core::core_base_dir()?,
    };
    let data_dir = if data_dir.is_relative() {
        env::current_dir()
            .map_err(|error| format!("Failed to resolve current working directory: {error}"))?
            .join(data_dir)
    } else {
        data_dir
    };
    fs::create_dir_all(&data_dir).map_err(|error| {
        format!(
            "Failed to create data directory {}: {error}",
            data_dir.display()
        )
    })?;

    let file_config = load_file_config(&data_dir.join(WEBUI_CONFIG_FILE))?;

    let env_host = non_empty_env("ECPA_WEB_HOST");
    let env_port = match non_empty_env("ECPA_WEB_PORT") {
        Some(raw) => {
            let port = raw
                .parse::<u16>()
                .map_err(|_| format!("Invalid ECPA_WEB_PORT value: {raw}"))?;
            if port == 0 {
                return Err("ECPA_WEB_PORT must be between 1 and 65535".to_string());
            }
            Some(port)
        }
        None => None,
    };
    check_removed_no_auth_env(env::var("ECPA_WEB_NO_AUTH").ok().as_deref())?;
    let env_password = non_empty_env("ECPA_WEB_PASSWORD");
    let env_trust_proxy = parse_env_bool("ECPA_WEB_TRUST_PROXY");
    let env_trusted_proxy_cidrs = non_empty_env("ECPA_WEB_TRUSTED_PROXY_CIDRS");
    let env_tls_cert = non_empty_env("ECPA_WEB_TLS_CERT").map(PathBuf::from);
    let env_tls_key = non_empty_env("ECPA_WEB_TLS_KEY").map(PathBuf::from);
    let env_static_dir = non_empty_env("ECPA_WEB_STATIC_DIR").map(PathBuf::from);

    let (raw_host, host_source) = if let Some(host) = cli.host.clone() {
        (host, SettingSource::Cli)
    } else if let Some(host) = env_host {
        (host, SettingSource::Env)
    } else if let Some(host) = file_config.host.clone() {
        (host, SettingSource::File)
    } else {
        (DEFAULT_WEB_HOST.to_string(), SettingSource::Default)
    };
    let host = normalize_listen_host(&raw_host)?;
    let (port, port_source) = if let Some(port) = cli.port {
        (port, SettingSource::Cli)
    } else if let Some(port) = env_port {
        (port, SettingSource::Env)
    } else if let Some(port) = file_config.port {
        if port == 0 {
            return Err("config.toml [webui].port must be between 1 and 65535".to_string());
        }
        (port, SettingSource::File)
    } else {
        (DEFAULT_WEB_PORT, SettingSource::Default)
    };
    let raw_trusted_cidrs = cli
        .trusted_proxy_cidrs
        .clone()
        .or(env_trusted_proxy_cidrs)
        .or_else(|| file_config.trusted_proxy_cidrs.clone());
    let trust_proxy_flag = cli
        .trust_proxy
        .or(env_trust_proxy)
        .or(file_config.trust_proxy)
        .unwrap_or(false);
    let trusted_proxy_cidrs = match raw_trusted_cidrs.as_deref() {
        Some(raw) if !raw.trim().is_empty() => parse_cidr_list(raw)?,
        _ if trust_proxy_flag => default_private_proxy_cidrs(),
        _ => Vec::new(),
    };
    let trust_proxy = !trusted_proxy_cidrs.is_empty();
    let tls_cert = cli
        .tls_cert
        .clone()
        .or(env_tls_cert)
        .or_else(|| file_config.tls_cert.clone().map(PathBuf::from));
    let tls_key = cli
        .tls_key
        .clone()
        .or(env_tls_key)
        .or_else(|| file_config.tls_key.clone().map(PathBuf::from));
    let static_dir = cli
        .static_dir
        .clone()
        .or(env_static_dir)
        .or_else(|| file_config.static_dir.clone().map(PathBuf::from));
    let password_override = cli.password.clone().or(env_password);
    let session_ttl_hours = file_config
        .session_ttl_hours
        .unwrap_or(DEFAULT_SESSION_TTL_HOURS)
        .clamp(1, 24 * 365);

    validate_config(tls_cert.as_deref(), tls_key.as_deref())?;

    let resolved = WebServerConfig {
        host,
        port,
        host_source,
        port_source,
        data_dir,
        password_override,
        trust_proxy,
        trusted_proxy_cidrs,
        tls_cert,
        tls_key,
        static_dir,
        session_ttl_hours,
        file_config,
    };
    let _ = resolved.socket_addr()?;
    Ok(resolved)
}

pub fn validate_config(tls_cert: Option<&Path>, tls_key: Option<&Path>) -> Result<(), String> {
    if tls_cert.is_some() != tls_key.is_some() {
        return Err(
            "Both --tls-cert and --tls-key must be specified together to enable built-in HTTPS"
                .to_string(),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cli_flags_and_equals_syntax() {
        let parsed = parse_cli_args([
            "--host=0.0.0.0",
            "--port",
            "9400",
            "--data-dir",
            "/tmp/ecpa",
            "--trust-proxy",
            "--password=secret-pass",
        ])
        .unwrap();
        assert_eq!(parsed.host.as_deref(), Some("0.0.0.0"));
        assert_eq!(parsed.port, Some(9400));
        assert_eq!(parsed.data_dir.as_deref(), Some(Path::new("/tmp/ecpa")));
        assert_eq!(parsed.trust_proxy, Some(true));
        assert_eq!(parsed.password.as_deref(), Some("secret-pass"));
    }

    #[test]
    fn rejects_removed_no_auth_flag_and_env() {
        let cli_err = parse_cli_args(["--no-auth"]).unwrap_err();
        assert!(cli_err.contains("--no-auth"));
        assert!(cli_err.contains("--password"));

        let env_err = check_removed_no_auth_env(Some("1")).unwrap_err();
        assert!(env_err.contains("ECPA_WEB_NO_AUTH"));
        assert!(env_err.contains("--password"));
        assert!(check_removed_no_auth_env(Some("true")).is_err());
        assert!(check_removed_no_auth_env(Some("0")).is_ok());
        assert!(check_removed_no_auth_env(Some("false")).is_ok());
        assert!(check_removed_no_auth_env(None).is_ok());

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
        assert!(cidrs.iter().any(|c| c.contains("127.0.0.1".parse().unwrap())));
        assert!(cidrs.iter().any(|c| c.contains("::ffff:127.0.0.1".parse().unwrap())));
        assert!(cidrs.iter().any(|c| c.contains("172.18.0.1".parse().unwrap())));
        assert!(!cidrs.iter().any(|c| c.contains("8.8.8.8".parse().unwrap())));
        assert!(cidrs.iter().any(|c| c.contains("::1".parse().unwrap())));
        assert!(cidrs.iter().any(|c| c.contains("2001:db8::1".parse().unwrap())));
        assert!(parse_cidr_list("127.0.0.1/33").is_err());
        assert!(parse_cidr_list("not-an-ip").is_err());
    }

    #[test]
    fn normalizes_listen_host_and_loads_utf8_bom_config_toml_webui_section() {
        assert_eq!(normalize_listen_host(" 0.0.0.0 ").unwrap(), "0.0.0.0");
        assert_eq!(normalize_listen_host("[::]").unwrap(), "::");
        assert_eq!(normalize_listen_host("LocalHost").unwrap(), "localhost");
        assert!(normalize_listen_host("").is_err());
        assert!(normalize_listen_host("not-an-ip").is_err());

        let path = std::env::temp_dir().join(format!(
            "ecpa-web-bom-test-{}.toml",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::write(
            &path,
            "\u{feff}host = \"127.0.0.1\"\nport = 8317\n\n[webui]\nhost = \"0.0.0.0\"\nport = 9321\n",
        )
        .unwrap();
        let parsed = load_file_config(&path).unwrap();
        assert_eq!(parsed.host.as_deref(), Some("0.0.0.0"));
        assert_eq!(parsed.port, Some(9321));
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn parse_cli_args_ignores_portable_update_ack_flag() {
        let parsed = parse_cli_args([
            "--host",
            "192.168.100.184",
            "--portable-update-ack",
            "/tmp/update-started.ack",
            "--port",
            "9317",
        ])
        .unwrap();
        assert_eq!(parsed.host.as_deref(), Some("192.168.100.184"));
        assert_eq!(parsed.port, Some(9317));

        let inline = parse_cli_args([
            "--portable-update-ack=/tmp/update-started.ack",
            "--preserve-core",
        ])
        .unwrap();
        assert!(inline.host.is_none());
        assert!(parse_cli_args(["--management-key", "some-key"]).is_err());
    }
}
