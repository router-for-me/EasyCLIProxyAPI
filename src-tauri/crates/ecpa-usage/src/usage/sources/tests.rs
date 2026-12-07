use super::*;
use serde_json::json;

fn rec(id: &str, auth: &str, source: &str, kind: &str, provider: &str) -> UsageRecord {
    let mut r = super::super::tests::sample_record(id, "2026-10-13T00:00:00Z", "model");
    r.auth_index = auth.into();
    r.source = source.into();
    r.auth_type = kind.into();
    r.provider = provider.into();
    r
}

fn mem_db() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    initialize_usage_schema(&db).unwrap();
    db
}

#[test]
fn late_remarks_resolve_shared_keys_by_record() {
    let key = json!({"api-key":"shared-test-key", "auth_index":"first"});
    let group = |url: &str| json!({"name":"Codex", "base-url":url, "keys":[key.clone()]});
    let mut config = GuiConfigFile::default();
    assert_eq!(local_api_remark(&config, "codex", &group("https://first.example/v1"), &key), None);
    let push_str = |buf: &mut Vec<u8>, s: &str| { buf.extend_from_slice(&(s.len() as u64).to_be_bytes()); buf.extend_from_slice(s.as_bytes()); };
    for (url, remark) in [("https://first.example/v1", "My relay"), ("https://second.example/v1", "sss")] {
        let locator = api_remark_locator(&json!({"base-url":url,"api-key":"shared-test-key"}));
        let hash = crate::api_access_key_hash("shared-test-key").unwrap();
        let mut bytes = Vec::new();
        for c in ["codex-api-key", "", url] { push_str(&mut bytes, c); }
        bytes.extend_from_slice(&1u64.to_be_bytes());
        for c in [hash.as_str(), locator.config_identity.as_str()] { push_str(&mut bytes, c); }
        config.api_access_remarks.push(crate::GuiApiAccessRemark {
            provider_section: "codex-api-key".into(), api_key_hash: hash, record_hash: crate::sha256_bytes(&bytes), remark: remark.into(),
        });
    }
    assert_eq!(config.api_access_remark_for_source("codex", "shared-test-key"), None);
    assert_eq!(local_api_remark(&config, "codex", &group("https://first.example/v1"), &key).as_deref(), Some("My relay"));
    assert_eq!(local_api_remark(&config, "codex", &group("https://second.example/v1"), &key).as_deref(), Some("sss"));
}

#[test]
fn sources_follow_current_metadata_and_label_priorities() {
    let oauth = credentials(&json!({"files":[
        {"auth_index":"current", "email":"account@example.com", "name":"account.json", "note":"not an alias"},
        {"auth_index":"current", "email":"account@example.com"}
    ]})).unwrap();
    let api = providers(&json!({"codex":[{"name":"Codex", "prefix":"work", "base-url":"https://api.example.com/v1", "keys":[{"auth_index":"api", "api-key":"test-secret"}]}]})).unwrap();
    assert_eq!((oauth.len(), oauth["current"].label.as_str(), api["api"].label.as_str()), (1, "account@example.com", "https://api.example.com/v1"));
    let db = Connection::open_in_memory().unwrap();
    let sources = resolve(&db, Snapshot { scope: "test".into(), oauth: Some(oauth), providers: Some(api) }).unwrap();
    assert_eq!(resolve(&db, Snapshot { scope: "test".into(), oauth: None, providers: None }).unwrap().len(), 2);
    assert_eq!(resolve(&db, Snapshot { scope: "test".into(), oauth: Some(HashMap::new()), providers: None }).unwrap().len(), 1);
    let mut analysis = UsageAnalysis {
        upstreams: ["current", "old-1", "old-2", "api"].into_iter().map(|id| UsageUpstream {
            category: UsageCategory { key: format!("auth:{id}"), label: "same historical email".into(), requests: 1, failures: 0, tokens: 1 },
            provider: "".into(), is_default: false,
        }).collect(),
        ..Default::default()
    };
    apply_analysis(&mut analysis, &sources);
    assert_eq!(analysis.upstreams.len(), 2);
    assert_eq!((analysis.upstreams[0].category.label.as_str(), analysis.upstreams[1].category.label.as_str()), ("account@example.com", "https://api.example.com/v1"));

    let prio = credentials(&json!({"files":[
        {"auth_index":"a", "note":"Work", "name":"file.json", "email":"a@example.com"},
        {"auth_index":"b", "note":"  ", "name":"account.json", "email":"same@example.com", "provider":"codex"},
        {"auth_index":"c", "email":"same@example.com", "provider":"devin"},
        {"auth_index":"d", "email":"same@example.com", "provider":"codex"}
    ]})).unwrap();
    for (k, exp) in [("a", "Work"), ("b", "account.json"), ("c", "same@example.com"), ("d", "same@example.com")] {
        assert_eq!(prio[k].label, exp);
    }
    let grp = json!({"name":"ignored", "prefix":"ignored", "note":"API note", "base-url":"https://api.example.com/v1"});
    for (g, k, exp) in [
        (grp.clone(), Value::Null, "API note"),
        (grp, json!({"note":"Key note"}), "Key note"),
        (json!({"name":"ignored", "prefix":"ignored", "base-url":"https://api.example.com/v1"}), Value::Null, "https://api.example.com/v1"),
        (json!({"base-url":"https://user:password@example.com:8317/v1?key=secret"}), Value::Null, "https://example.com:8317/v1"),
    ] {
        assert_eq!(provider_label("codex", &g, &k), exp);
    }
}

