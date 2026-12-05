use super::*;

#[test]
fn abrupt_frontend_loss_releases_ownership_but_keeps_healthy_session() {
    let mut inner = Inner::default();
    let placed = Some(main_bounds(768.0));
    assert!(inner.begin(10, placed));
    inner.browser_pid = Some(200);
    inner.session = Some(Session {
        origin: "http://127.0.0.1:8317".to_string(),
        key: "k".to_string(),
        labels: labels(),
        url: "http://127.0.0.1:8317/a".to_string(),
    });
    assert!(!inner.frontend_lost(100));
    assert_eq!(inner.owner, None);
    assert_eq!(inner.placed, None);
    assert_eq!(inner.browser_pid, Some(200));
    assert!(inner.session.is_some());
    assert!(!inner.owns(10));
    assert!(!inner.place(10, placed));
    assert!(!inner.begin(10, placed));
    assert!(inner.begin(11, placed));
    assert!(
        inner.session.is_some(),
        "next show may reuse the healthy session"
    );
    assert!(!inner.place(10, None));
    assert!(!inner.release(10));
    assert_eq!(inner.placed, placed);
    assert!(inner.owns(11));
}

#[test]
fn abrupt_frontend_loss_invalidates_only_the_exited_browser_session() {
    let mut inner = Inner::default();
    assert!(inner.begin(10, Some(main_bounds(768.0))));
    inner.browser_pid = Some(100);
    inner.session = Some(Session {
        origin: "http://127.0.0.1:8317".to_string(),
        key: "k".to_string(),
        labels: labels(),
        url: "http://127.0.0.1:8317/a".to_string(),
    });
    assert!(inner.frontend_lost(100));
    assert_eq!(inner.owner, None);
    assert_eq!(inner.placed, None);
    assert_eq!(inner.browser_pid, None);
    assert!(inner.session.is_none());
    assert!(!inner.owns(10), "pending old show cannot finish");
    assert!(inner.begin(11, Some(main_bounds(768.0))));
    assert!(inner.session.is_none(), "next show must build a controller");
    assert!(!inner.release(10));
    assert!(!inner.place(10, None));
    assert!(inner.owns(11));
}

fn bounds(x: f64, y: f64, width: f64, height: f64) -> Bounds {
    Bounds {
        x,
        y,
        width,
        height,
        viewport_height: 768.0,
    }
}

fn main_bounds(height: f64) -> PlacedBounds {
    PlacedBounds {
        x: 0.0,
        y: 0.0,
        width: 1280.0,
        height,
    }
}

#[test]
fn zoom_and_dpi_scale_the_entire_rectangle_without_a_fake_titlebar() {
    for scale in [0.8_f64, 1.0, 1.2, 1.25, 1.5, 2.0] {
        let main = PlacedBounds {
            x: 0.0,
            y: 0.0,
            width: (1280.0 * scale).round(),
            height: (768.0 * scale).round(),
        };
        let placed = place_bounds(bounds(264.0, 0.0, 1016.0, 768.0), main)
            .unwrap()
            .unwrap();
        assert_eq!(placed.x, (264.0 * scale).round());
        assert_eq!(placed.y, 0.0, "zoom must not create top whitespace");
        // Integer viewport/physical dimensions can differ by one rounded pixel.
        assert!((placed.x + placed.width - main.width).abs() <= 1.0);
        assert_eq!(placed.y + placed.height, main.height);
    }
}

#[test]
fn actual_main_webview_offset_is_added_once_and_content_is_clipped() {
    let main = PlacedBounds {
        x: 12.0,
        y: 32.0,
        width: 1600.0,
        height: 960.0,
    };
    assert_eq!(
        place_bounds(bounds(264.0, 48.0, 1016.0, 720.0), main).unwrap(),
        Some(PlacedBounds {
            x: 342.0,
            y: 92.0,
            width: 1270.0,
            height: 900.0
        })
    );
    assert_eq!(
        place_bounds(bounds(1200.0, 700.0, 300.0, 200.0), main).unwrap(),
        Some(PlacedBounds {
            x: 1512.0,
            y: 907.0,
            width: 100.0,
            height: 85.0
        })
    );
    assert_eq!(
        place_bounds(bounds(1400.0, 0.0, 10.0, 10.0), main).unwrap(),
        None
    );
    let mut unmeasured = bounds(10.0, 20.0, 30.0, 40.0);
    unmeasured.viewport_height = 0.0;
    assert_eq!(place_bounds(unmeasured, main).unwrap(), None);
    assert_eq!(
        place_bounds(bounds(0.0, 0.0, 10.0, 10.0), main_bounds(0.0)).unwrap(),
        None
    );
    assert!(place_bounds(bounds(10.0, 20.0, 30.0, 40.0), main_bounds(f64::NAN)).is_err());
}

