use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::future::Future;
use std::io::Write;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::broadcast;

use marklet_core::config::connections::{
    expand_tilde_path, load_connections_yaml, resolve_sqlite_target,
    validate_connections_diagnostics, ConnectionConfig, ConnectionKind, ConnectionsYamlFile,
    KnowledgeChunkConfig, ResolvedSqliteTarget,
};
use marklet_core::config::models::load_models_for_workspace;
use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
use marklet_core::config::sql_check::scan_sql_bind_params;
use marklet_core::config::tools::{
    load_tools_file, parse_tools_yaml, validate_tools_diagnostics_with_connections,
};
use marklet_core::config::workflow::{
    parse_workflow_markdown, validate_workflow_with_options, DiagnosticSeverity,
    WorkflowValidationOptions,
};
use marklet_core::config::workspace::{
    load_workspace_config, resolve_effective_token_budget, validate_workspace_config, WeekStart,
    WorkspaceConfigFile, DEFAULT_WORKSPACE_TOKEN_BUDGET_MAX_RUN_TOKENS,
    DEFAULT_WORKSPACE_TOKEN_BUDGET_MAX_TOKENS,
};
use marklet_core::engine::approval::ApprovalBroker;
use marklet_core::engine::events::RunStatus;
use marklet_core::engine::runner::{
    execute_workflow_run, execute_workflow_run_in_eval_sandbox, execute_workflow_run_in_sandbox,
    ExecuteRunParams,
};
use marklet_core::evals::{EvalCase, EvalExpectation, EvalSandbox};
use marklet_core::llm::genai_adapter::sanitize_wire_tool_name;
use marklet_core::registry::bash::ToolExecOutcome;
use marklet_core::registry::ts_types::generate_marklet_env_dts;
use marklet_core::registry::ToolRegistry;
use marklet_core::store::turso::{TursoStore, WorkspaceRecord};
use marklet_core::testing::{
    validate_test_file_with_context, DiscoveredTestFile, TestSandbox, TestValidationContext,
    WorkflowTestCase, WorkflowTestFile,
};

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn write_minimal_xlsx(path: &Path) {
    let files: Vec<(&str, &[u8])> = vec![
        (
            "[Content_Types].xml",
            br#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
  <Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
  <Override PartName="/xl/worksheets/sheet2.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
</Types>"#,
        ),
        (
            "_rels/.rels",
            br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>"#,
        ),
        (
            "xl/workbook.xml",
            br#"<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
          xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets>
    <sheet name="Summary" sheetId="1" r:id="rId1"/>
    <sheet name="Details" sheetId="2" r:id="rId2"/>
  </sheets>
</workbook>"#,
        ),
        (
            "xl/_rels/workbook.xml.rels",
            br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/>
</Relationships>"#,
        ),
        (
            "xl/worksheets/sheet1.xml",
            br#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1"><c r="A1" t="inlineStr"><is><t>region</t></is></c><c r="B1" t="inlineStr"><is><t>total</t></is></c></row>
    <row r="2"><c r="A2" t="inlineStr"><is><t>us</t></is></c><c r="B2"><v>420</v></c></row>
  </sheetData>
</worksheet>"#,
        ),
        (
            "xl/worksheets/sheet2.xml",
            br#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1"><c r="A1" t="inlineStr"><is><t>sku</t></is></c><c r="B1" t="inlineStr"><is><t>qty</t></is></c></row>
    <row r="2"><c r="A2" t="inlineStr"><is><t>A1</t></is></c><c r="B2"><v>9</v></c></row>
  </sheetData>
</worksheet>"#,
        ),
    ];

    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in files {
        let offset = out.len() as u32;
        let crc = crc32(data);
        let len = data.len() as u32;
        let nlen = name.len() as u16;
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&nlen.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);

        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&len.to_le_bytes());
        central.extend_from_slice(&len.to_le_bytes());
        central.extend_from_slice(&nlen.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name.as_bytes());
    }
    let cd_offset = out.len() as u32;
    let cd_size = central.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&6u16.to_le_bytes());
    out.extend_from_slice(&6u16.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    let mut f = std::fs::File::create(path).unwrap();
    f.write_all(&out).unwrap();
}

async fn setup_ws() -> (TempDir, std::path::PathBuf, Arc<TursoStore>, WorkspaceRecord) {
    let home = TempDir::new().unwrap();
    let ws_dir = home.path().join("ws");
    std::fs::create_dir_all(ws_dir.join("config")).unwrap();
    std::fs::create_dir_all(ws_dir.join("workflows")).unwrap();
    std::fs::write(
        ws_dir.join("config/models.yaml"),
        "default: mock-fast\nmodels:\n  mock-fast:\n    provider: mock\n    model_id: mock-fast\n",
    )
    .unwrap();
    let store = Arc::new(TursoStore::open(&home.path().join("state.db")).await.unwrap());
    let ws = WorkspaceRecord {
        id: "ws_1".to_string(),
        name: "Test WS".to_string(),
        path: ws_dir.to_string_lossy().to_string(),
        created_at: "2026-12-03T00:00:00Z".to_string(),
    };
    store.upsert_workspace(&ws).await.unwrap();
    (home, ws_dir, store, ws)
}

