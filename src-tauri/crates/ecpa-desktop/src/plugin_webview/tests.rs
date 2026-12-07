use super::*;

fn bounds(x: f64, y: f64, width: f64, height: f64) -> Bounds {
    Bounds { x, y, width, height, viewport_height: 768.0 }
}

fn main_bounds(height: f64) -> PlacedBounds {
    PlacedBounds { x: 0.0, y: 0.0, width: 1280.0, height }
}

fn labels() -> Labels {
    Labels { back: "Back".into(), reload: "Reload".into(), open_external: "Open in browser".into(), grip: "Move".into() }
}

fn test_session() -> Session {
    Session { origin: "http://127.0.0.1:8317".into(), key: "k".into(), labels: labels(), url: "http://127.0.0.1:8317/a".into() }
}

fn first_literal(script: &str, marker: &str) -> String {
    serde_json::Deserializer::from_str(script.split(marker).nth(1).unwrap())
        .into_iter::<String>().next().unwrap().unwrap()
}

#[test]
fn abrupt_frontend_loss_releases_ownership_but_keeps_healthy_session() {
    let mut inner = Inner::default();
    let placed = Some(main_bounds(768.0));
    assert!(inner.begin(10, placed));
    inner.browser_pid = Some(200);
    inner.session = Some(test_session());
    assert!(!inner.frontend_lost(100));
    assert_eq!((inner.owner, inner.placed, inner.browser_pid), (None, None, Some(200)));
    assert!(inner.session.is_some() && !inner.owns(10) && !inner.place(10, placed) && !inner.begin(10, placed));
    assert!(inner.begin(11, placed) && inner.session.is_some());
    assert!(!inner.place(10, None) && !inner.release(10));
    assert_eq!(inner.placed, placed);
    assert!(inner.owns(11));
}

#[test]
fn abrupt_frontend_loss_invalidates_only_the_exited_browser_session() {
    let mut inner = Inner::default();
    assert!(inner.begin(10, Some(main_bounds(768.0))));
    inner.browser_pid = Some(100);
    inner.session = Some(test_session());
    assert!(inner.frontend_lost(100));
    assert_eq!((inner.owner, inner.placed, inner.browser_pid), (None, None, None));
    assert!(inner.session.is_none() && !inner.owns(10));
    assert!(inner.begin(11, Some(main_bounds(768.0))) && inner.session.is_none());
    assert!(!inner.release(10) && !inner.place(10, None) && inner.owns(11));
}

#[test]
fn zoom_and_dpi_scale_the_entire_rectangle_without_a_fake_titlebar() {
    for scale in [0.8_f64, 1.0, 1.2, 1.25, 1.5, 2.0] {
        let main = PlacedBounds { x: 0.0, y: 0.0, width: (1280.0 * scale).round(), height: (768.0 * scale).round() };
        let placed = place_bounds(bounds(264.0, 0.0, 1016.0, 768.0), main).unwrap().unwrap();
        assert_eq!((placed.x, placed.y), ((264.0 * scale).round(), 0.0));
        assert!((placed.x + placed.width - main.width).abs() <= 1.0);
        assert_eq!(placed.y + placed.height, main.height);
    }
}

#[test]
fn actual_main_webview_offset_is_added_once_and_content_is_clipped() {
    let main = PlacedBounds { x: 12.0, y: 32.0, width: 1600.0, height: 960.0 };
    assert_eq!(place_bounds(bounds(264.0, 48.0, 1016.0, 720.0), main).unwrap(), Some(PlacedBounds { x: 342.0, y: 92.0, width: 1270.0, height: 900.0 }));
    assert_eq!(place_bounds(bounds(1200.0, 700.0, 300.0, 200.0), main).unwrap(), Some(PlacedBounds { x: 1512.0, y: 907.0, width: 100.0, height: 85.0 }));
    assert_eq!(place_bounds(bounds(1400.0, 0.0, 10.0, 10.0), main).unwrap(), None);
    let mut unmeasured = bounds(10.0, 20.0, 30.0, 40.0);
    unmeasured.viewport_height = 0.0;
    assert_eq!(place_bounds(unmeasured, main).unwrap(), None);
    assert_eq!(place_bounds(bounds(0.0, 0.0, 10.0, 10.0), main_bounds(0.0)).unwrap(), None);
    assert!(place_bounds(bounds(10.0, 20.0, 30.0, 40.0), main_bounds(f64::NAN)).is_err());
}