#[test]
fn only_the_current_owner_may_place_or_hide_the_webview() {
    let placed = |x: f64| {
        Some(PlacedBounds {
            x,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        })
    };
    let mut inner = Inner::default();
    assert!(inner.begin(1, placed(1.0)));
    assert!(inner.owns(1));
    assert!(inner.begin(2, placed(2.0)));
    assert!(!inner.owns(1), "a superseded show must not act");
    assert!(
        !inner.place(1, None),
        "bounds from the old page are ignored"
    );
    assert!(!inner.release(1), "hide from the old page is ignored");
    assert_eq!(inner.placed, placed(2.0));
    assert!(inner.place(2, None), "a pending show takes later bounds");
    assert_eq!(inner.placed, None);
    assert!(inner.owns(2));
    assert!(inner.release(2));
    assert!(!inner.owns(2), "late bounds after hide must not re-show");
    assert!(!inner.place(2, placed(3.0)));
    assert!(inner.begin(4, None));
    assert!(
        !inner.begin(3, None),
        "an older show that starts late cannot take over"
    );
    assert!(inner.owns(4));
    assert!(!inner.begin(4, None));
    assert!(
        inner.release(7),
        "a hide that overtakes its show hides the view"
    );
    assert!(!inner.owns(4));
    assert!(!inner.begin(7, None), "the overtaken show is cancelled");
    assert!(inner.begin(8, None));
    inner.session = Some(Session {
        origin: "http://127.0.0.1:8317".to_string(),
        key: "k".to_string(),
        labels: labels(),
        url: "http://127.0.0.1:8317/a".to_string(),
    });
    inner.clear();
    assert!(!inner.owns(8));
    assert!(!inner.begin(8, None), "tokens stay monotonic after close");
    assert!(inner.session.is_none());
}

#[test]
fn entry_reload_stays_on_core_pages_and_returns_from_external_ones() {
    let core = "http://127.0.0.1:8317";
    assert_eq!(
        entry_action(true, false, Some(core), core),
        EntryAction::Navigate
    );
    assert_eq!(
        entry_action(false, false, Some("https://example.com"), core),
        EntryAction::Keep
    );
    assert_eq!(
        entry_action(false, true, Some(core), core),
        EntryAction::Reload
    );
    assert_eq!(
        entry_action(false, true, Some("https://example.com"), core),
        EntryAction::Navigate
    );
    assert_eq!(entry_action(false, true, None, core), EntryAction::Navigate);
}

#[test]
fn child_webview_reuses_the_main_window_browser_args() {
    let window = |label: &str, args: Option<&str>| tauri::utils::config::WindowConfig {
        label: label.to_string(),
        additional_browser_args: args.map(str::to_string),
        ..Default::default()
    };
    let windows = [
        window("other", Some("--other")),
        window("main", Some("--disable-features=x --flag")),
    ];
    assert_eq!(
        main_window_browser_args(&windows),
        Some("--disable-features=x --flag")
    );
    assert_eq!(main_window_browser_args(&[window("main", None)]), None);
    assert_eq!(main_window_browser_args(&[]), None);
}

#[test]
fn bounds_are_rounded_clamped_and_empty_means_hidden() {
    assert_eq!(
        place_bounds(bounds(10.4, 20.6, 300.5, 200.2), main_bounds(768.0)).unwrap(),
        Some(PlacedBounds {
            x: 10.0,
            y: 21.0,
            width: 301.0,
            height: 200.0
        })
    );
    assert_eq!(
        place_bounds(bounds(-5.0, -0.4, 100.0, 50.0), main_bounds(768.0)).unwrap(),
        Some(PlacedBounds {
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 50.0
        })
    );
    for hidden in [
        bounds(0.0, 0.0, 0.0, 50.0),
        bounds(0.0, 0.0, 50.0, 0.0),
        bounds(0.0, 0.0, 0.4, 50.0),
        bounds(0.0, 0.0, -10.0, 50.0),
    ] {
        assert_eq!(place_bounds(hidden, main_bounds(768.0)).unwrap(), None);
    }
    for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(place_bounds(bounds(invalid, 0.0, 10.0, 10.0), main_bounds(768.0)).is_err());
        assert!(place_bounds(bounds(0.0, invalid, 10.0, 10.0), main_bounds(768.0)).is_err());
        assert!(place_bounds(bounds(0.0, 0.0, invalid, 10.0), main_bounds(768.0)).is_err());
        assert!(place_bounds(bounds(0.0, 0.0, 10.0, invalid), main_bounds(768.0)).is_err());
    }
}

