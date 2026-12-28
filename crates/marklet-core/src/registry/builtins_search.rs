use std::time::Duration;

use serde_json::{json, Value};

use crate::config::preferences::load_preferences_with_status;
use crate::config::web_search::{resolve_effective_web_search, WebSearchProviderKind};
use crate::registry::bash::ToolExecOutcome;
use crate::registry::builtins::BuiltinExecContext;
use crate::registry::connections::SourceRecord;
use crate::registry::ts_http::shared_http_client;

pub const BUILTIN_WEB_SEARCH: &str = "builtin.web_search";
const WEB_SEARCH_TIMEOUT_MS: u64 = 20_000;

#[derive(Debug, Clone)]
struct RawSearchResult {
    title: String,
    url: String,
    snippet: String,
    published_at: Option<String>,
}

fn normalize_domain_filter(raw: &str) -> Option<String> {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return None;
    }
    let without_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or(&trimmed);
    let host_only = without_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .trim_start_matches('.');
    let without_port = host_only.split(':').next().unwrap_or("");
    (!without_port.is_empty()).then(|| without_port.to_string())
}

fn matches_domain_filters(url_str: &str, domains: &[String]) -> bool {
    if domains.is_empty() {
        return true;
    }
    let Ok(parsed) = reqwest::Url::parse(url_str) else {
        return false;
    };
    let Some(host) = parsed.host_str().map(|h| h.to_ascii_lowercase()) else {
        return false;
    };
    domains
        .iter()
        .any(|d| host == *d || host.ends_with(&format!(".{d}")))
}

fn build_query_with_domains(query: &str, domains: &[String]) -> String {
    if domains.is_empty() {
        return query.to_string();
    }
    let site_terms: Vec<String> = domains.iter().map(|d| format!("site:{d}")).collect();
    if site_terms.len() == 1 {
        format!("{query} {}", site_terms[0])
    } else {
        format!("{query} ({})", site_terms.join(" OR "))
    }
}

fn brave_freshness(days: u64) -> &'static str {
    if days <= 1 {
        "pd"
    } else if days <= 7 {
        "pw"
    } else if days <= 31 {
        "pm"
    } else {
        "py"
    }
}

fn serper_tbs(days: u64) -> &'static str {
    if days <= 1 {
        "qdr:d"
    } else if days <= 7 {
        "qdr:w"
    } else if days <= 31 {
        "qdr:m"
    } else {
        "qdr:y"
    }
}

fn searxng_time_range(days: u64) -> &'static str {
    if days <= 1 {
        "day"
    } else if days <= 7 {
        "week"
    } else if days <= 31 {
        "month"
    } else {
        "year"
    }
}

fn non_empty_string(val: Option<&Value>) -> Option<String> {
    val.and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

async fn search_tavily(
    client: &reqwest::Client,
    base_url: Option<&str>,
    api_key: &str,
    query: &str,
    max_results: usize,
    recency_days: Option<u64>,
    domains: &[String],
) -> Result<Vec<RawSearchResult>, String> {
    let endpoint = format!(
        "{}/search",
        base_url.unwrap_or("https://api.tavily.com").trim_end_matches('/')
    );
    let mut body = json!({
        "api_key": api_key,
        "query": query,
        "max_results": max_results,
    });
    if let Some(days) = recency_days {
        body["days"] = json!(days);
    }
    if !domains.is_empty() {
        body["include_domains"] = json!(domains);
    }
    let resp = client
        .post(&endpoint)
        .timeout(Duration::from_millis(WEB_SEARCH_TIMEOUT_MS))
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("web_search_error (tavily): {e}"))?;
    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|e| format!("web_search_error (tavily): {e}"))?;
    if !status.is_success() {
        return Err(format!(
            "web_search_error (tavily HTTP {}): {}",
            status.as_u16(),
            text.chars().take(400).collect::<String>()
        ));
    }
    let parsed: Value = serde_json::from_str(&text)
        .map_err(|e| format!("web_search_error (tavily invalid JSON): {e}"))?;
    let items = parsed
        .get("results")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    Ok(items
        .into_iter()
        .filter_map(|item| {
            let url = non_empty_string(item.get("url"))?;
            let title = non_empty_string(item.get("title")).unwrap_or_else(|| url.clone());
            let snippet = non_empty_string(item.get("content"))
                .or_else(|| non_empty_string(item.get("snippet")))
                .unwrap_or_default();
            let published_at = non_empty_string(item.get("published_date"))
                .or_else(|| non_empty_string(item.get("published_at")));
            Some(RawSearchResult {
                title,
                url,
                snippet,
                published_at,
            })
        })
        .collect())
}

