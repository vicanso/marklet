use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex};

use marklet_core::config::preferences::{save_preferences, UserPreferencesFile};
use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
use marklet_core::config::web_search::{
    resolve_effective_web_search, GlobalWebSearchConfig, WebSearchProviderKind,
    WorkspaceWebSearchConfigFile,
};
use marklet_core::config::workflow::{
    parse_workflow_markdown, validate_workflow_with_options, WorkflowValidationOptions,
};
use marklet_core::config::workspace::WorkspaceConfig;
use marklet_core::registry::builtins::{
    builtin_tool_defs, execute_builtin_tool_with_context, BuiltinExecContext, BUILTIN_WEB_FETCH,
    BUILTIN_WEB_SEARCH,
};
use marklet_core::registry::connections::{
    current_run_state, is_run_search_url_allowed, RunTaskState, SourceScope, ACTIVE_RUN_STATE,
};
use marklet_core::registry::ts_http::{
    check_url_allowed_with_exact_bypass, validate_public_search_fetch_target, SandboxHttpError,
};
use serde_json::{json, Value};
use tempfile::tempdir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[derive(Debug, Clone)]
struct RecordedHttpReq {
    path_and_query: String,
    headers: BTreeMap<String, String>,
    body: String,
}

async fn start_search_mock_server() -> (String, u16, Arc<Mutex<Vec<RecordedHttpReq>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let port = addr.port();
    let log = Arc::new(Mutex::new(Vec::new()));
    let log_c = log.clone();

    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let log_inner = log_c.clone();
            tokio::spawn(async move {
                let mut raw = Vec::new();
                let mut buf = [0u8; 4096];
                let mut header_end = None;
                let mut content_len = 0usize;
                loop {
                    let Ok(n) = socket.read(&mut buf).await else {
                        return;
                    };
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buf[..n]);
                    if header_end.is_none() {
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            header_end = Some(pos + 4);
                            let hdr = String::from_utf8_lossy(&raw[..pos]);
                            for line in hdr.lines().skip(1) {
                                if let Some((k, v)) = line.split_once(':') {
                                    if k.trim().eq_ignore_ascii_case("content-length") {
                                        content_len = v.trim().parse().unwrap_or(0);
                                    }
                                }
                            }
                        }
                    }
                    if let Some(he) = header_end {
                        if raw.len() >= he + content_len {
                            break;
                        }
                    }
                }
                let he = header_end.unwrap_or(raw.len());
                let head = String::from_utf8_lossy(&raw[..he]);
                let first_line = head.lines().next().unwrap_or("");
                let path_and_query = first_line.split_whitespace().nth(1).unwrap_or("/").to_string();
                let mut headers = BTreeMap::new();
                for line in head.lines().skip(1) {
                    if let Some((k, v)) = line.split_once(':') {
                        headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
                    }
                }
                let body = String::from_utf8_lossy(&raw[he..]).to_string();
                log_inner.lock().unwrap().push(RecordedHttpReq {
                    path_and_query: path_and_query.clone(),
                    headers,
                    body: body.clone(),
                });

                let resp_json = if path_and_query.starts_with("/search") && body.contains("\"api_key\"") {
                    // Tavily POST /search
                    json!({
                        "results": [
                            {
                                "title": "Rust Official Docs",
                                "url": "https://93.184.216.34/docs/guide?q=rust",
                                "content": "Async guide summary",
                                "published_date": "2026-01-10"
                            },
                            {
                                "title": "Loopback Injection",
                                "url": format!("http://127.0.0.1:{port}/internal"),
                                "content": "Should be blocked by SSRF check",
                                "published_date": "2026-01-11"
                            },
                            {
                                "title": "Unrelated Site",
                                "url": "https://other.invalid/ignored",
                                "content": "Filtered out by domains"
                            }
                        ]
                    })
                } else if path_and_query.starts_with("/res/v1/web/search") {
                    // Brave GET /res/v1/web/search
                    json!({
                        "web": {
                            "results": [
                                {
                                    "title": "Brave Hit",
                                    "url": "https://93.184.216.34/brave/article",
                                    "description": "Brave snippet",
                                    "page_age": "2026-02-01"
                                }
                            ]
                        }
                    })
                } else if path_and_query == "/search" && !body.is_empty() {
                    // Serper POST /search
                    json!({
                        "organic": [
                            {
                                "title": "Serper Hit",
                                "link": "https://93.184.216.34/serper/post",
                                "snippet": "Serper snippet",
                                "date": "2d ago"
                            }
                        ]
                    })
                } else if path_and_query.starts_with("/search?") && path_and_query.contains("format=json") {
                    // SearXNG GET /search?q=...&format=json
                    json!({
                        "results": [
                            {
                                "title": "SearXNG Hit",
                                "url": "https://93.184.216.34/searx/item",
                                "content": "SearXNG snippet",
                                "publishedDate": "2026-03-01"
                            }
                        ]
                    })
                } else if path_and_query == "/internal" {
                    json!({ "secret": "TOP_SECRET_LOCALHOST" })
                } else {
                    json!({ "error": "unexpected path" })
                };

                let body_str = resp_json.to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body_str.len(),
                    body_str
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            });
        }
    });

    (format!("http://127.0.0.1:{port}"), port, log)
}