#[tokio::test]
async fn fetches_both_v8_metadata_endpoints_and_filters_deleted_identities() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let config = GuiConfigFile { host: "127.0.0.1".into(), port: listener.local_addr().unwrap().port(), management_secret_key: "test-management-key".into(), ..Default::default() };
    let server = tokio::spawn(async move {
        for _ in 0..2 {
            let (mut s, _) = listener.accept().await.unwrap();
            let (mut req, mut buf) = (Vec::new(), [0; 1024]);
            while !req.windows(4).any(|p| p == b"\r\n\r\n") {
                let n = s.read(&mut buf).await.unwrap();
                assert!(n > 0);
                req.extend_from_slice(&buf[..n]);
            }
            let body = if req.starts_with(b"GET /v8/management/credentials HTTP/1.1") {
                r#"{"files":[{"auth_index":"active","email":"account@example.com","note":"Account note"},{"auth_index":"unused","email":"unused@example.com"}]}"#
            } else {
                assert!(req.starts_with(b"GET /v8/management/config/api-keys HTTP/1.1"));
                r#"{"codex":[{"name":"Codex","prefix":"Team","base-url":"https://api.example.com/v1","keys":[{"auth_index":"api","api-key":"sk-provider-secret"}]}]}"#
            };
            s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
        }
    });
    let snapshot = fetch(&config).await;
    server.await.unwrap();
    let mut db = mem_db();
    let registry = resolve(&db, snapshot).unwrap();
    let records = [
        rec("one", "active", "outdated@example.com", "oauth", "codex"),
        rec("two", "deleted", "account@example.com", "oauth", "codex"),
        rec("three", "api", "sk-provider-secret", "apikey", "codex"),
        rec("four", "old-api", "sk-old-secret", "apikey", "codex"),
    ];
    insert_usage_records(&mut db, &records).unwrap();
    let (q, empty) = (UsageQuery::default(), HashMap::new());
    let mut analysis = load_usage_analysis_with_notes(&db, &q, &config, &empty).unwrap();
    apply_analysis(&mut analysis, &registry);
    assert_eq!(analysis.upstreams.len(), 2);
    let mut page = load_usage_events_with_notes(&db, &q, &config, &empty).unwrap();
    apply_events(&mut page, &registry, &config);
    assert_eq!(page.total, 4);
    for (auth, exp) in [("active", "Account note"), ("api", "https://api.example.com/v1"), ("old-api", "codex")] {
        assert_eq!(page.items.iter().find(|r| r.auth_index == auth).unwrap().source_display, exp);
    }
    for opt in analysis.upstreams {
        let mut filtered = load_usage_events_with_notes(&db, &UsageQuery { upstream: Some(opt.category.key), ..Default::default() }, &config, &empty).unwrap();
        apply_events(&mut filtered, &registry, &config);
        assert_eq!((filtered.total, filtered.items[0].source_display.as_str()), (1, opt.category.label.as_str()));
    }
    let payload: String = db.query_row("SELECT group_concat(payload) FROM usage_source_snapshots", [], |r| r.get(0)).unwrap();
    assert!(!payload.contains("sk-provider-secret"));
}

#[test]
fn identical_display_sources_merge_and_filter_every_member() {
    let (mut db, config, empty) = (mem_db(), GuiConfigFile::default(), HashMap::new());
    let specs = [("a", "http://example.com/v1", "codex"), ("b", "http://example.com/v1", "xai"), ("c", "Other", "codex")];
    let records: Vec<_> = specs.iter().map(|&(id, _, p)| rec(id, id, "source", "oauth", p)).collect();
    let registry: HashMap<_, _> = specs.iter().map(|&(id, l, p)| (id.into(), Source { label: l.into(), provider: p.into() })).collect();
    insert_usage_records(&mut db, &records).unwrap();
    let mut analysis = load_usage_analysis_with_notes(&db, &UsageQuery::default(), &config, &empty).unwrap();
    apply_analysis(&mut analysis, &registry);
    assert_eq!(analysis.upstreams.len(), 2);
    let group = analysis.upstreams.iter().find(|e| e.category.label == "http://example.com/v1").unwrap();
    assert_eq!(group.category.requests, 2);
    let q = UsageQuery { upstream: Some(group.category.key.clone()), ..Default::default() };
    let page = load_usage_events_with_notes(&db, &q, &config, &empty).unwrap();
    assert_eq!(page.total, 2);
    assert!(page.items.iter().all(|i| i.auth_index == "a" || i.auth_index == "b"));
    assert_eq!(load_usage_overview(&db, &q).unwrap().total_requests, 2);
    let mut filtered = load_usage_analysis_with_notes(&db, &q, &config, &empty).unwrap();
    apply_analysis(&mut filtered, &registry);
    assert_eq!((filtered.upstreams.len(), filtered.upstreams[0].category.requests), (1, 2));
    let invalid = UsageQuery { upstream: Some("group:not-json".into()), ..Default::default() };
    assert_eq!(load_usage_events_with_notes(&db, &invalid, &config, &empty).unwrap().total, 0);
}