async fn search_brave(
    client: &reqwest::Client,
    base_url: Option<&str>,
    api_key: &str,
    query: &str,
    max_results: usize,
    recency_days: Option<u64>,
    domains: &[String],
) -> Result<Vec<RawSearchResult>, String> {
    let endpoint = format!(
        "{}/res/v1/web/search",
        base_url
            .unwrap_or("https://api.search.brave.com")
            .trim_end_matches('/')
    );
    let q_full = build_query_with_domains(query, domains);
    let mut url = reqwest::Url::parse(&endpoint)
        .map_err(|e| format!("web_search_invalid_config (brave): {e}"))?;
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("q", &q_full);
        pairs.append_pair("count", &max_results.to_string());
        if let Some(days) = recency_days {
            pairs.append_pair("freshness", brave_freshness(days));
        }
    }
    let resp = client
        .get(url)
        .timeout(Duration::from_millis(WEB_SEARCH_TIMEOUT_MS))
        .header("X-Subscription-Token", api_key)
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|e| format!("web_search_error (brave): {e}"))?;
    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|e| format!("web_search_error (brave): {e}"))?;
    if !status.is_success() {
        return Err(format!(
            "web_search_error (brave HTTP {}): {}",
            status.as_u16(),
            text.chars().take(400).collect::<String>()
        ));
    }
    let parsed: Value = serde_json::from_str(&text)
        .map_err(|e| format!("web_search_error (brave invalid JSON): {e}"))?;
    let items = parsed
        .get("web")
        .and_then(|w| w.get("results"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    Ok(items
        .into_iter()
        .filter_map(|item| {
            let url = non_empty_string(item.get("url"))?;
            let title = non_empty_string(item.get("title")).unwrap_or_else(|| url.clone());
            let snippet = non_empty_string(item.get("description"))
                .or_else(|| non_empty_string(item.get("snippet")))
                .unwrap_or_default();
            let published_at = non_empty_string(item.get("page_age"))
                .or_else(|| non_empty_string(item.get("age")));
            Some(RawSearchResult {
                title,
                url,
                snippet,
                published_at,
            })
        })
        .collect())
}

async fn search_serper(
    client: &reqwest::Client,
    base_url: Option<&str>,
    api_key: &str,
    query: &str,
    max_results: usize,
    recency_days: Option<u64>,
    domains: &[String],
) -> Result<Vec<RawSearchResult>, String> {
    let endpoint = format!(
        "{}/search",
        base_url
            .unwrap_or("https://google.serper.dev")
            .trim_end_matches('/')
    );
    let q_full = build_query_with_domains(query, domains);
    let mut body = json!({
        "q": q_full,
        "num": max_results,
    });
    if let Some(days) = recency_days {
        body["tbs"] = json!(serper_tbs(days));
    }
    let resp = client
        .post(&endpoint)
        .timeout(Duration::from_millis(WEB_SEARCH_TIMEOUT_MS))
        .header("X-API-KEY", api_key)
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("web_search_error (serper): {e}"))?;
    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|e| format!("web_search_error (serper): {e}"))?;
    if !status.is_success() {
        return Err(format!(
            "web_search_error (serper HTTP {}): {}",
            status.as_u16(),
            text.chars().take(400).collect::<String>()
        ));
    }
    let parsed: Value = serde_json::from_str(&text)
        .map_err(|e| format!("web_search_error (serper invalid JSON): {e}"))?;
    let items = parsed
        .get("organic")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    Ok(items
        .into_iter()
        .filter_map(|item| {
            let url = non_empty_string(item.get("link"))
                .or_else(|| non_empty_string(item.get("url")))?;
            let title = non_empty_string(item.get("title")).unwrap_or_else(|| url.clone());
            let snippet = non_empty_string(item.get("snippet")).unwrap_or_default();
            let published_at = non_empty_string(item.get("date"))
                .or_else(|| non_empty_string(item.get("published_at")));
            Some(RawSearchResult {
                title,
                url,
                snippet,
                published_at,
            })
        })
        .collect())
}