#[test]
fn only_the_current_owner_may_place_or_hide_the_webview() {
    let placed = |x: f64| Some(PlacedBounds { x, y: 0.0, width: 10.0, height: 10.0 });
    let mut inner = Inner::default();
    assert!(inner.begin(1, placed(1.0)) && inner.owns(1));
    assert!(inner.begin(2, placed(2.0)) && !inner.owns(1) && !inner.place(1, None) && !inner.release(1));
    assert_eq!(inner.placed, placed(2.0));
    assert!(inner.place(2, None) && inner.placed.is_none() && inner.owns(2));
    assert!(inner.release(2) && !inner.owns(2) && !inner.place(2, placed(3.0)));
    assert!(inner.begin(4, None) && !inner.begin(3, None) && inner.owns(4) && !inner.begin(4, None));
    assert!(inner.release(7) && !inner.owns(4) && !inner.begin(7, None));
    assert!(inner.begin(8, None));
    inner.session = Some(test_session());
    inner.clear();
    assert!(!inner.owns(8) && !inner.begin(8, None) && inner.session.is_none());
}

#[test]
fn entry_reload_stays_on_core_pages_and_returns_from_external_ones() {
    let core = "http://127.0.0.1:8317";
    for (changed, reload, origin, expected) in [
        (true, false, Some(core), EntryAction::Navigate),
        (false, false, Some("https://example.com"), EntryAction::Keep),
        (false, true, Some(core), EntryAction::Reload),
        (false, true, Some("https://example.com"), EntryAction::Navigate),
        (false, true, None, EntryAction::Navigate),
    ] {
        assert_eq!(entry_action(changed, reload, origin, core), expected);
    }
}

#[test]
fn child_webview_reuses_the_main_window_browser_args() {
    let win = |label: &str, args: Option<&str>| tauri::utils::config::WindowConfig {
        label: label.into(), additional_browser_args: args.map(str::to_string), ..Default::default()
    };
    assert_eq!(main_window_browser_args(&[win("other", Some("--other")), win("main", Some("--disable-features=x --flag"))]), Some("--disable-features=x --flag"));
    assert_eq!(main_window_browser_args(&[win("main", None)]), None);
    assert_eq!(main_window_browser_args(&[]), None);
}

#[test]
fn bounds_are_rounded_clamped_and_empty_means_hidden() {
    assert_eq!(place_bounds(bounds(10.4, 20.6, 300.5, 200.2), main_bounds(768.0)).unwrap(), Some(PlacedBounds { x: 10.0, y: 21.0, width: 301.0, height: 200.0 }));
    assert_eq!(place_bounds(bounds(-5.0, -0.4, 100.0, 50.0), main_bounds(768.0)).unwrap(), Some(PlacedBounds { x: 0.0, y: 0.0, width: 100.0, height: 50.0 }));
    for hidden in [bounds(0.0, 0.0, 0.0, 50.0), bounds(0.0, 0.0, 50.0, 0.0), bounds(0.0, 0.0, 0.4, 50.0), bounds(0.0, 0.0, -10.0, 50.0)] {
        assert_eq!(place_bounds(hidden, main_bounds(768.0)).unwrap(), None);
    }
    for inv in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        for b in [bounds(inv, 0.0, 10.0, 10.0), bounds(0.0, inv, 10.0, 10.0), bounds(0.0, 0.0, inv, 10.0), bounds(0.0, 0.0, 10.0, inv)] {
            assert!(place_bounds(b, main_bounds(768.0)).is_err());
        }
    }
}