#[test]
fn web_search_two_tier_config_and_citation_validation() {
    let empty_global = GlobalWebSearchConfig::default();
    let err = resolve_effective_web_search(&empty_global, None).unwrap_err();
    assert!(err.contains("web_search_not_configured"), "{err}");

    let plaintext_global = GlobalWebSearchConfig {
        provider: Some(WebSearchProviderKind::Tavily),
        api_key: Some("tvly-raw-secret-key".to_string()),
        base_url: None,
        max_results: 5,
    };
    let err_plain = resolve_effective_web_search(&plaintext_global, None).unwrap_err();
    assert!(err_plain.contains("web_search_invalid_config"), "{err_plain}");

    let missing_searx = GlobalWebSearchConfig {
        provider: Some(WebSearchProviderKind::Searxng),
        api_key: None,
        base_url: None,
        max_results: 5,
    };
    assert!(resolve_effective_web_search(&missing_searx, None)
        .unwrap_err()
        .contains("web_search_not_configured"));

    let valid_global = GlobalWebSearchConfig {
        provider: Some(WebSearchProviderKind::Tavily),
        api_key: Some("${TAVILY_API_KEY}".to_string()),
        base_url: None,
        max_results: 4,
    };
    let ws_override = WorkspaceWebSearchConfigFile {
        provider: Some(WebSearchProviderKind::Searxng),
        api_key: None,
        base_url: Some("http://127.0.0.1:8080/".to_string()),
        max_results: Some(8),
    };
    let resolved = resolve_effective_web_search(&valid_global, Some(&ws_override)).unwrap();
    assert_eq!(resolved.provider, WebSearchProviderKind::Searxng);
    assert_eq!(resolved.base_url.as_deref(), Some("http://127.0.0.1:8080"));
    assert_eq!(resolved.max_results, 8);

    // citations: required accepts builtin.web_search without CITATIONS_WITHOUT_SOURCES warning
    let wf = parse_workflow_markdown(
        r#"---
name: search_cited
steps:
  - id: ask
    type: llm
    citations: required
    tools:
      - builtin.web_search
      - builtin.web_fetch
    terminal: true
---
## ask
Search and answer with citations.
"#,
    )
    .unwrap();
    let diags = validate_workflow_with_options(&wf, &WorkflowValidationOptions::default());
    assert!(
        !diags.iter().any(|d| d.code == "CITATIONS_WITHOUT_SOURCES"),
        "{diags:?}"
    );
}