async fn search_searxng(
    client: &reqwest::Client,
    base_url: &str,
    api_key: Option<&str>,
    query: &str,
    recency_days: Option<u64>,
    domains: &[String],
) -> Result<Vec<RawSearchResult>, String> {
    let endpoint = format!("{}/search", base_url.trim_end_matches('/'));
    let q_full = build_query_with_domains(query, domains);
    let mut url = reqwest::Url::parse(&endpoint)
        .map_err(|e| format!("web_search_invalid_config (searxng): {e}"))?;
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("q", &q_full);
        pairs.append_pair("format", "json");
        if let Some(days) = recency_days {
            pairs.append_pair("time_range", searxng_time_range(days));
        }
    }
    let mut req = client
        .get(url)
        .timeout(Duration::from_millis(WEB_SEARCH_TIMEOUT_MS))
        .header("Accept", "application/json");
    if let Some(key) = api_key {
        req = req.header("Authorization", format!("Bearer {key}"));
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("web_search_error (searxng): {e}"))?;
    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|e| format!("web_search_error (searxng): {e}"))?;
    if !status.is_success() {
        return Err(format!(
            "web_search_error (searxng HTTP {}): {}",
            status.as_u16(),
            text.chars().take(400).collect::<String>()
        ));
    }
    let parsed: Value = serde_json::from_str(&text)
        .map_err(|e| format!("web_search_error (searxng invalid JSON): {e}"))?;
    let items = parsed
        .get("results")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    Ok(items
        .into_iter()
        .filter_map(|item| {
            let url = non_empty_string(item.get("url"))?;
            let title = non_empty_string(item.get("title")).unwrap_or_else(|| url.clone());
            let snippet = non_empty_string(item.get("content"))
                .or_else(|| non_empty_string(item.get("snippet")))
                .unwrap_or_default();
            let published_at = non_empty_string(item.get("publishedDate"))
                .or_else(|| non_empty_string(item.get("published_at")));
            Some(RawSearchResult {
                title,
                url,
                snippet,
                published_at,
            })
        })
        .collect())
}