#[test]
fn origins_match_location_origin_serialization() {
    for (url, expected) in [
        ("http://127.0.0.1:8317/v0/resource/a?x=1#y", "http://127.0.0.1:8317"),
        ("http://127.0.0.1:80/a", "http://127.0.0.1"),
        ("https://localhost:443/a", "https://localhost"),
        ("https://[::1]:8443/a", "https://[::1]:8443"),
        ("http://[::1]:80/a", "http://[::1]"),
    ] {
        assert_eq!(url_origin(url).unwrap(), expected);
    }
    for bad in ["file:///tmp/a", "javascript:alert(1)", "data:text/html,a", "nope"] {
        assert!(url_origin(bad).is_err());
    }
}

#[test]
fn page_script_writes_the_key_only_for_the_core_origin_and_escapes_it() {
    let script = plugin_page_script("http://127.0.0.1:8317", "secret", &labels());
    assert!(script.starts_with("(function(){var O=\"http://127.0.0.1:8317\",K=\"secret\","));
    assert!(script.find("location.origin === O").unwrap() < script.find("auth.state.managementKey = K").unwrap());
    assert!(script.contains("localStorage.setItem('cli-proxy-auth'") && script.contains("JSON.parse(localStorage.getItem('cli-proxy-auth'))"));

    let hostile = "a\"b\\c\nd</script><img src=x onerror=alert(1)>\u{2028}\u{2029}'";
    let script = plugin_page_script("http://127.0.0.1:8317", hostile, &labels());
    let prefix = &script[..script.find(PAGE_SCRIPT).unwrap()];
    assert!(!prefix.contains("</script>") && !prefix.contains('<') && !prefix.contains('\n') && !prefix.contains('\u{2028}') && !prefix.contains('\u{2029}'));
    assert_eq!(first_literal(&script, ",K="), hostile);
    let script = plugin_page_script("http://x\"+alert(1)+\"", "k", &labels());
    assert_eq!(first_literal(&script, "var O="), "http://x\"+alert(1)+\"");
}

#[test]
fn page_script_adds_corner_controls_only_to_top_level_http_pages() {
    let script = plugin_page_script("http://127.0.0.1:8317", "k", &labels());
    let mount = script.find("attachShadow({ mode: 'closed' })").unwrap();
    assert!(script.find("window.top !== window").unwrap() < mount && script.find("/^https?:$/.test(location.protocol)").unwrap() < mount);
    for needle in ["cpa-plugin-controls", "history.back()", "location.reload()", "window.open(location.href, '_blank')", "setPointerCapture", "var STORE = 'cpa-gui.plugin-controls'"] {
        assert!(script.contains(needle), "{needle}");
    }
    assert!(!script.contains("<style") && !script.contains("setAttribute('style'"));
    assert_eq!(script.matches("localStorage.setItem(").count(), 2);
    assert_eq!(script.matches("localStorage.setItem('cli-proxy-auth'").count(), 1);
    assert_eq!(script.matches("localStorage.setItem(STORE,").count(), 1);
    assert_eq!(script.matches("localStorage.removeItem(").count(), 1);
    assert_eq!(script.matches("localStorage.removeItem(STORE)").count(), 1);

    let hostile = Labels { back: "\"</script><b>\u{2028}".into(), reload: "'+alert(1)+'".into(), open_external: "a\\\nb".into(), grip: "\"</script>".into() };
    let script = plugin_page_script("http://127.0.0.1:8317", "k", &hostile);
    let prefix = &script[..script.find(PAGE_SCRIPT).unwrap()];
    assert!(!prefix.contains('<') && !prefix.contains('\n') && !prefix.contains('\u{2028}'));
    assert_eq!(first_literal(&script, ",L={back:"), hostile.back);
    assert_eq!(first_literal(&script, ",reload:"), hostile.reload);
    assert_eq!(first_literal(&script, ",open:"), hostile.open_external);
    assert_eq!(first_literal(&script, ",move:"), hostile.grip);
}