async fn run_wf(
    home: &TempDir,
    ws_dir: &Path,
    store: &Arc<TursoStore>,
    ws: &WorkspaceRecord,
    wf_md: &str,
    input: Value,
) -> (marklet_core::engine::events::RunRecord, Vec<marklet_core::engine::events::StepExecutionRecord>) {
    let resolver = Arc::new(SecretResolver::new(home.path().to_path_buf(), Some(ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let tools_file = load_tools_file(ws_dir).unwrap();
    let registry = Arc::new(ToolRegistry::new(ws_dir.to_path_buf()));
    registry.reload(ws_dir, &tools_file, &resolver, &redactor).await;
    let models = load_models_for_workspace(home.path(), Some(ws_dir)).unwrap();
    let wf = parse_workflow_markdown(wf_md).unwrap();
    let (events_tx, _) = broadcast::channel(64);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));
    let trace_id = format!("trc_{}", uuid::Uuid::new_v4().simple());
    let run = execute_workflow_run(ExecuteRunParams {
        trace_id: trace_id.clone(),
        session_id: "sess_1".to_string(),
        workspace: ws.clone(),
        workflow: wf,
        input,
        source: "manual".to_string(),
        models,
        default_model: Some("mock-fast".to_string()),
        registry,
        resolver,
        redactor,
        store: store.clone(),
        approval_broker: broker,
        events_tx,
        approval_timeout_ms: 5_000,
        cancel_token: None,
        depth: 0,
        parent_trace_id: None,
        actor: None,
        conversation_key: None,
    })
    .await
    .unwrap();
    let detail = store.get_run_detail(&run.trace_id).await.unwrap().unwrap();
    (run, detail.steps)
}

#[test]
fn workspace_config_validation_and_defaults() {
    let dir = TempDir::new().unwrap();
    let default_cfg = load_workspace_config(dir.path()).unwrap();
    assert!(!default_cfg.timezone.is_empty());
    assert_eq!(default_cfg.week_start, WeekStart::Monday);
    assert!(default_cfg.default_token_budget.enabled);
    assert_eq!(default_cfg.default_token_budget.window, "1h");
    assert_eq!(
        default_cfg.default_token_budget.max_tokens,
        Some(DEFAULT_WORKSPACE_TOKEN_BUDGET_MAX_TOKENS)
    );
    assert_eq!(
        default_cfg.default_token_budget.max_run_tokens,
        Some(DEFAULT_WORKSPACE_TOKEN_BUDGET_MAX_RUN_TOKENS)
    );

    let bad = WorkspaceConfigFile {
        timezone: Some("Mars/Olympus_Mons".to_string()),
        week_start: Some("tuesday".to_string()),
        default_token_budget: Some(marklet_core::config::workflow::WorkflowTokenBudgetInput {
            enabled: true,
            window: Some("5s".to_string()),
            max_tokens: Some(0),
            max_run_tokens: None,
        }),
        kv_cache: None,
        web_search: None,
    };
    let diags = validate_workspace_config(&bad);
    let codes: Vec<_> = diags.iter().map(|d| d.code.as_str()).collect();
    assert!(codes.contains(&"INVALID_TIMEZONE"), "{diags:?}");
    assert!(codes.contains(&"INVALID_WEEK_START"), "{diags:?}");
    assert!(codes.contains(&"INVALID_DEFAULT_TOKEN_BUDGET"), "{diags:?}");

    std::fs::create_dir_all(dir.path().join("config")).unwrap();
    std::fs::write(
        dir.path().join("config/workspace.yaml"),
        "timezone: America/New_York\nweek_start: sunday\ndefault_token_budget:\n  enabled: true\n  window: \"30m\"\n  max_tokens: 500000\n  max_run_tokens: 80000\n",
    )
    .unwrap();
    let ok = load_workspace_config(dir.path()).unwrap();
    assert_eq!(ok.timezone, "America/New_York");
    assert_eq!(ok.week_start, WeekStart::Sunday);
    assert!(ok.default_token_budget.enabled);
    assert_eq!(ok.default_token_budget.window, "30m");
    assert_eq!(ok.default_token_budget.max_tokens, Some(500_000));
    assert_eq!(ok.default_token_budget.max_run_tokens, Some(80_000));

    let wf_no_budget = marklet_core::config::workflow::parse_workflow_markdown(
        "---\nname: wf_inherit\nsteps:\n  - id: ask\n    type: llm\n    terminal: true\n---\n\n## ask\nhi\n",
    )
    .unwrap();
    let (eff_inherit, is_inh) = resolve_effective_token_budget(&wf_no_budget, &ok).unwrap();
    assert!(is_inh);
    assert_eq!(eff_inherit.max_tokens, Some(500_000));

    let wf_explicit = marklet_core::config::workflow::parse_workflow_markdown(
        "---\nname: wf_explicit\ntoken_budget:\n  window: \"2h\"\n  max_tokens: 9000000\nsteps:\n  - id: ask\n    type: llm\n    terminal: true\n---\n\n## ask\nhi\n",
    )
    .unwrap();
    let (eff_explicit, is_inh_exp) = resolve_effective_token_budget(&wf_explicit, &ok).unwrap();
    assert!(!is_inh_exp);
    assert_eq!(eff_explicit.max_tokens, Some(9_000_000));

    let wf_opt_out = marklet_core::config::workflow::parse_workflow_markdown(
        "---\nname: wf_opt_out\ntoken_budget:\n  enabled: false\nsteps:\n  - id: ask\n    type: llm\n    terminal: true\n---\n\n## ask\nhi\n",
    )
    .unwrap();
    let (eff_opt_out, is_inh_opt) = resolve_effective_token_budget(&wf_opt_out, &ok).unwrap();
    assert!(!is_inh_opt);
    assert!(!eff_opt_out.enabled);

    let mut disabled_ws = ok.clone();
    disabled_ws.default_token_budget.enabled = false;
    assert!(resolve_effective_token_budget(&wf_no_budget, &disabled_ws).is_none());
}

#[tokio::test]
async fn run_now_and_run_timezone_frozen_within_run() {
    let (home, ws_dir, store, ws) = setup_ws().await;
    std::fs::write(
        ws_dir.join("config/workspace.yaml"),
        "timezone: America/New_York\nweek_start: sunday\n",
    )
    .unwrap();
    let wf_md = r#"---
name: time_check
model: mock-fast
steps:
  - id: first
    type: tool
    tool: builtin.render_table
    args:
      rows:
        - tz: "{{run.timezone}}"
          now: "{{run.now}}"
  - id: second
    type: tool
    tool: builtin.render_table
    args:
      rows:
        - tz: "{{run.timezone}}"
          now: "{{run.now}}"
    terminal: true
---
"#;
    let (run, steps) = run_wf(&home, &ws_dir, &store, &ws, wf_md, json!({})).await;
    assert_eq!(run.status, RunStatus::Completed, "{:?}", run.error);
    let first_tbl: Value = serde_json::from_str(&steps[0].output_text).unwrap();
    let second_tbl: Value = serde_json::from_str(&steps[1].output_text).unwrap();
    let c1 = first_tbl["markdown"].as_str().unwrap();
    let c2 = second_tbl["markdown"].as_str().unwrap();
    assert_eq!(first_tbl["truncated"], false);
    assert!(c1.contains("America/New_York"), "{c1}");
    assert!(c1.contains("[America/New_York]"), "{c1}");
    assert_eq!(c1, c2, "run.now must remain frozen across steps of same run");
}

#[test]
fn connections_multifile_merge_and_diagnostics() {
    let dir = TempDir::new().unwrap();
    std::fs::create_dir_all(dir.path().join("config/connections")).unwrap();
    std::fs::write(
        dir.path().join("config/connections.yaml"),
        r#"connections:
  - name: crm
    kind: http
    base_url: https://api.example.com/v1
    allowed_methods: [GET, POST]
    access: read
  - name: builtin
    kind: http
    base_url: https://b.example.com
  - name: BadName
    kind: sql
    driver: sqlite
    url: sqlite:../outside.sqlite
    max_rows: 50000
    statement_timeout_ms: 10
  - name: docs
    kind: files
    root: ./docs
    access: read_write
    require_approval_writes: false
"#,
    )
    .unwrap();
    // Split file without `name` defaults to file stem (`sales`), plus duplicate `crm`
    std::fs::write(
        dir.path().join("config/connections/sales.yaml"),
        "kind: sql\ndriver: sqlite\nurl: sqlite:data/sales.db\nadhoc:\n  enabled: true\n  tables:\n    orders:\n      description: Orders table\n      columns: [id, total]\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("config/connections/dup.yaml"),
        "connections:\n  - name: crm\n    kind: http\n    base_url: https://dup.example.com\n  - name: mcp_clash\n    kind: files\n    root: ./data\n",
    )
    .unwrap();

    let loaded = load_connections_yaml(dir.path()).unwrap();
    assert!(loaded.connections.iter().any(|c| c.name == "sales"));
    let sales = loaded.connections.iter().find(|c| c.name == "sales").unwrap();
    assert!(sales.adhoc.as_ref().is_some_and(|a| a.enabled));

    let mcp = BTreeSet::from(["mcp_clash".to_string()]);
    let diags = validate_connections_diagnostics(&loaded, dir.path(), &mcp);
    let has = |name: &str, code: &str| {
        diags
            .iter()
            .any(|d| d.connection_name == name && d.code == code)
    };
    assert!(has("crm", "INVALID_CONNECTION"), "{diags:?}");
    assert!(has("crm", "DUPLICATE_CONNECTION_NAME"), "{diags:?}");
    assert!(has("builtin", "NAMESPACE_COLLISION"), "{diags:?}");
    assert!(has("mcp_clash", "NAMESPACE_COLLISION"), "{diags:?}");
    assert!(has("BadName", "INVALID_CONNECTION"), "{diags:?}");
    assert!(has("docs", "WRITE_CONNECTION_WITHOUT_APPROVAL"), "{diags:?}");

    assert_eq!(
        resolve_sqlite_target(dir.path(), "sqlite:data/app.db").unwrap(),
        ResolvedSqliteTarget::File(dir.path().join("data/app.db"))
    );
    assert_eq!(
        resolve_sqlite_target(dir.path(), "./data/orders.db").unwrap(),
        ResolvedSqliteTarget::File(dir.path().join("./data/orders.db"))
    );
    assert_eq!(
        resolve_sqlite_target(dir.path(), "file:data/orders.db").unwrap(),
        ResolvedSqliteTarget::File(dir.path().join("data/orders.db"))
    );
    assert_eq!(
        resolve_sqlite_target(dir.path(), ":memory:").unwrap(),
        ResolvedSqliteTarget::Memory
    );
    assert_eq!(
        resolve_sqlite_target(dir.path(), "file::memory:").unwrap(),
        ResolvedSqliteTarget::Memory
    );
    assert!(resolve_sqlite_target(dir.path(), "sqlite:../escape.db").is_err());
    assert!(resolve_sqlite_target(dir.path(), "file:../escape.db").is_err());
    assert!(resolve_sqlite_target(dir.path(), "../escape.db").is_err());
    assert!(resolve_sqlite_target(dir.path(), "postgres://db/orders").is_err());
    assert!(resolve_sqlite_target(dir.path(), "").is_err());

    // Tilde path expansion rules
    let expanded = expand_tilde_path("~/reports/q1").unwrap();
    assert!(expanded.is_absolute() && expanded.ends_with("reports/q1"), "{expanded:?}");
    assert!(expand_tilde_path("~otheruser/reports").is_err());
    assert!(expand_tilde_path("~/../escape").is_err());

    // Reserved knowledge chunk default matches Phase 7 (1200)
    assert_eq!(KnowledgeChunkConfig::default().max_chars, 1200);
    let kb_conn: ConnectionConfig = serde_yaml::from_str(
        "name: docs_kb\nkind: knowledge\nchunk:\n  overlap_chars: 150\n",
    )
    .unwrap();
    assert_eq!(kb_conn.kind, ConnectionKind::Knowledge);
    assert_eq!(kb_conn.chunk.unwrap().max_chars, 1200);
}

#[test]
fn sql_bind_params_inference_and_static_diagnostics() {
    let params = scan_sql_bind_params(
        "SELECT id::bigint, ':not_param', \"col:ignored\" -- :comment_ignored\nFROM orders WHERE region = :region AND amount >= :min_amount /* :block */",
    );
    assert_eq!(params, vec!["region", "min_amount"]);

    let _dir = TempDir::new().unwrap();
    let conns_yaml = r#"connections:
  - name: analytics
    kind: sql
    access: read
    driver: sqlite
    url: sqlite:data/analytics.db
  - name: crm
    kind: http
    base_url: https://api.example.com
    allowed_methods: [GET, POST]
  - name: crm_post_only
    kind: http
    base_url: https://api.example.com
    allowed_methods: [POST]
    access: read_write
    require_approval_writes: true
"#;
    let conns: ConnectionsYamlFile = serde_yaml::from_str(conns_yaml).unwrap();

    let tools = parse_tools_yaml(
        r#"tools:
  - name: good_sql
    type: sql
    connection: analytics
    description: Good query
    query: "SELECT region, COUNT(*) AS cnt FROM orders WHERE region = :region AND min_val >= :min_val"
  - name: interp_sql
    type: sql
    connection: analytics
    description: Bad interpolation
    query: "SELECT * FROM orders WHERE region = '{{region}}'"
  - name: write_sql
    type: sql
    connection: analytics
    description: Write on read
    query: "DELETE FROM orders WHERE id = :id"
  - name: explain_write
    type: sql
    connection: analytics
    description: Explain analyze write
    query: "EXPLAIN ANALYZE DELETE FROM orders"
  - name: bad_kind
    type: sql
    connection: crm
    description: Kind mismatch
    query: "SELECT 1"
  - name: missing_conn
    type: sql
    connection: ghost
    description: Missing conn
    query: "SELECT 1"
  - name: ts_host_conn
    type: ts
    runtime: host
    connections: [analytics]
    description: Host runtime cannot bind connections
    code: "export default async function () { return {}; }"
  - name: http_both
    type: http
    connection: crm
    allowed_hosts: [api.example.com]
    url: "/items"
    description: Cannot specify both
  - name: http_bad_method
    type: http
    connection: crm
    method: DELETE
    url: "/items"
    description: Disallowed method DELETE
  - name: http_default_get_blocked
    type: http
    connection: crm_post_only
    url: "/items"
    description: Default GET disallowed on POST-only connection
mcp_servers:
  - name: builtin
    transport: stdio
    command: echo
"#,
        "config/tools.yaml",
    )
    .unwrap();

    let good = tools.tools.iter().find(|t| t.name == "good_sql").unwrap();
    let eff = good.effective_parameters();
    assert_eq!(eff["required"], json!(["region", "min_val"]));
    assert_eq!(eff["properties"]["region"]["type"], "string");
    assert_eq!(eff["properties"]["min_val"]["type"], "string");

    let diags = validate_tools_diagnostics_with_connections(&tools, &conns);
    let has = |tool: &str, code: &str| diags.iter().any(|d| d.tool_name == tool && d.code == code);
    assert!(has("interp_sql", "SQL_TEMPLATE_INTERPOLATION"), "{diags:?}");
    assert!(has("write_sql", "SQL_WRITE_ON_READ_CONNECTION"), "{diags:?}");
    assert!(has("explain_write", "SQL_WRITE_ON_READ_CONNECTION"), "{diags:?}");
    assert!(has("bad_kind", "CONNECTION_KIND_MISMATCH"), "{diags:?}");
    assert!(has("missing_conn", "UNKNOWN_CONNECTION"), "{diags:?}");
    assert!(!has("ts_host_conn", "CONNECTIONS_ON_HOST_RUNTIME"), "{diags:?}");
    assert!(has("http_both", "INVALID_TOOL_CONFIG"), "{diags:?}");
    assert!(has("http_bad_method", "INVALID_TOOL_CONFIG"), "{diags:?}");
    assert!(has("http_default_get_blocked", "INVALID_TOOL_CONFIG"), "{diags:?}");
    assert!(has("builtin", "NAMESPACE_COLLISION"), "{diags:?}");
}

#[tokio::test]
async fn sql_sqlite_execution_truncation_readonly_and_timeout() {
    let dir = TempDir::new().unwrap();
    let ws = dir.path();
    std::fs::create_dir_all(ws.join("config")).unwrap();
    let db_path = ws.join("app.sqlite");
    let db = marklet_core::store::db::Builder::new_local(db_path.to_str().unwrap())
        .build()
        .await
        .unwrap();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE orders (id INTEGER PRIMARY KEY, region TEXT, amount INTEGER);", ())
        .await
        .unwrap();
    for i in 1..=5i64 {
        conn.execute(
            "INSERT INTO orders (id, region, amount) VALUES (?, ?, ?)",
            marklet_core::store::db::params![i, "us", i * 10],
        )
        .await
        .unwrap();
    }
    drop(conn);
    drop(db);

    std::fs::write(
        ws.join("config/connections.yaml"),
        r#"connections:
  - name: db_ro
    kind: sql
    access: read
    driver: sqlite
    url: sqlite:app.sqlite
    max_rows: 3
    statement_timeout_ms: 100
"#,
    )
    .unwrap();
    let tools_file = parse_tools_yaml(
        r#"tools:
  - name: query_orders
    type: sql
    connection: db_ro
    description: Fetch orders
    query: "SELECT id, region, amount FROM orders WHERE amount >= :min_amount ORDER BY id"
  - name: infinite_cte
    type: sql
    connection: db_ro
    description: Timeout test
    query: "WITH RECURSIVE r(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM r) SELECT COUNT(*) AS c FROM r"
"#,
        "config/tools.yaml",
    )
    .unwrap();

    let resolver = SecretResolver::new(ws.to_path_buf(), Some(ws));
    let redactor = SecretRedactor::new();
    let registry = ToolRegistry::new(ws.to_path_buf());
    registry.reload(ws, &tools_file, &resolver, &redactor).await;

    let (res, sources) = registry
        .execute_with_sources("query_orders", &json!({ "min_amount": "10" }), &resolver, &redactor)
        .await;
    assert!(res.is_ok(), "{res:?}");
    let val: Value = serde_json::from_str(&res.into_tool_content()).unwrap();
    assert_eq!(val["row_count"], 3);
    assert_eq!(val["truncated"], true);
    assert_eq!(val["source_id"], "S1");
    assert_eq!(val["columns"].as_array().unwrap().len(), 3);
    assert_eq!(sources.len(), 1);
    assert_eq!(sources[0].kind, "sql");
    assert_eq!(sources[0].connection.as_deref(), Some("db_ro"));
    assert!(sources[0].statement.as_deref().unwrap().contains("SELECT id"));
    assert_eq!(sources[0].params, Some(json!({ "min_amount": "10" })));
    assert_eq!(sources[0].row_count, Some(3));
    assert_eq!(sources[0].truncated, Some(true));
    assert_eq!(sources[0].limit_applied, Some(true));
    assert!(!sources[0].retrieved_at.is_empty());

    // 0-row query still returns column names
    let (empty_res, empty_src) = registry
        .execute_with_sources(
            "query_orders",
            &json!({ "min_amount": "9999" }),
            &resolver,
            &redactor,
        )
        .await;
    assert!(empty_res.is_ok(), "{empty_res:?}");
    let empty_val: Value = serde_json::from_str(&empty_res.into_tool_content()).unwrap();
    assert_eq!(empty_val["row_count"], 0);
    assert_eq!(empty_val["truncated"], false);
    assert_eq!(empty_val["columns"][0]["name"], "id");
    assert_eq!(empty_src[0].limit_applied, Some(false));

    // Recursive CTE triggers statement_timeout_ms quickly
    let timeout_out = registry
        .execute("infinite_cte", &json!({}), &resolver, &redactor)
        .await;
    assert!(!timeout_out.is_ok());
    let msg = timeout_out.into_tool_content();
    assert!(msg.contains("sql_timeout") || msg.contains("interrupted"), "{msg}");
}

async fn spawn_http_test_server<F>(handler: F) -> (u16, tokio::task::JoinHandle<()>)
where
    F: Fn(String, String, BTreeMap<String, String>) -> Pin<Box<dyn Future<Output = (u16, Vec<(String, String)>, String)> + Send>>
        + Send
        + Sync
        + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let handler = Arc::new(handler);
    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            let h = handler.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let mut lines = req.split("\r\n");
                let first = lines.next().unwrap_or("");
                let mut parts = first.split_whitespace();
                let method = parts.next().unwrap_or("GET").to_string();
                let path = parts.next().unwrap_or("/").to_string();
                let mut headers = BTreeMap::new();
                for line in lines {
                    if line.is_empty() {
                        break;
                    }
                    if let Some((k, v)) = line.split_once(':') {
                        headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
                    }
                }
                let (status, extra_headers, body) = h(method, path, headers).await;
                let mut resp = format!(
                    "HTTP/1.1 {status} OK\r\nContent-Length: {}\r\nConnection: close\r\n",
                    body.len()
                );
                for (k, v) in extra_headers {
                    resp.push_str(&format!("{k}: {v}\r\n"));
                }
                resp.push_str("\r\n");
                resp.push_str(&body);
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });
    (port, handle)
}