pub(super) async fn exec_builtin_web_search(
    args: &Value,
    ctx: &BuiltinExecContext<'_>,
) -> ToolExecOutcome {
    let query = args
        .get("query")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("");
    if query.is_empty() {
        return ToolExecOutcome::ValidationError("query is required".to_string());
    }

    let (prefs, _) = load_preferences_with_status(ctx.marklet_home);
    let resolved_cfg = match resolve_effective_web_search(
        &prefs.web_search,
        ctx.ws_config.web_search.as_ref(),
    ) {
        Ok(cfg) => cfg,
        Err(err) => return ToolExecOutcome::Error(err),
    };

    let limit = args
        .get("max_results")
        .and_then(|v| v.as_u64())
        .map(|n| n.clamp(1, 10) as usize)
        .unwrap_or_else(|| usize::from(resolved_cfg.max_results).clamp(1, 10));

    let recency_days = args
        .get("recency_days")
        .and_then(|v| v.as_u64())
        .map(|n| n.clamp(1, 365));

    let domains: Vec<String> = args
        .get("domains")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str())
                .filter_map(normalize_domain_filter)
                .collect()
        })
        .unwrap_or_default();

    let resolved_key = match resolved_cfg.api_key.as_deref() {
        Some(raw_ref) => match ctx.resolver.resolve_secret_ref(raw_ref, ctx.redactor) {
            Ok(val) if !val.trim().is_empty() => {
                ctx.redactor.register(&val);
                Some(val)
            }
            Ok(_) => {
                return ToolExecOutcome::Error(
                    "web_search_secret_missing: resolved web_search api_key is empty".to_string(),
                );
            }
            Err(e) => {
                return ToolExecOutcome::Error(format!(
                    "web_search_secret_missing: failed resolving api_key: {e}"
                ));
            }
        },
        None => None,
    };

    let client = shared_http_client();
    let raw_results = match resolved_cfg.provider {
        WebSearchProviderKind::Tavily => {
            let key = resolved_key.as_deref().unwrap_or("");
            search_tavily(
                &client,
                resolved_cfg.base_url.as_deref(),
                key,
                query,
                limit,
                recency_days,
                &domains,
            )
            .await
        }
        WebSearchProviderKind::Brave => {
            let key = resolved_key.as_deref().unwrap_or("");
            search_brave(
                &client,
                resolved_cfg.base_url.as_deref(),
                key,
                query,
                limit,
                recency_days,
                &domains,
            )
            .await
        }
        WebSearchProviderKind::Serper => {
            let key = resolved_key.as_deref().unwrap_or("");
            search_serper(
                &client,
                resolved_cfg.base_url.as_deref(),
                key,
                query,
                limit,
                recency_days,
                &domains,
            )
            .await
        }
        WebSearchProviderKind::Searxng => {
            let base_url = resolved_cfg.base_url.as_deref().unwrap_or("");
            search_searxng(
                &client,
                base_url,
                resolved_key.as_deref(),
                query,
                recency_days,
                &domains,
            )
            .await
        }
    };

    let raw_items = match raw_results {
        Ok(items) => items,
        Err(err) => return ToolExecOutcome::Error(ctx.redactor.redact_str(&err)),
    };

    let mut out_results = Vec::new();
    for item in raw_items {
        if out_results.len() >= limit {
            break;
        }
        let Ok(parsed_url) = reqwest::Url::parse(item.url.trim()) else {
            continue;
        };
        if !matches!(parsed_url.scheme(), "http" | "https") || parsed_url.host_str().is_none() {
            continue;
        }
        if !matches_domain_filters(parsed_url.as_str(), &domains) {
            continue;
        }
        if let Some(collector) = ctx.collector {
            collector.record_search_url(parsed_url.as_str());
        }
        let clean_url = ctx.redactor.redact_str(parsed_url.as_str());
        let clean_title = ctx.redactor.redact_str(&item.title);
        let clean_snippet = ctx.redactor.redact_str(&item.snippet);
        let clean_pub = item
            .published_at
            .as_deref()
            .map(|p| ctx.redactor.redact_str(p));

        let src = SourceRecord {
            kind: "web_search".to_string(),
            url: Some(clean_url.clone()),
            title: Some(clean_title.clone()),
            snippet: (!clean_snippet.is_empty()).then_some(clean_snippet.clone()),
            updated_at: clean_pub.clone(),
            ..Default::default()
        };
        let source_id = ctx
            .collector
            .map(|c| c.emit_source(src))
            .unwrap_or_else(|| "S1".to_string());

        out_results.push(json!({
            "title": clean_title,
            "url": clean_url,
            "snippet": clean_snippet,
            "published_at": clean_pub,
            "source_id": source_id,
        }));
    }

    let payload = json!({
        "provider": resolved_cfg.provider.as_str(),
        "query": ctx.redactor.redact_str(query),
        "count": out_results.len(),
        "results": out_results,
    });
    ToolExecOutcome::Success(payload.to_string())
}