#[test]
fn origins_match_location_origin_serialization() {
    for (url, expected) in [
        (
            "http://127.0.0.1:8317/v0/resource/a?x=1#y",
            "http://127.0.0.1:8317",
        ),
        ("http://127.0.0.1:80/a", "http://127.0.0.1"),
        ("https://localhost:443/a", "https://localhost"),
        ("https://[::1]:8443/a", "https://[::1]:8443"),
        ("http://[::1]:80/a", "http://[::1]"),
    ] {
        assert_eq!(url_origin(url).unwrap(), expected);
    }
    for url in [
        "file:///tmp/a",
        "javascript:alert(1)",
        "data:text/html,a",
        "nope",
    ] {
        assert!(url_origin(url).is_err());
    }
}

fn labels() -> Labels {
    Labels {
        back: "Back".to_string(),
        reload: "Reload".to_string(),
        open_external: "Open in browser".to_string(),
        grip: "Move".to_string(),
    }
}

fn first_literal(script: &str, marker: &str) -> String {
    let rest = script.split(marker).nth(1).unwrap();
    serde_json::Deserializer::from_str(rest)
        .into_iter::<String>()
        .next()
        .unwrap()
        .unwrap()
}

#[test]
fn page_script_writes_the_key_only_for_the_core_origin_and_escapes_it() {
    let script = plugin_page_script("http://127.0.0.1:8317", "secret", &labels());
    assert!(script.starts_with("(function(){var O=\"http://127.0.0.1:8317\",K=\"secret\","));
    let origin_check = script.find("location.origin === O").unwrap();
    let key_write = script.find("auth.state.managementKey = K").unwrap();
    assert!(origin_check < key_write);
    assert!(script.contains("localStorage.setItem('cli-proxy-auth'"));
    assert!(script.contains("JSON.parse(localStorage.getItem('cli-proxy-auth'))"));

    let hostile = "a\"b\\c\nd</script><img src=x onerror=alert(1)>\u{2028}\u{2029}'";
    let script = plugin_page_script("http://127.0.0.1:8317", hostile, &labels());
    let prefix = &script[..script.find(PAGE_SCRIPT).unwrap()];
    assert!(!prefix.contains("</script>"));
    assert!(!prefix.contains('<'));
    assert!(!prefix.contains('\n'));
    assert!(!prefix.contains('\u{2028}'));
    assert!(!prefix.contains('\u{2029}'));
    assert_eq!(first_literal(&script, ",K="), hostile);

    let script = plugin_page_script("http://x\"+alert(1)+\"", "k", &labels());
    assert_eq!(first_literal(&script, "var O="), "http://x\"+alert(1)+\"");
}

#[test]
fn page_script_adds_corner_controls_only_to_top_level_http_pages() {
    let script = plugin_page_script("http://127.0.0.1:8317", "k", &labels());
    let top_frame = script.find("window.top !== window").unwrap();
    let protocol = script.find("/^https?:$/.test(location.protocol)").unwrap();
    let mount = script.find("attachShadow({ mode: 'closed' })").unwrap();
    assert!(top_frame < mount && protocol < mount);
    assert!(script.contains("cpa-plugin-controls"));
    assert!(script.contains("history.back()"));
    assert!(script.contains("location.reload()"));
    assert!(script.contains("window.open(location.href, '_blank')"));
    assert!(!script.contains("<style"));
    assert!(!script.contains("setAttribute('style'"));
    assert!(script.contains("setPointerCapture"));
    assert!(script.contains("var STORE = 'cpa-gui.plugin-controls'"));
    assert_eq!(script.matches("localStorage.setItem(").count(), 2);
    assert_eq!(
        script
            .matches("localStorage.setItem('cli-proxy-auth'")
            .count(),
        1
    );
    assert_eq!(script.matches("localStorage.setItem(STORE,").count(), 1);
    assert_eq!(script.matches("localStorage.removeItem(").count(), 1);
    assert_eq!(script.matches("localStorage.removeItem(STORE)").count(), 1);

    let hostile = Labels {
        back: "\"</script><b>\u{2028}".to_string(),
        reload: "'+alert(1)+'".to_string(),
        open_external: "a\\\nb".to_string(),
        grip: "\"</script>".to_string(),
    };
    let script = plugin_page_script("http://127.0.0.1:8317", "k", &hostile);
    let prefix = &script[..script.find(PAGE_SCRIPT).unwrap()];
    assert!(!prefix.contains('<') && !prefix.contains('\n') && !prefix.contains('\u{2028}'));
    assert_eq!(first_literal(&script, ",L={back:"), hostile.back);
    assert_eq!(first_literal(&script, ",reload:"), hostile.reload);
    assert_eq!(first_literal(&script, ",open:"), hostile.open_external);
    assert_eq!(first_literal(&script, ",move:"), hostile.grip);
}
