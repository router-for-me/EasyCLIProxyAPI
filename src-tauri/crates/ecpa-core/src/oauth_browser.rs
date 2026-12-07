use super::*;

const DEFAULT_BROWSER: &str = "default";
const NO_AUTO_OPEN: &str = "none";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OAuthBrowserOption { id: &'static str, label: &'static str }

struct BrowserSpec { id: &'static str, label: &'static str, executable: PathBuf }

#[ecpa_macros::ecpa_command]
pub(crate) fn list_oauth_browsers() -> Vec<OAuthBrowserOption> {
    std::iter::once(OAuthBrowserOption { id: DEFAULT_BROWSER, label: "System Default" })
        .chain(browser_specs().into_iter().map(|b| OAuthBrowserOption { id: b.id, label: b.label }))
        .collect()
}

#[ecpa_macros::ecpa_command]
pub(crate) fn open_oauth_url(app: crate::runtime::AppHandle, url: String, browser: Option<String>) -> Result<(), String> {
    open_oauth_url_inner(&app, &url, browser.as_deref()).map(|_| ())
}

pub(crate) fn open_oauth_url_inner(
    app: &crate::runtime::AppHandle, url: &str, browser: Option<&str>,
) -> Result<crate::runtime::OpenUrlOutcome, String> {
    let url = validate_http_url(url)?;
    let browser = browser.map(str::trim).filter(|v| !v.is_empty()).unwrap_or(DEFAULT_BROWSER);
    if browser == NO_AUTO_OPEN || !app.capabilities().can_open_local_browser {
        return Ok(crate::runtime::OpenUrlOutcome::ClientOpenRequired);
    }
    if browser == DEFAULT_BROWSER { return app.host().open_url(url, None); }
    let selected = browser_specs().into_iter().find(|c| c.id == browser)
        .ok_or_else(|| format!("The selected browser is not installed: {browser}"))?;
    app.host().open_url(url, Some(&selected.executable.to_string_lossy()))
        .map_err(|e| format!("Failed to open {}: {e}", selected.label))
}

fn validate_http_url(url: &str) -> Result<&str, String> {
    let url = url.trim();
    if url.starts_with("http://") || url.starts_with("https://") { Ok(url) } else { Err("Only http/https links can be opened".into()) }
}

#[cfg(target_os = "windows")]
fn browser_specs() -> Vec<BrowserSpec> {
    const SPECS: &[(&str, &str, &[&str], &str)] = &[
        ("edge", "Microsoft Edge", &["LOCALAPPDATA", "ProgramFiles(x86)", "ProgramFiles"], "Microsoft/Edge/Application/msedge.exe"),
        ("chrome", "Google Chrome", &["LOCALAPPDATA", "ProgramFiles", "ProgramFiles(x86)"], "Google/Chrome/Application/chrome.exe"),
        ("brave", "Brave", &["LOCALAPPDATA", "ProgramFiles", "ProgramFiles(x86)"], "BraveSoftware/Brave-Browser/Application/brave.exe"),
        ("firefox", "Mozilla Firefox", &["ProgramFiles", "ProgramFiles(x86)"], "Mozilla Firefox/firefox.exe"),
    ];
    SPECS.iter().filter_map(|&(id, label, roots, rel)| {
        roots.iter().filter_map(env::var_os).map(|r| PathBuf::from(r).join(rel)).find(|p| p.is_file())
            .map(|executable| BrowserSpec { id, label, executable })
    }).collect()
}

#[cfg(target_os = "macos")]
fn browser_specs() -> Vec<BrowserSpec> {
    const SPECS: &[(&str, &str, &str)] = &[
        ("safari", "Safari", "Safari.app"), ("chrome", "Google Chrome", "Google Chrome.app"),
        ("firefox", "Mozilla Firefox", "Firefox.app"), ("brave", "Brave", "Brave Browser.app"),
        ("edge", "Microsoft Edge", "Microsoft Edge.app"),
    ];
    let roots = [PathBuf::from("/Applications"), env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join("Applications")];
    SPECS.iter().filter_map(|&(id, label, bundle)| {
        roots.iter().map(|r| r.join(bundle)).find(|p| p.is_dir()).map(|executable| BrowserSpec { id, label, executable })
    }).collect()
}

#[cfg(target_os = "linux")]
fn browser_specs() -> Vec<BrowserSpec> {
    const SPECS: &[(&str, &str, &[&str])] = &[
        ("chrome", "Google Chrome", &["google-chrome", "google-chrome-stable"]),
        ("firefox", "Mozilla Firefox", &["firefox"]),
        ("brave", "Brave", &["brave-browser", "brave"]),
        ("edge", "Microsoft Edge", &["microsoft-edge", "microsoft-edge-stable"]),
    ];
    let dirs: Vec<PathBuf> = env::var_os("PATH").map(|p| env::split_paths(&p).collect()).unwrap_or_default();
    SPECS.iter().filter_map(|&(id, label, names)| {
        dirs.iter().flat_map(|r| names.iter().map(move |n| r.join(n))).find(|p| p.is_file())
            .map(|executable| BrowserSpec { id, label, executable })
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oauth_browser_urls_only_allow_http_and_https() {
        assert_eq!(validate_http_url(" https://example.com ").unwrap(), "https://example.com");
        assert!(validate_http_url("file:///tmp/token").is_err());
        assert!(validate_http_url("javascript:alert(1)").is_err());
    }
}