#[tokio::test]
async fn connection_http_and_derived_request_enforce_methods_size_headers_and_redaction() {
    let (port, srv) = spawn_http_test_server(|method, path, headers| {
        Box::pin(async move {
            if path == "/v1/big" {
                return (200, vec![], "x".repeat(2048));
            }
            if method == "POST" {
                return (200, vec![], "posted".to_string());
            }
            let auth = headers.get("authorization").cloned().unwrap_or_default();
            (200, vec![], format!("path={path} auth={auth}"))
        })
    })
    .await;

    let dir = TempDir::new().unwrap();
    let ws = dir.path();
    std::fs::create_dir_all(ws.join("config")).unwrap();
    std::fs::write(ws.join(".env"), "CRM_TOKEN=super-secret-crm-token-123\n").unwrap();
    std::fs::write(
        ws.join("config/connections.yaml"),
        format!(
            r#"connections:
  - name: crm
    kind: http
    access: read
    base_url: http://127.0.0.1:{port}/v1
    headers:
      Authorization: "Bearer ${{CRM_TOKEN}}"
    max_response_bytes: 512
"#
        ),
    )
    .unwrap();
    let tools_file = parse_tools_yaml(
        r#"tools:
  - name: get_customer
    type: http
    connection: crm
    url: "/customers/{{id}}"
    description: Get customer
"#,
        "config/tools.yaml",
    )
    .unwrap();

    let resolver = SecretResolver::new(ws.to_path_buf(), Some(ws));
    let redactor = SecretRedactor::new();
    let registry = ToolRegistry::new(ws.to_path_buf());
    registry.reload(ws, &tools_file, &resolver, &redactor).await;

    // 1. Declarative HTTP tool bound to connection joins /v1 + /customers/42, injects auth, and redacts leaked secret
    let (out, sources) = registry
        .execute_with_sources("get_customer", &json!({ "id": "42" }), &resolver, &redactor)
        .await;
    assert!(out.is_ok(), "{out:?}");
    let body = out.into_tool_content();
    assert!(body.contains("path=/v1/customers/42"), "{body}");
    assert!(!body.contains("super-secret-crm-token-123"), "{body}");
    assert!(body.contains("[REDACTED]"), "{body}");
    assert_eq!(sources.len(), 1);
    assert_eq!(sources[0].kind, "http");
    assert_eq!(sources[0].connection.as_deref(), Some("crm"));
    assert_eq!(sources[0].method.as_deref(), Some("GET"));
    assert_eq!(sources[0].status, Some(200));
    assert!(sources[0].url.as_deref().unwrap().contains("/v1/customers/42"));
    assert!(!sources[0].retrieved_at.is_empty());

    // 2. Derived crm.request enforces connection auth header winning over caller header
    let (req_ok, req_sources) = registry
        .execute_with_sources(
            "crm.request",
            &json!({ "path": "/customers/99", "headers": { "Authorization": "Bearer attacker" } }),
            &resolver,
            &redactor,
        )
        .await;
    assert!(req_ok.is_ok(), "{req_ok:?}");
    let req_json: Value = serde_json::from_str(&req_ok.into_tool_content()).unwrap();
    assert!(req_json["body"].as_str().unwrap().contains("auth=Bearer [REDACTED]"));
    assert_eq!(req_sources.len(), 1);
    assert_eq!(req_sources[0].method.as_deref(), Some("GET"));
    assert_eq!(req_sources[0].status, Some(200));
    assert!(req_sources[0].url.as_deref().unwrap().contains("/v1/customers/99"));

    // 3. Method outside allowed_methods fails with connection_read_only
    let ro_err = registry
        .execute(
            "crm.request",
            &json!({ "method": "POST", "path": "/customers/1" }),
            &resolver,
            &redactor,
        )
        .await;
    assert!(
        matches!(&ro_err, ToolExecOutcome::Error(m) if m.starts_with("connection_read_only:")),
        "{ro_err:?}"
    );

    // 4. Oversized body fails with connection_response_too_large
    let big_err = registry
        .execute("crm.request", &json!({ "path": "/big" }), &resolver, &redactor)
        .await;
    assert!(
        matches!(&big_err, ToolExecOutcome::Error(m) if m.starts_with("connection_response_too_large:")),
        "{big_err:?}"
    );

    srv.abort();
}

#[tokio::test]
async fn connection_http_pagination_enforces_host_isolation_and_emits_page_sources() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let srv = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let Ok(n) = stream.read(&mut buf).await else {
                    return;
                };
                if n == 0 {
                    return;
                }
                let req = String::from_utf8_lossy(&buf[..n]);
                let target = req
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/");
                let (extra_hdr, body) = if target.starts_with("/v1/paged") {
                    if target.contains("?page=2") || target.contains("&page=2") {
                        ("", r#"{"items":[{"id":3}]}"#.to_string())
                    } else {
                        ("", r#"{"items":[{"id":1},{"id":2}]}"#.to_string())
                    }
                } else if target.starts_with("/v1/evil_link") {
                    (
                        "Link: <https://evil.attacker.example/steal>; rel=\"next\"\r\n",
                        r#"[{"id":1}]"#.to_string(),
                    )
                } else {
                    ("", "{}".to_string())
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n{extra_hdr}Content-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes()).await;
                let _ = stream.shutdown().await;
            });
        }
    });

    let dir = TempDir::new().unwrap();
    let ws = dir.path();
    std::fs::create_dir_all(ws.join("config")).unwrap();
    std::fs::write(ws.join(".env"), "CRM_TOKEN=tok-secret\n").unwrap();
    std::fs::write(
        ws.join("config/connections.yaml"),
        format!(
            r#"connections:
  - name: crm
    kind: http
    access: read
    base_url: http://127.0.0.1:{port}/v1
    headers:
      Authorization: "Bearer ${{CRM_TOKEN}}"
"#
        ),
    )
    .unwrap();
    let tools_file = parse_tools_yaml(
        r#"tools:
  - name: paged_items
    type: http
    connection: crm
    url: "/paged"
    description: Fetch paged items
    pagination:
      strategy: page
      per_page: 2
      items_path: items
      max_pages: 5
  - name: evil_next
    type: http
    connection: crm
    url: "/evil_link"
    description: Untrusted link redirect
    pagination:
      strategy: next_url
      max_pages: 3
"#,
        "config/tools.yaml",
    )
    .unwrap();

    let resolver = SecretResolver::new(ws.to_path_buf(), Some(ws));
    let redactor = SecretRedactor::new();
    let registry = ToolRegistry::new(ws.to_path_buf());
    registry.reload(ws, &tools_file, &resolver, &redactor).await;

    let (ok_out, sources) = registry
        .execute_with_sources("paged_items", &json!({}), &resolver, &redactor)
        .await;
    assert!(ok_out.is_ok(), "{ok_out:?}");
    let parsed: Value = serde_json::from_str(&ok_out.into_tool_content()).unwrap();
    assert_eq!(parsed["items"], json!([{"id": 1}, {"id": 2}, {"id": 3}]));
    assert_eq!(sources.len(), 2, "{sources:?}");

    let evil_out = registry
        .execute("evil_next", &json!({}), &resolver, &redactor)
        .await;
    assert!(
        matches!(&evil_out, ToolExecOutcome::Error(m) if m.contains("connection_host_mismatch")),
        "{evil_out:?}"
    );

    srv.abort();
}