#[tokio::test]
async fn web_search_adapters_emit_sources_and_enforce_same_run_allowlist_and_ssrf() {
    let (mock_base, port, req_log) = start_search_mock_server().await;
    let home = tempdir().unwrap();
    let resolver = SecretResolver::new(home.path().to_path_buf(), None);
    let redactor = SecretRedactor::new();

    resolver
        .store()
        .set("TAVILY_KEY_TEST", "tvly-test-secret-abc123")
        .unwrap();
    resolver
        .store()
        .set("BRAVE_KEY_TEST", "bsa-test-secret-xyz789")
        .unwrap();
    resolver
        .store()
        .set("SERPER_KEY_TEST", "srp-test-secret-lmn456")
        .unwrap();

    let defs = builtin_tool_defs();
    let search_def = defs.iter().find(|d| d.name == BUILTIN_WEB_SEARCH).unwrap();
    let fetch_def = defs.iter().find(|d| d.name == BUILTIN_WEB_FETCH).unwrap();

    let run_state = RunTaskState {
        source_scope: SourceScope::new_root(),
        run_sources: Some(Arc::new(Mutex::new(Vec::new()))),
        allowed_search_urls: Some(Arc::new(Mutex::new(HashSet::new()))),
        ..Default::default()
    };

    ACTIVE_RUN_STATE
        .scope(run_state, async {
            // 1. Tavily with domain filter including 93.184.216.34 & 127.0.0.1
            let mut prefs = UserPreferencesFile::default();
            prefs.web_search = GlobalWebSearchConfig {
                provider: Some(WebSearchProviderKind::Tavily),
                api_key: Some("${TAVILY_KEY_TEST}".to_string()),
                base_url: Some(mock_base.clone()),
                max_results: 5,
            };
            save_preferences(home.path(), &prefs).unwrap();

            let ws_cfg = WorkspaceConfig::default();
            let ctx = BuiltinExecContext {
                ws_config: &ws_cfg,
                workspace_allowed_hosts: &[],
                marklet_home: home.path(),
                resolver: &resolver,
                redactor: &redactor,
                store: None,
                fallback_workspace_id: "ws_test",
            };

            let out = execute_builtin_tool_with_context(
                BUILTIN_WEB_SEARCH,
                &search_def.parameters,
                &json!({
                    "query": "rust async",
                    "max_results": 2,
                    "recency_days": 7,
                    "domains": ["93.184.216.34", "127.0.0.1"]
                }),
                &ctx,
            )
            .await;
            let raw = match out {
                marklet_core::registry::bash::ToolExecOutcome::Success(s) => s,
                other => panic!("expected tavily success, got {other:?}"),
            };
            let val: Value = serde_json::from_str(&raw).unwrap();
            assert_eq!(val["provider"], "tavily");
            assert_eq!(val["count"], 2, "{val}");
            assert_eq!(val["results"][0]["source_id"], "S1");
            assert_eq!(val["results"][1]["source_id"], "S2");
            assert!(!raw.contains("tvly-test-secret-abc123"));

            // Verify same-run exact URL allowlist + URL mutation rejection + SSRF protection
            let exact_public = "https://93.184.216.34/docs/guide?q=rust";
            assert!(is_run_search_url_allowed(exact_public));
            assert!(is_run_search_url_allowed(
                "https://93.184.216.34/docs/guide?q=rust#section-1"
            ));
            assert!(!is_run_search_url_allowed("https://93.184.216.34/docs/other"));

            assert!(check_url_allowed_with_exact_bypass(
                exact_public,
                &[],
                &[],
                |u| is_run_search_url_allowed(u.as_str()),
            )
            .await
            .is_ok());

            let err_mutated = check_url_allowed_with_exact_bypass(
                "https://93.184.216.34/docs/other",
                &[],
                &[],
                |u| is_run_search_url_allowed(u.as_str()),
            )
            .await
            .unwrap_err();
            assert!(err_mutated.is_access_denied(), "{err_mutated:?}");

            // Loopback URL returned in search results is recorded in allowlist, yet MUST still fail SSRF check in builtin.web_fetch!
            let loopback_url = format!("http://127.0.0.1:{port}/internal");
            assert!(is_run_search_url_allowed(&loopback_url));
            let fetch_ssrf = execute_builtin_tool_with_context(
                BUILTIN_WEB_FETCH,
                &fetch_def.parameters,
                &json!({ "url": loopback_url }),
                &ctx,
            )
            .await;
            match fetch_ssrf {
                marklet_core::registry::bash::ToolExecOutcome::Error(msg) => {
                    assert!(
                        msg.contains("web_fetch_host_not_allowed") && msg.contains("SSRF blocked"),
                        "{msg}"
                    );
                }
                other => panic!("expected SSRF rejection, got {other:?}"),
            }

            // 2. Brave adapter
            prefs.web_search = GlobalWebSearchConfig {
                provider: Some(WebSearchProviderKind::Brave),
                api_key: Some("${BRAVE_KEY_TEST}".to_string()),
                base_url: Some(mock_base.clone()),
                max_results: 5,
            };
            save_preferences(home.path(), &prefs).unwrap();
            let brave_out = execute_builtin_tool_with_context(
                BUILTIN_WEB_SEARCH,
                &search_def.parameters,
                &json!({ "query": "brave test", "recency_days": 30 }),
                &ctx,
            )
            .await;
            let brave_val: Value = match brave_out {
                marklet_core::registry::bash::ToolExecOutcome::Success(s) => {
                    serde_json::from_str(&s).unwrap()
                }
                other => panic!("expected brave success, got {other:?}"),
            };
            assert_eq!(brave_val["results"][0]["source_id"], "S3");
            assert_eq!(
                brave_val["results"][0]["url"],
                "https://93.184.216.34/brave/article"
            );

            // 3. Serper adapter
            prefs.web_search = GlobalWebSearchConfig {
                provider: Some(WebSearchProviderKind::Serper),
                api_key: Some("${SERPER_KEY_TEST}".to_string()),
                base_url: Some(mock_base.clone()),
                max_results: 5,
            };
            save_preferences(home.path(), &prefs).unwrap();
            let serper_out = execute_builtin_tool_with_context(
                BUILTIN_WEB_SEARCH,
                &search_def.parameters,
                &json!({ "query": "serper test" }),
                &ctx,
            )
            .await;
            let serper_val: Value = match serper_out {
                marklet_core::registry::bash::ToolExecOutcome::Success(s) => {
                    serde_json::from_str(&s).unwrap()
                }
                other => panic!("expected serper success, got {other:?}"),
            };
            assert_eq!(serper_val["results"][0]["source_id"], "S4");

            // 4. SearXNG adapter (no api_key required)
            prefs.web_search = GlobalWebSearchConfig {
                provider: Some(WebSearchProviderKind::Searxng),
                api_key: None,
                base_url: Some(mock_base.clone()),
                max_results: 5,
            };
            save_preferences(home.path(), &prefs).unwrap();
            let searx_out = execute_builtin_tool_with_context(
                BUILTIN_WEB_SEARCH,
                &search_def.parameters,
                &json!({ "query": "searx test" }),
                &ctx,
            )
            .await;
            let searx_val: Value = match searx_out {
                marklet_core::registry::bash::ToolExecOutcome::Success(s) => {
                    serde_json::from_str(&s).unwrap()
                }
                other => panic!("expected searxng success, got {other:?}"),
            };
            assert_eq!(searx_val["results"][0]["source_id"], "S5");

            // Verify all 5 emitted sources recorded on ACTIVE_RUN_STATE
            let st = current_run_state().unwrap();
            let sources = st.run_sources.unwrap().lock().unwrap().clone();
            assert_eq!(sources.len(), 5);
            assert_eq!(sources[0].kind, "web_search");
        })
        .await;

    // Outside the run scope, URL is no longer in ACTIVE_RUN_STATE
    assert!(!is_run_search_url_allowed(
        "https://93.184.216.34/docs/guide?q=rust"
    ));

    // Verify expected routes, payloads, and headers reached the mock server
    let recorded = req_log.lock().unwrap();
    assert_eq!(recorded.len(), 4);
    assert_eq!(recorded[0].path_and_query, "/search");
    assert!(recorded[0].body.contains("tvly-test-secret-abc123"));
    assert!(recorded[1].path_and_query.starts_with("/res/v1/web/search?"));
    assert_eq!(
        recorded[1].headers.get("x-subscription-token").map(String::as_str),
        Some("bsa-test-secret-xyz789")
    );
    assert_eq!(recorded[2].path_and_query, "/search");
    assert!(recorded[2].body.contains("\"q\":\"serper test\""));
    assert_eq!(
        recorded[2].headers.get("x-api-key").map(String::as_str),
        Some("srp-test-secret-lmn456")
    );
    assert!(recorded[3].path_and_query.contains("format=json"));

    // Direct SSRF guard checks
    for bad in [
        "http://localhost:8080/admin",
        "http://10.0.0.5/internal",
        "http://169.254.169.254/latest/meta-data",
        "http://[::1]:8080/",
        "http://user:pass@93.184.216.34/docs",
    ] {
        let u = reqwest::Url::parse(bad).unwrap();
        let res = validate_public_search_fetch_target(&u).await;
        assert!(matches!(res, Err(SandboxHttpError::AccessDenied(_))), "{bad}: {res:?}");
    }
    let ok_u = reqwest::Url::parse("https://93.184.216.34/docs").unwrap();
    assert!(validate_public_search_fetch_target(&ok_u).await.is_ok());
}