#[tokio::test]
async fn files_connection_containment_symlinks_csv_xlsx_and_write() {
    let dir = TempDir::new().unwrap();
    let ws = dir.path().join("ws");
    let root = ws.join("data");
    let outside = dir.path().join("outside");
    std::fs::create_dir_all(ws.join("config")).unwrap();
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&outside).unwrap();

    std::fs::write(outside.join("secret.txt"), "top secret outside").unwrap();
    std::fs::write(root.join("sales.csv"), "region,amount\nus,100\neu,200\n").unwrap();
    write_minimal_xlsx(&root.join("report.xlsx"));
    std::fs::write(root.join("config.json"), r#"{"ok":true}"#).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.join("secret.txt"), root.join("link_out.txt")).unwrap();

    std::fs::write(
        ws.join("config/connections.yaml"),
        r#"connections:
  - name: docs
    kind: files
    root: ./data
    access: read
    include: ["*.csv", "*.xlsx", "*.json", "*.txt"]
  - name: outbox
    kind: files
    root: ./data
    access: read_write
"#,
    )
    .unwrap();

    let resolver = SecretResolver::new(ws.clone(), Some(&ws));
    let redactor = SecretRedactor::new();
    let registry = ToolRegistry::new(ws.clone());
    registry
        .reload(&ws, &load_tools_file(&ws).unwrap(), &resolver, &redactor)
        .await;

    // Read-only connection does NOT expose docs.write
    let names = registry.registered_names().await;
    assert!(names.contains("docs.list"));
    assert!(names.contains("docs.read"));
    assert!(!names.contains("docs.write"));
    assert!(names.contains("outbox.write"));
    assert!(registry.approval_gated_names().await.contains("outbox.write"));

    // Traversal and symlink escape rejected cleanly
    let trav = registry
        .execute("docs.read", &json!({ "path": "../outside/secret.txt" }), &resolver, &redactor)
        .await;
    assert!(
        matches!(&trav, ToolExecOutcome::Error(m) if m.starts_with("path_outside_root:")),
        "{trav:?}"
    );

    #[cfg(unix)]
    {
        let sym = registry
            .execute("docs.read", &json!({ "path": "link_out.txt" }), &resolver, &redactor)
            .await;
        assert!(
            matches!(&sym, ToolExecOutcome::Error(m) if m.starts_with("path_outside_root:")),
            "{sym:?}"
        );
    }

    // List excludes escaping symlink
    let list = registry.execute("docs.list", &json!({}), &resolver, &redactor).await;
    let list_json: Value = serde_json::from_str(&list.into_tool_content()).unwrap();
    let listed: Vec<_> = list_json["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["path"].as_str().unwrap())
        .collect();
    assert!(!listed.contains(&"link_out.txt"));
    assert!(listed.contains(&"sales.csv"));

    // CSV structured read + file SourceRecord
    let (csv_out, csv_src) = registry
        .execute_with_sources("docs.read", &json!({ "path": "sales.csv" }), &resolver, &redactor)
        .await;
    let csv_val: Value = serde_json::from_str(&csv_out.into_tool_content()).unwrap();
    assert_eq!(csv_val["kind"], "table");
    assert_eq!(csv_val["row_count"], 2);
    assert_eq!(csv_src.len(), 1);
    assert_eq!(csv_src[0].kind, "file");
    assert_eq!(csv_src[0].connection.as_deref(), Some("docs"));
    assert_eq!(csv_src[0].path.as_deref(), Some("sales.csv"));
    assert_eq!(csv_src[0].sheet, None);
    assert!(!csv_src[0].retrieved_at.is_empty());

    // XLSX sheet selection + file SourceRecord sheet field
    let (xlsx_out, xlsx_src) = registry
        .execute_with_sources(
            "docs.read",
            &json!({ "path": "report.xlsx", "sheet": "Details" }),
            &resolver,
            &redactor,
        )
        .await;
    assert!(xlsx_out.is_ok(), "{xlsx_out:?}");
    let xlsx_val: Value = serde_json::from_str(&xlsx_out.into_tool_content()).unwrap();
    assert_eq!(xlsx_val["kind"], "table");
    assert_eq!(xlsx_val["sheet"], "Details");
    assert_eq!(xlsx_val["sheets"], json!(["Summary", "Details"]));
    assert_eq!(xlsx_val["rows"][0]["sku"], "A1");
    assert_eq!(xlsx_val["rows"][0]["qty"], 9);
    assert_eq!(xlsx_src.len(), 1);
    assert_eq!(xlsx_src[0].kind, "file");
    assert_eq!(xlsx_src[0].path.as_deref(), Some("report.xlsx"));
    assert_eq!(xlsx_src[0].sheet.as_deref(), Some("Details"));

    // Runtime tilde expansion resolves `~/...` against HOME without workspace prefixing
    let mut conns_with_tilde = load_connections_yaml(&ws).unwrap();
    let home_conn: ConnectionConfig = serde_yaml::from_str(
        "name: home_box\nkind: files\nroot: ~/__marklet_nonexistent_test_root__\n",
    )
    .unwrap();
    conns_with_tilde.connections.push(home_conn);
    std::fs::write(
        ws.join("config/connections.yaml"),
        serde_yaml::to_string(&conns_with_tilde).unwrap(),
    )
    .unwrap();
    let tilde_reg = ToolRegistry::new(ws.clone());
    tilde_reg
        .reload(&ws, &load_tools_file(&ws).unwrap(), &resolver, &redactor)
        .await;
    let home_err = tilde_reg
        .execute("home_box.list", &json!({}), &resolver, &redactor)
        .await;
    let home_dir = std::env::var("HOME").unwrap_or_default();
    if !home_dir.is_empty() {
        let msg = home_err.into_tool_content();
        assert!(msg.contains(&home_dir), "expected expanded HOME '{home_dir}' in: {msg}");
        assert!(!msg.contains("~/"), "{msg}");
    }

    // outbox.write works inside root and rejects escape
    let wr_ok = registry
        .execute("outbox.write", &json!({ "path": "sub/note.txt", "content": "hello" }), &resolver, &redactor)
        .await;
    assert!(wr_ok.is_ok(), "{wr_ok:?}");
    assert_eq!(std::fs::read_to_string(root.join("sub/note.txt")).unwrap(), "hello");

    let wr_bad = registry
        .execute("outbox.write", &json!({ "path": "../evil.txt", "content": "nope" }), &resolver, &redactor)
        .await;
    assert!(
        matches!(&wr_bad, ToolExecOutcome::Error(m) if m.starts_with("path_outside_root:")),
        "{wr_bad:?}"
    );
}

#[tokio::test]
async fn builtin_tools_and_web_fetch_allowlist_and_wire_names() {
    assert_eq!(sanitize_wire_tool_name("builtin.now"), "builtin__now");
    assert_eq!(sanitize_wire_tool_name("docs.read"), "docs__read");

    let (port, srv) = spawn_http_test_server(|_, path, _| {
        Box::pin(async move {
            if path == "/redir_blocked" {
                return (
                    307,
                    vec![("Location".into(), "http://blocked.example.com/secret".into())],
                    String::new(),
                );
            }
            (
                200,
                vec![("Content-Type".into(), "text/html; charset=utf-8".into())],
                "<html><head><title>Hello &amp; World</title></head><body><h1>Docs</h1><p>Read me</p><script>bad()</script></body></html>".to_string(),
            )
        })
    })
    .await;

    let dir = TempDir::new().unwrap();
    let ws = dir.path();
    std::fs::create_dir_all(ws.join("config")).unwrap();
    std::fs::write(
        ws.join("config/workspace.yaml"),
        "timezone: Asia/Tokyo\nweek_start: sunday\n",
    )
    .unwrap();
    let tools_file = parse_tools_yaml(
        &format!("sandbox_network:\n  allowed_hosts:\n    - 127.0.0.1:{port}\ntools: []\n"),
        "config/tools.yaml",
    )
    .unwrap();
    let resolver = SecretResolver::new(ws.to_path_buf(), Some(ws));
    let redactor = SecretRedactor::new();
    let registry = ToolRegistry::new(ws.to_path_buf());
    registry.reload(ws, &tools_file, &resolver, &redactor).await;

    // 1. builtin.now + §4.7.3 range keywords
    let now_out = registry
        .execute("builtin.now", &json!({}), &resolver, &redactor)
        .await;
    assert!(now_out.is_ok(), "{now_out:?}");
    let now_val: Value = serde_json::from_str(&now_out.into_tool_content()).unwrap();
    assert_eq!(now_val["timezone"], "Asia/Tokyo");
    assert_eq!(now_val["week_start"], "sunday");
    assert!(now_val["now"].as_str().unwrap().contains("[Asia/Tokyo]"));
    assert!(now_val["date"].as_str().is_some());
    assert!(now_val["weekday"].as_str().is_some());
    assert!(now_val.get("range").is_none());

    for kw in [
        "today",
        "yesterday",
        "this_week",
        "last_week",
        "this_month",
        "last_month",
        "this_quarter",
        "last_quarter",
        "this_year",
        "last_year",
        "last_7_days",
        "last_24_hours",
    ] {
        let r_out = registry
            .execute("builtin.now", &json!({ "range": kw }), &resolver, &redactor)
            .await;
        assert!(r_out.is_ok(), "{kw}: {r_out:?}");
        let r_val: Value = serde_json::from_str(&r_out.into_tool_content()).unwrap();
        assert_eq!(r_val["range"]["label"], kw);
        let start_zdt: jiff::ZonedDateTime = r_val["range"]["start"].as_str().unwrap().parse().unwrap();
        let end_zdt: jiff::ZonedDateTime = r_val["range"]["end"].as_str().unwrap().parse().unwrap();
        assert!(start_zdt < end_zdt, "{kw}: {start_zdt} !< {end_zdt}");
    }
    let bad_range = registry
        .execute("builtin.now", &json!({ "range": "last_999_days" }), &resolver, &redactor)
        .await;
    assert!(matches!(bad_range, ToolExecOutcome::ValidationError(_)), "{bad_range:?}");

    // 2. builtin.calc + timeout
    let calc_out = registry
        .execute(
            "builtin.calc",
            &json!({
                "expression": "price * qty * (1 - data.discount)",
                "data": { "price": 20, "qty": 3, "discount": 0.25 }
            }),
            &resolver,
            &redactor,
        )
        .await;
    assert!(calc_out.is_ok(), "{calc_out:?}");
    let calc_val: Value = serde_json::from_str(&calc_out.into_tool_content()).unwrap();
    assert_eq!(calc_val["value"], json!(45));

    let loop_out = registry
        .execute(
            "builtin.calc",
            &json!({ "expression": "(() => { while(true){} })()" }),
            &resolver,
            &redactor,
        )
        .await;
    assert!(!loop_out.is_ok());

    // 3. builtin.web_fetch allowlist + HTML->MD + redirect check + web SourceRecord
    let (wf_ok, wf_src) = registry
        .execute_with_sources(
            "builtin.web_fetch",
            &json!({ "url": format!("http://127.0.0.1:{port}/page") }),
            &resolver,
            &redactor,
        )
        .await;
    assert!(wf_ok.is_ok(), "{wf_ok:?}");
    let wf_val: Value = serde_json::from_str(&wf_ok.into_tool_content()).unwrap();
    assert_eq!(wf_val["title"], "Hello & World");
    assert!(wf_val["markdown"].as_str().unwrap().contains("# Docs"));
    assert!(!wf_val["markdown"].as_str().unwrap().contains("bad()"));
    assert_eq!(wf_src.len(), 1);
    assert_eq!(wf_src[0].kind, "web");
    assert_eq!(wf_src[0].title.as_deref(), Some("Hello & World"));
    assert!(wf_src[0].url.as_deref().unwrap().ends_with("/page"));
    assert!(!wf_src[0].retrieved_at.is_empty());

    let wf_blocked = registry
        .execute(
            "builtin.web_fetch",
            &json!({ "url": "https://not-allowed.example.com/x" }),
            &resolver,
            &redactor,
        )
        .await;
    assert!(
        matches!(&wf_blocked, ToolExecOutcome::Error(m) if m.starts_with("web_fetch_host_not_allowed:")),
        "{wf_blocked:?}"
    );

    let wf_redir = registry
        .execute(
            "builtin.web_fetch",
            &json!({ "url": format!("http://127.0.0.1:{port}/redir_blocked") }),
            &resolver,
            &redactor,
        )
        .await;
    assert!(
        matches!(&wf_redir, ToolExecOutcome::Error(m) if m.starts_with("web_fetch_host_not_allowed:")),
        "{wf_redir:?}"
    );

    // 4. builtin.render_table + max_rows default 50 and explicit cap
    let tbl_out = registry
        .execute(
            "builtin.render_table",
            &json!({ "rows": [{ "a": "x|y", "b": 1 }] }),
            &resolver,
            &redactor,
        )
        .await;
    let tbl_val: Value = serde_json::from_str(&tbl_out.into_tool_content()).unwrap();
    assert!(tbl_val["markdown"].as_str().unwrap().contains("x\\|y"));
    assert_eq!(tbl_val["truncated"], false);

    let many_rows: Vec<Value> = (0..55).map(|i| json!({ "idx": i })).collect();
    let tbl_cap = registry
        .execute(
            "builtin.render_table",
            &json!({ "rows": many_rows }),
            &resolver,
            &redactor,
        )
        .await;
    let cap_val: Value = serde_json::from_str(&tbl_cap.into_tool_content()).unwrap();
    assert_eq!(cap_val["truncated"], true);
    assert_eq!(cap_val["markdown"].as_str().unwrap().lines().count(), 52);

    let tbl_small = registry
        .execute(
            "builtin.render_table",
            &json!({ "rows": [{ "i": 1 }, { "i": 2 }, { "i": 3 }], "max_rows": 2 }),
            &resolver,
            &redactor,
        )
        .await;
    let small_val: Value = serde_json::from_str(&tbl_small.into_tool_content()).unwrap();
    assert_eq!(small_val["truncated"], true);
    assert_eq!(small_val["markdown"].as_str().unwrap().lines().count(), 4);

    srv.abort();
}

#[tokio::test]
async fn deterministic_source_ids_under_foreach_concurrency_4_and_meta_sources() {
    let (port, srv) = spawn_http_test_server(|_, path, _| {
        Box::pin(async move {
            let idx = path
                .rsplit('/')
                .next()
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(3);
            let delay = match idx {
                0 => 90,
                1 => 45,
                2 => 15,
                _ => 5,
            };
            tokio::time::sleep(Duration::from_millis(delay)).await;
            (200, vec![], format!("item_{idx}_body"))
        })
    })
    .await;

    let (home, ws_dir, store, ws) = setup_ws().await;
    std::fs::write(
        ws_dir.join("config/connections.yaml"),
        format!(
            "connections:\n  - name: api\n    kind: http\n    base_url: http://127.0.0.1:{port}\n"
        ),
    )
    .unwrap();
    std::fs::write(ws_dir.join("config/tools.yaml"), "tools: []\n").unwrap();

    let wf_md = r#"---
name: source_order
model: mock-fast
steps:
  - id: search
    type: tool
    tool: api.request
    foreach: "{{input.ids}}"
    concurrency: 4
    args:
      path: "/item/{{item}}"
  - id: report
    type: tool
    tool: builtin.render_table
    args:
      rows:
        - list: "{{#each steps.search.meta.sources}}[{{this.id}}] {{this.url}};{{/each}}"
    terminal: true
---
"#;

    let (run, steps) = run_wf(
        &home,
        &ws_dir,
        &store,
        &ws,
        wf_md,
        json!({ "ids": [0, 1, 2, 3] }),
    )
    .await;
    assert_eq!(run.status, RunStatus::Completed, "{:?}", run.error);

    let search_step = steps.iter().find(|s| s.step_id == "search").unwrap();
    let recorded_pairs: Vec<(String, String)> = search_step
        .tool_calls
        .iter()
        .flat_map(|tc| tc.sources.iter())
        .map(|s| (s.id.clone(), s.url.clone().unwrap_or_default()))
        .collect();
    assert_eq!(recorded_pairs.len(), 4);
    assert_eq!(recorded_pairs[0].0, "S1");
    assert!(recorded_pairs[0].1.ends_with("/item/0"), "{recorded_pairs:?}");
    assert_eq!(recorded_pairs[1].0, "S2");
    assert!(recorded_pairs[1].1.ends_with("/item/1"));
    assert_eq!(recorded_pairs[2].0, "S3");
    assert!(recorded_pairs[2].1.ends_with("/item/2"));
    assert_eq!(recorded_pairs[3].0, "S4");
    assert!(recorded_pairs[3].1.ends_with("/item/3"));

    // Check aggregated output JSON source_ids were rewritten consistently too
    let items_arr = search_step.output_json.as_ref().unwrap()["items"]
        .as_array()
        .unwrap();
    assert_eq!(items_arr[0]["output"]["source_id"], "S1");
    assert_eq!(items_arr[1]["output"]["source_id"], "S2");
    assert_eq!(items_arr[2]["output"]["source_id"], "S3");
    assert_eq!(items_arr[3]["output"]["source_id"], "S4");

    // Check {{steps.search.meta.sources}} rendered S1..S4 in report step
    let final_out = run.final_output.unwrap();
    assert!(final_out.contains("[S1]"), "{final_out}");
    assert!(final_out.contains(&format!("[S4] http://127.0.0.1:{port}/item/3")), "{final_out}");

    srv.abort();
}

#[tokio::test]
async fn test_sandbox_honors_readonly_builtins_vs_write_connection() {
    let (home, ws_dir, store, ws) = setup_ws().await;
    std::fs::create_dir_all(ws_dir.join("files")).unwrap();
    std::fs::write(
        ws_dir.join("config/connections.yaml"),
        r#"connections:
  - name: box
    kind: files
    root: ./files
    access: read_write
"#,
    )
    .unwrap();
    std::fs::write(ws_dir.join("config/tools.yaml"), "tools: []\n").unwrap();

    let resolver = Arc::new(SecretResolver::new(home.path().to_path_buf(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(ToolRegistry::new(ws_dir.clone()));
    registry
        .reload(&ws_dir, &load_tools_file(&ws_dir).unwrap(), &resolver, &redactor)
        .await;
    let models = load_models_for_workspace(home.path(), Some(&ws_dir)).unwrap();
    let (events_tx, _) = broadcast::channel(32);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));

    let ro_wf = parse_workflow_markdown(
        r#"---
name: ro_sandbox
model: mock-fast
steps:
  - id: calc
    type: tool
    tool: builtin.calc
    args:
      expression: "2 + 3"
    terminal: true
---
"#,
    )
    .unwrap();
    let sb_ro = Arc::new(TestSandbox::new(
        &WorkflowTestCase {
            name: "ro_case".to_string(),
            description: None,
            conversation: None,
            input: json!({}),
            allow_real: vec!["builtin.*".to_string()],
            allow_real_llm: false,
            checkpoints: Vec::new(),
            fixtures: Default::default(),
            mocks: Default::default(),
            expect: Default::default(),
        },
        store.clone(),
    ));
    let ro_run = execute_workflow_run_in_sandbox(
        ExecuteRunParams {
            trace_id: "trc_sb_ro".to_string(),
            session_id: "sess_sb".to_string(),
            workspace: ws.clone(),
            workflow: ro_wf,
            input: json!({}),
            source: "test".to_string(),
            models: models.clone(),
            default_model: Some("mock-fast".to_string()),
            registry: registry.clone(),
            resolver: resolver.clone(),
            redactor: redactor.clone(),
            store: store.clone(),
            approval_broker: broker.clone(),
            events_tx: events_tx.clone(),
            approval_timeout_ms: 5_000,
            cancel_token: None,
            depth: 0,
            parent_trace_id: None,
            actor: None,
            conversation_key: None,
        },
        None,
        sb_ro,
    )
    .await
    .unwrap();
    assert_eq!(ro_run.status, RunStatus::Completed, "{:?}", ro_run.error);
    assert!(ro_run.final_output.unwrap().contains('5'));

    // box.write has require_approval: true -> unmocked_side_effect_tool in TestSandbox
    let wr_wf = parse_workflow_markdown(
        r#"---
name: wr_sandbox
model: mock-fast
steps:
  - id: wr
    type: tool
    tool: box.write
    args:
      path: "a.txt"
      content: "hi"
    terminal: true
---
"#,
    )
    .unwrap();
    let sb_wr = Arc::new(TestSandbox::new(
        &WorkflowTestCase {
            name: "wr_case".to_string(),
            description: None,
            conversation: None,
            input: json!({}),
            allow_real: vec!["box.write".to_string()],
            allow_real_llm: false,
            checkpoints: Vec::new(),
            fixtures: Default::default(),
            mocks: Default::default(),
            expect: Default::default(),
        },
        store.clone(),
    ));
    let wr_run = execute_workflow_run_in_sandbox(
        ExecuteRunParams {
            trace_id: "trc_sb_wr".to_string(),
            session_id: "sess_sb".to_string(),
            workspace: ws,
            workflow: wr_wf,
            input: json!({}),
            source: "test".to_string(),
            models,
            default_model: Some("mock-fast".to_string()),
            registry,
            resolver,
            redactor,
            store,
            approval_broker: broker,
            events_tx,
            approval_timeout_ms: 5_000,
            cancel_token: None,
            depth: 0,
            parent_trace_id: None,
            actor: None,
            conversation_key: None,
        },
        None,
        sb_wr,
    )
    .await
    .unwrap();
    assert_eq!(wr_run.status, RunStatus::Failed);
    assert!(
        wr_run
            .error
            .as_deref()
            .unwrap_or("")
            .contains("unmocked_side_effect_tool"),
        "{:?}",
        wr_run.error
    );

    // Ensure builtin.* & box.* validate in workflow validation AND test assertion validation
    let known_tools = HashSet::from([
        "builtin.now".to_string(),
        "box.read".to_string(),
        "outbox.write".to_string(),
    ]);
    let approval_gated = HashSet::from(["outbox.write".to_string()]);
    let wf_check_opts = WorkflowValidationOptions {
        registered_tools: Some(&known_tools),
        ..Default::default()
    };
    let wf_ok = parse_workflow_markdown(
        "---\nname: ok\nmodel: mock-fast\ntools: [builtin.*, box.*]\nsteps:\n  - id: s\n    type: llm\n    terminal: true\n---\n## s\nhi\n",
    )
    .unwrap();
    let wf_diags = validate_workflow_with_options(&wf_ok, &wf_check_opts);
    assert!(
        wf_diags.iter().all(|d| d.severity != DiagnosticSeverity::Error),
        "{wf_diags:?}"
    );

    let wf_contracts = std::collections::HashMap::from([("ok".to_string(), wf_ok)]);
    let test_ctx = TestValidationContext {
        registered_tools: &known_tools,
        approval_gated_tools: &approval_gated,
        side_effect_tools: &approval_gated,
        configured_mcp_servers: &HashSet::new(),
        available_workflows: &HashSet::from(["ok".to_string()]),
        workflow_contracts: &wf_contracts,
    };
    let discovered_ok = DiscoveredTestFile {
        file_name: "ok.test.yaml".to_string(),
        path: ws_dir.join("tests/ok.test.yaml"),
        stem: "ok".to_string(),
        target_workflow: "ok".to_string(),
        parsed: Ok(WorkflowTestFile {
            workflow: Some("ok".to_string()),
            cases: vec![WorkflowTestCase {
                name: "wildcards".to_string(),
                description: None,
                conversation: None,
                input: json!({}),
                allow_real: vec!["builtin.*".to_string(), "box.*".to_string()],
                allow_real_llm: false,
                checkpoints: Vec::new(),
                fixtures: Default::default(),
                mocks: Default::default(),
                expect: Default::default(),
            }],
        }),
    };
    let t_diags_ok = validate_test_file_with_context(&discovered_ok, &test_ctx);
    assert!(t_diags_ok.is_empty(), "{t_diags_ok:?}");

    let discovered_bad = DiscoveredTestFile {
        file_name: "bad.test.yaml".to_string(),
        path: ws_dir.join("tests/bad.test.yaml"),
        stem: "bad".to_string(),
        target_workflow: "ok".to_string(),
        parsed: Ok(WorkflowTestFile {
            workflow: Some("ok".to_string()),
            cases: vec![WorkflowTestCase {
                name: "bad_allow_real".to_string(),
                description: None,
                conversation: None,
                input: json!({}),
                allow_real: vec!["outbox.*".to_string(), "ghost.*".to_string()],
                allow_real_llm: false,
                checkpoints: Vec::new(),
                fixtures: Default::default(),
                mocks: Default::default(),
                expect: Default::default(),
            }],
        }),
    };
    let t_diags_bad = validate_test_file_with_context(&discovered_bad, &test_ctx);
    assert!(
        t_diags_bad.iter().any(|d| d.code == "ALLOW_REAL_SIDE_EFFECT"),
        "{t_diags_bad:?}"
    );
    assert!(
        t_diags_bad.iter().any(|d| d.code == "TEST_UNKNOWN_TOOL"),
        "{t_diags_bad:?}"
    );
}

#[tokio::test]
async fn parallel_group_assigns_deterministic_source_ids() {
    let (port, srv) = spawn_http_test_server(|_, path, _| {
        Box::pin(async move {
            let delay = if path.contains("slow") { 80 } else { 5 };
            tokio::time::sleep(Duration::from_millis(delay)).await;
            (200, vec![], format!("ok:{path}"))
        })
    })
    .await;

    let (home, ws_dir, store, ws) = setup_ws().await;
    std::fs::write(
        ws_dir.join("config/connections.yaml"),
        format!("connections:\n  - name: api\n    kind: http\n    base_url: http://127.0.0.1:{port}\n"),
    )
    .unwrap();
    std::fs::write(ws_dir.join("config/tools.yaml"), "tools: []\n").unwrap();

    let wf_md = r#"---
name: pg_sources
model: mock-fast
steps:
  - id: branch_slow
    type: tool
    tool: api.request
    parallel: g
    args:
      path: "/slow"
  - id: branch_fast
    type: tool
    tool: api.request
    parallel: g
    args:
      path: "/fast"
  - id: done
    type: llm
    terminal: true
---
## done
s1={{steps.branch_slow.meta.sources}} s2={{steps.branch_fast.meta.sources}}
"#;

    let (run, steps) = run_wf(&home, &ws_dir, &store, &ws, wf_md, json!({})).await;
    assert_eq!(run.status, RunStatus::Completed, "{:?}", run.error);

    let slow_step = steps.iter().find(|s| s.step_id == "branch_slow").unwrap();
    let fast_step = steps.iter().find(|s| s.step_id == "branch_fast").unwrap();
    assert_eq!(slow_step.tool_calls[0].sources[0].id, "S1");
    assert_eq!(fast_step.tool_calls[0].sources[0].id, "S2");
    assert_eq!(slow_step.output_json.as_ref().unwrap()["source_id"], "S1");
    assert_eq!(fast_step.output_json.as_ref().unwrap()["source_id"], "S2");

    srv.abort();
}

#[tokio::test]
async fn builtin_kv_and_notify_work_in_workflows_and_sandboxes() {
    let (home, ws_dir, store, ws) = setup_ws().await;
    let resolver = Arc::new(SecretResolver::new(home.path().to_path_buf(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    redactor.register("top_secret_token");

    let tools_file = load_tools_file(&ws_dir).unwrap();
    let registry = Arc::new(ToolRegistry::new(ws_dir.clone()));
    registry.attach_store(ws.id.clone(), store.clone()).await;
    registry.attach_marklet_home(home.path().to_path_buf()).await;
    registry.reload(&ws_dir, &tools_file, &resolver, &redactor).await;

    // 1. Direct builtin.kv set / get / dedup / delete / validation
    let set_missing_ttl = registry
        .execute(
            "builtin.kv",
            &json!({ "op": "set", "key": "k1", "value": 1 }),
            &resolver,
            &redactor,
        )
        .await;
    assert!(
        matches!(set_missing_ttl, ToolExecOutcome::ValidationError(_)),
        "{set_missing_ttl:?}"
    );

    let set_ok = registry
        .execute(
            "builtin.kv",
            &json!({ "op": "set", "key": "issues_snap", "value": { "count": 42 }, "ttl": "1h" }),
            &resolver,
            &redactor,
        )
        .await;
    assert!(set_ok.is_ok(), "{set_ok:?}");
    let set_val: Value = serde_json::from_str(&set_ok.into_tool_content()).unwrap();
    assert_eq!(set_val["stored"], json!(true));

    let get_ok = registry
        .execute(
            "builtin.kv",
            &json!({ "op": "get", "key": "issues_snap" }),
            &resolver,
            &redactor,
        )
        .await;
    assert!(get_ok.is_ok(), "{get_ok:?}");
    let get_val: Value = serde_json::from_str(&get_ok.into_tool_content()).unwrap();
    assert_eq!(get_val["found"], json!(true));
    assert_eq!(get_val["value"], json!({ "count": 42 }));

    let dedup_1 = registry
        .execute(
            "builtin.kv",
            &json!({ "op": "dedup", "key": "issue:99", "ttl": "24h" }),
            &resolver,
            &redactor,
        )
        .await;
    let d1: Value = serde_json::from_str(&dedup_1.into_tool_content()).unwrap();
    assert_eq!(d1["is_new"], json!(true));
    assert_eq!(d1["duplicate"], json!(false));

    let dedup_2 = registry
        .execute(
            "builtin.kv",
            &json!({ "op": "dedup", "key": "issue:99", "ttl": "24h" }),
            &resolver,
            &redactor,
        )
        .await;
    let d2: Value = serde_json::from_str(&dedup_2.into_tool_content()).unwrap();
    assert_eq!(d2["is_new"], json!(false));
    assert_eq!(d2["duplicate"], json!(true));

    let del_ok = registry
        .execute(
            "builtin.kv",
            &json!({ "op": "delete", "key": "issues_snap" }),
            &resolver,
            &redactor,
        )
        .await;
    let del_val: Value = serde_json::from_str(&del_ok.into_tool_content()).unwrap();
    assert_eq!(del_val["deleted"], json!(true));

    let get_after = registry
        .execute(
            "builtin.kv",
            &json!({ "op": "get", "key": "issues_snap" }),
            &resolver,
            &redactor,
        )
        .await;
    let get_after_val: Value = serde_json::from_str(&get_after.into_tool_content()).unwrap();
    assert_eq!(get_after_val["found"], json!(false));
    assert_eq!(get_after_val["value"], Value::Null);

    // 2. builtin.notify dry-run, secret redaction & empty validation
    let empty_notify = registry
        .execute(
            "builtin.notify",
            &json!({ "message": "   " }),
            &resolver,
            &redactor,
        )
        .await;
    assert!(
        matches!(empty_notify, ToolExecOutcome::ValidationError(_)),
        "{empty_notify:?}"
    );

    unsafe { std::env::set_var("MARKLET_NOTIFY_DRY_RUN", "1") };
    let notify_out = registry
        .execute(
            "builtin.notify",
            &json!({
                "title": "Alert top_secret_token",
                "subtitle": "zedis#311",
                "message": "Token leaked: top_secret_token"
            }),
            &resolver,
            &redactor,
        )
        .await;
    unsafe { std::env::remove_var("MARKLET_NOTIFY_DRY_RUN") };
    assert!(notify_out.is_ok(), "{notify_out:?}");
    let nv: Value = serde_json::from_str(&notify_out.into_tool_content()).unwrap();
    assert_eq!(nv["sent"], json!(true));
    assert_eq!(nv["dry_run"], json!(true));
    assert_eq!(nv["transport"], json!("dry_run"));
    assert!(!nv["title"].as_str().unwrap().contains("top_secret_token"));
    assert!(!nv["message"].as_str().unwrap().contains("top_secret_token"));

    // 3. TestSandbox isolation with fixtures.kv + scriptless workflow using builtin.kv + builtin.notify
    let wf_md = r#"---
name: scriptless_notify
model: mock-fast
steps:
  - id: read_seed
    type: tool
    tool: builtin.kv
    args:
      op: get
      key: seeded_flag
  - id: dedup_evt
    type: tool
    tool: builtin.kv
    args:
      op: dedup
      key: sandbox_only_key
      ttl: 1h
  - id: send_alert
    type: tool
    tool: builtin.notify
    args:
      title: "New Issue"
      message: "seed={{steps.read_seed.output.value}} new={{steps.dedup_evt.output.is_new}}"
  - id: done
    type: end
---
## done
{{steps.send_alert.output.message}}
"#;
    let wf = parse_workflow_markdown(wf_md).unwrap();
    let models = load_models_for_workspace(home.path(), Some(&ws_dir)).unwrap();
    registry.attach_models(models.clone()).await;

    let test_yaml = r#"
name: scriptless_notify_case
allow_real: ["builtin.*"]
fixtures:
  kv:
    "workspace:seeded_flag": "ready"
"#;
    let case: WorkflowTestCase = serde_yaml::from_str(test_yaml).unwrap();
    assert_eq!(case.fixtures.kv.get("workspace:seeded_flag"), Some(&json!("ready")));
    let sandbox = Arc::new(TestSandbox::new(&case, store.clone()));

    let (tx, _rx) = broadcast::channel(64);
    let params = ExecuteRunParams {
        trace_id: "trc_builtin_kv_notify".to_string(),
        session_id: "sess_builtin_kv_notify".to_string(),
        workspace: ws.clone(),
        workflow: wf,
        input: json!({}),
        source: "test".to_string(),
        models,
        default_model: Some("mock-fast".to_string()),
        registry: registry.clone(),
        resolver,
        redactor,
        store: store.clone(),
        approval_broker: Arc::new(ApprovalBroker::new(tx.clone(), store.clone())),
        events_tx: tx,
        approval_timeout_ms: 5_000,
        cancel_token: None,
        depth: 0,
        parent_trace_id: None,
        actor: None,
        conversation_key: None,
    };
    let run = execute_workflow_run_in_sandbox(params, None, sandbox)
        .await
        .unwrap();
    assert_eq!(run.status, RunStatus::Completed, "{:?}", run.error);
    assert_eq!(run.final_output.as_deref(), Some("seed=ready new=true"));

    // Confirm TestSandbox writes did NOT leak into persistent store
    let persisted = store
        .kv_get_scoped(
            &ws.id,
            "builtin.kv",
            marklet_core::store::turso::tool_kv::KvScope::Workspace,
            "sandbox_only_key",
        )
        .await
        .unwrap();
    assert_eq!(persisted, None);
}

fn build_minimal_pdf_bytes(text: Option<&str>) -> Vec<u8> {
    let stream_body = match text {
        Some(t) => format!("BT\n/F1 12 Tf\n72 720 Td\n({t}) Tj\nET\n"),
        None => String::new(),
    };
    let objects = [
        "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_string(),
        "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_string(),
        "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>\nendobj\n".to_string(),
        "4 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n".to_string(),
        format!(
            "5 0 obj\n<< /Length {} >>\nstream\n{}endstream\nendobj\n",
            stream_body.len(),
            stream_body
        ),
    ];

    let mut pdf = Vec::new();
    pdf.extend_from_slice(b"%PDF-1.4\n");
    let mut offsets = Vec::with_capacity(objects.len());
    for obj in &objects {
        offsets.push(pdf.len());
        pdf.extend_from_slice(obj.as_bytes());
    }
    let xref_offset = pdf.len();
    pdf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
    for off in offsets {
        pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    pdf
}

#[tokio::test]
async fn files_connection_pdf_append_move_delete_and_ts_sandbox() {
    let dir = TempDir::new().unwrap();
    let home = dir.path().join("home");
    let ws = dir.path().join("ws");
    let root = ws.join("data");
    let outside = dir.path().join("outside");
    std::fs::create_dir_all(home.join("config")).unwrap();
    std::fs::create_dir_all(ws.join("config")).unwrap();
    std::fs::create_dir_all(ws.join("scripts")).unwrap();
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&outside).unwrap();

    std::fs::write(outside.join("secret.txt"), "top secret").unwrap();
    std::fs::write(root.join("valid.pdf"), build_minimal_pdf_bytes(Some("Hello Marklet PDF"))).unwrap();
    std::fs::write(root.join("scanned.pdf"), build_minimal_pdf_bytes(None)).unwrap();
    std::fs::write(root.join("broken.pdf"), b"%PDF-1.4\nnot valid xref").unwrap();

    std::fs::write(
        ws.join("config/connections.yaml"),
        r#"connections:
  - name: ro_docs
    kind: files
    root: ./data
    access: read
  - name: notes
    kind: files
    root: ./data
    access: read_write
    max_file_bytes: 2048
    require_approval_writes: false
  - name: unprotected
    kind: files
    root: ./data
    access: read_write
    require_approval_writes: false
    allow_unapproved_delete: true
  - name: bad_http
    kind: http
    base_url: "https://example.com"
    allow_unapproved_delete: true
"#,
    )
    .unwrap();

    let conns = load_connections_yaml(&ws).unwrap();
    let diags = validate_connections_diagnostics(&conns, &ws, &BTreeSet::new());
    assert!(
        diags.iter().any(|d| {
            d.connection_name == "bad_http"
                && d.severity == DiagnosticSeverity::Error
                && d.code == "INVALID_CONNECTION"
        }),
        "{diags:?}"
    );
    assert!(
        diags.iter().any(|d| {
            d.connection_name == "unprotected"
                && d.severity == DiagnosticSeverity::Warning
                && d.code == "UNAPPROVED_DELETE_ENABLED"
        }),
        "{diags:?}"
    );

    // Strip bad_http before running registry tests
    std::fs::write(
        ws.join("config/connections.yaml"),
        r#"connections:
  - name: ro_docs
    kind: files
    root: ./data
    access: read
  - name: notes
    kind: files
    root: ./data
    access: read_write
    max_file_bytes: 2048
    require_approval_writes: false
  - name: unprotected
    kind: files
    root: ./data
    access: read_write
    require_approval_writes: false
    allow_unapproved_delete: true
"#,
    )
    .unwrap();

    std::fs::write(
        ws.join("scripts/files_ops.ts"),
        r#"export default async function(input: { mode: string }, ctx: any) {
  const fs = ctx.conn("notes");
  if (input.mode === "pdf") {
    return await fs.read("valid.pdf");
  }
  if (input.mode === "append_and_move") {
    const a = await fs.append("ts/log.txt", "alpha");
    const b = await fs.append("ts/log.txt", "beta");
    const m = await fs.move("ts/log.txt", "ts/moved.txt");
    return { a, b, m };
  }
  if (input.mode === "delete") {
    return await fs.delete("ts/moved.txt");
  }
  return null;
}
"#,
    )
    .unwrap();

    std::fs::write(
        ws.join("config/tools.yaml"),
        r#"tools:
  - name: ts_files_unapproved
    type: ts
    runtime: sandbox
    connections: ["notes"]
    require_approval: false
    script: ./scripts/files_ops.ts
    description: TS files test without approval
    parameters:
      type: object
      properties:
        mode: { type: string }
      required: ["mode"]
  - name: ts_files_approved
    type: ts
    runtime: sandbox
    connections: ["notes"]
    require_approval: true
    script: ./scripts/files_ops.ts
    description: TS files test with approval
    parameters:
      type: object
      properties:
        mode: { type: string }
      required: ["mode"]
"#,
    )
    .unwrap();

    let resolver = SecretResolver::new(home.clone(), Some(&ws));
    let redactor = SecretRedactor::new();
    let store = Arc::new(TursoStore::open(&home.join("state.db")).await.unwrap());
    let registry = Arc::new(ToolRegistry::new(ws.clone()));
    registry
        .attach_store("ws_files_eval".to_string(), store.clone())
        .await;
    registry
        .reload(&ws, &load_tools_file(&ws).unwrap(), &resolver, &redactor)
        .await;

    // 1. Verify derived tool names, side-effect flags, and forced approval on delete
    let names = registry.registered_names().await;
    assert!(!names.contains("ro_docs.append"));
    assert!(!names.contains("ro_docs.move"));
    assert!(!names.contains("ro_docs.delete"));
    assert!(names.contains("notes.append"));
    assert!(names.contains("notes.move"));
    assert!(names.contains("notes.delete"));
    let gated = registry.approval_gated_names().await;
    assert!(!gated.contains("notes.write"));
    assert!(!gated.contains("notes.append"));
    assert!(!gated.contains("notes.move"));
    assert!(gated.contains("notes.delete"), "delete must default to approval-gated");
    assert!(!gated.contains("unprotected.delete"));

    assert!(registry.is_side_effect_tool_call("notes.append", &json!({})).await);
    assert!(registry.is_side_effect_tool_call("notes.move", &json!({})).await);
    assert!(registry.is_side_effect_tool_call("notes.delete", &json!({})).await);
    assert!(registry.is_side_effect_tool_call("unprotected.delete", &json!({})).await);

    // 2. Verify PDF read (text, blank/scanned, corrupt)
    let (pdf_out, pdf_src) = registry
        .execute_with_sources("notes.read", &json!({ "path": "valid.pdf" }), &resolver, &redactor)
        .await;
    assert!(pdf_out.is_ok(), "{pdf_out:?}");
    let pdf_val: Value = serde_json::from_str(&pdf_out.into_tool_content()).unwrap();
    assert_eq!(pdf_val["kind"], "text");
    assert_eq!(pdf_val["format"], "pdf");
    assert_eq!(pdf_val["page_count"], 1);
    assert!(pdf_val["content"].as_str().unwrap().contains("Hello Marklet PDF"), "{pdf_val}");
    assert_eq!(pdf_src.len(), 1);
    assert_eq!(pdf_src[0].path.as_deref(), Some("valid.pdf"));

    let blank_out = registry
        .execute("notes.read", &json!({ "path": "scanned.pdf" }), &resolver, &redactor)
        .await;
    assert!(blank_out.is_ok(), "{blank_out:?}");
    let blank_val: Value = serde_json::from_str(&blank_out.into_tool_content()).unwrap();
    assert_eq!(blank_val["kind"], "text");
    assert_eq!(blank_val["format"], "pdf");
    assert_eq!(blank_val["page_count"], 1);
    assert_eq!(blank_val["content"], "");
    assert_eq!(blank_val["empty_text"], true);

    let broken_out = registry
        .execute("notes.read", &json!({ "path": "broken.pdf" }), &resolver, &redactor)
        .await;
    assert!(
        matches!(&broken_out, ToolExecOutcome::Error(m) if m.starts_with("pdf_read_error:")),
        "{broken_out:?}"
    );

    // 3. Verify files.append (create, ensure_newline, jsonl, size cap, traversal)
    let app1 = registry
        .execute("notes.append", &json!({ "path": "logs/journal.md", "content": "line 1" }), &resolver, &redactor)
        .await;
    assert!(app1.is_ok(), "{app1:?}");
    let app1_v: Value = serde_json::from_str(&app1.into_tool_content()).unwrap();
    assert_eq!(app1_v["created"], true);

    let app2 = registry
        .execute("notes.append", &json!({ "path": "logs/journal.md", "content": "line 2" }), &resolver, &redactor)
        .await;
    assert!(app2.is_ok(), "{app2:?}");
    assert_eq!(
        std::fs::read_to_string(root.join("logs/journal.md")).unwrap(),
        "line 1\nline 2"
    );

    let app3 = registry
        .execute(
            "notes.append",
            &json!({ "path": "logs/journal.md", "content": "!", "ensure_newline": false }),
            &resolver,
            &redactor,
        )
        .await;
    assert!(app3.is_ok(), "{app3:?}");
    assert_eq!(
        std::fs::read_to_string(root.join("logs/journal.md")).unwrap(),
        "line 1\nline 2!"
    );

    let j1 = registry
        .execute("notes.append", &json!({ "path": "events.jsonl", "content": { "ev": 1 } }), &resolver, &redactor)
        .await;
    assert!(j1.is_ok(), "{j1:?}");
    let j2 = registry
        .execute("notes.append", &json!({ "path": "events.jsonl", "content": { "ev": 2 } }), &resolver, &redactor)
        .await;
    assert!(j2.is_ok(), "{j2:?}");
    assert_eq!(
        std::fs::read_to_string(root.join("events.jsonl")).unwrap(),
        "{\"ev\":1}\n{\"ev\":2}\n"
    );

    let big_str = "x".repeat(3000);
    let too_big = registry
        .execute("notes.append", &json!({ "path": "logs/journal.md", "content": big_str }), &resolver, &redactor)
        .await;
    assert!(
        matches!(&too_big, ToolExecOutcome::Error(m) if m.starts_with("file_too_large:")),
        "{too_big:?}"
    );

    // 4. Verify files.move (move, overwrite guard, overwrite: true, containment)
    let mv1 = registry
        .execute("notes.move", &json!({ "from": "logs/journal.md", "to": "archive/2026.md" }), &resolver, &redactor)
        .await;
    assert!(mv1.is_ok(), "{mv1:?}");
    assert!(!root.join("logs/journal.md").exists());
    assert_eq!(
        std::fs::read_to_string(root.join("archive/2026.md")).unwrap(),
        "line 1\nline 2!"
    );

    let mv_conflict = registry
        .execute("notes.move", &json!({ "from": "events.jsonl", "to": "archive/2026.md" }), &resolver, &redactor)
        .await;
    assert!(
        matches!(&mv_conflict, ToolExecOutcome::Error(m) if m.starts_with("file_already_exists:")),
        "{mv_conflict:?}"
    );

    let mv_overwrite = registry
        .execute(
            "notes.move",
            &json!({ "from": "events.jsonl", "to": "archive/2026.md", "overwrite": true }),
            &resolver,
            &redactor,
        )
        .await;
    assert!(mv_overwrite.is_ok(), "{mv_overwrite:?}");
    let mv_ow_v: Value = serde_json::from_str(&mv_overwrite.into_tool_content()).unwrap();
    assert_eq!(mv_ow_v["overwritten"], true);

    let mv_esc = registry
        .execute("notes.move", &json!({ "from": "archive/2026.md", "to": "../escape.md" }), &resolver, &redactor)
        .await;
    assert!(
        matches!(&mv_esc, ToolExecOutcome::Error(m) if m.starts_with("path_outside_root:")),
        "{mv_esc:?}"
    );

    // 5. Verify files.delete
    let del_ok = registry
        .execute("notes.delete", &json!({ "path": "archive/2026.md" }), &resolver, &redactor)
        .await;
    assert!(del_ok.is_ok(), "{del_ok:?}");
    assert!(!root.join("archive/2026.md").exists());

    // 6. Verify .d.ts and TypeScript sandbox ctx.conn
    let dts = generate_marklet_env_dts();
    assert!(dts.contains("append("), "{dts}");
    assert!(dts.contains("move("), "{dts}");
    assert!(dts.contains("delete(path: string)"), "{dts}");

    let ts_pdf = registry
        .execute_tool_detailed("ts_files_unapproved", &json!({ "mode": "pdf" }), &resolver, &redactor, None)
        .await;
    assert!(ts_pdf.outcome.is_ok(), "{:?}", ts_pdf.outcome);
    let ts_pdf_v: Value = serde_json::from_str(&ts_pdf.outcome.into_tool_content()).unwrap();
    assert_eq!(ts_pdf_v["format"], "pdf");
    assert_eq!(ts_pdf_v["pageCount"], 1);

    let ts_rw = registry
        .execute_tool_detailed(
            "ts_files_unapproved",
            &json!({ "mode": "append_and_move" }),
            &resolver,
            &redactor,
            None,
        )
        .await;
    assert!(ts_rw.outcome.is_ok(), "{:?}", ts_rw.outcome);
    assert_eq!(std::fs::read_to_string(root.join("ts/moved.txt")).unwrap(), "alpha\nbeta");

    // Unapproved TS tool cannot invoke ctx.conn().delete without allow_unapproved_delete
    let ts_del_blocked = registry
        .execute_tool_detailed("ts_files_unapproved", &json!({ "mode": "delete" }), &resolver, &redactor, None)
        .await;
    assert!(!ts_del_blocked.outcome.is_ok());
    assert!(
        ts_del_blocked.outcome.into_tool_content().contains("delete_requires_approval"),
    );
    assert!(root.join("ts/moved.txt").exists());

    // Approved TS tool CAN delete
    let ts_del_ok = registry
        .execute_tool_detailed("ts_files_approved", &json!({ "mode": "delete" }), &resolver, &redactor, None)
        .await;
    assert!(ts_del_ok.outcome.is_ok(), "{:?}", ts_del_ok.outcome);
    assert!(!root.join("ts/moved.txt").exists());

    // 7. Verify EvalSandbox intercepts files.append / move / delete (and TS equivalents) without disk side effects
    let wf = parse_workflow_markdown(
        r#"---
name: eval_files_ops
tools: ["notes.*", "ts_files_unapproved"]
steps:
  - id: app
    type: tool
    tool: notes.append
    args: { path: "eval/a.txt", content: "hi" }
  - id: mv
    type: tool
    tool: notes.move
    args: { from: "valid.pdf", to: "eval/valid.pdf" }
  - id: del
    type: tool
    tool: notes.delete
    args: { path: "valid.pdf" }
  - id: ts_app
    type: tool
    tool: ts_files_unapproved
    args: { mode: "append_and_move" }
  - id: done
    type: end
---
## done
ok
"#,
    )
    .unwrap();
    let eval_case = EvalCase {
        id: "eval_files_case".to_string(),
        input: json!({}),
        actor: None,
        conversation: None,
        inputs: BTreeMap::new(),
        expect: EvalExpectation::default(),
    };
    let eval_sandbox = Arc::new(EvalSandbox::new(
        &eval_case,
        None,
        Arc::new(std::sync::atomic::AtomicU64::new(0)),
        None,
    ));
    let (tx, _rx) = broadcast::channel(64);
    let eval_params = ExecuteRunParams {
        trace_id: "trc_eval_files_ops".to_string(),
        session_id: "sess_eval_files_ops".to_string(),
        workspace: WorkspaceRecord {
            id: "ws_files_eval".to_string(),
            name: "ws".to_string(),
            path: ws.display().to_string(),
            created_at: chrono::Utc::now().to_rfc3339(),
        },
        workflow: wf,
        input: json!({}),
        source: "eval".to_string(),
        models: load_models_for_workspace(&home, Some(&ws)).unwrap(),
        default_model: None,
        registry: registry.clone(),
        resolver: Arc::new(resolver),
        redactor: Arc::new(redactor),
        store: store.clone(),
        approval_broker: Arc::new(ApprovalBroker::new(tx.clone(), store.clone())),
        events_tx: tx,
        approval_timeout_ms: 5_000,
        cancel_token: None,
        depth: 0,
        parent_trace_id: None,
        actor: None,
        conversation_key: None,
    };
    let eval_run = execute_workflow_run_in_eval_sandbox(eval_params, None, eval_sandbox.clone())
        .await
        .unwrap();
    assert_eq!(eval_run.status, RunStatus::Completed, "{:?}", eval_run.error);
    assert!(root.join("valid.pdf").exists(), "eval must not delete real files");
    assert!(!root.join("eval/a.txt").exists(), "eval must not create real files");
    assert!(!root.join("ts/moved.txt").exists(), "eval must not mutate via TS ctx.conn");
    let intercepted: Vec<String> = eval_sandbox
        .intercepted_calls()
        .into_iter()
        .map(|c| c.tool)
        .collect();
    assert!(intercepted.contains(&"notes.append".to_string()), "{intercepted:?}");
    assert!(intercepted.contains(&"notes.move".to_string()), "{intercepted:?}");
    assert!(intercepted.contains(&"notes.delete".to_string()), "{intercepted:?}");
}
