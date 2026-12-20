use std::collections::BTreeMap;
use std::fs;
use std::sync::Arc;

use marklet_core::config::connections::{load_connections_yaml, ConnectionsYamlFile};
use marklet_core::config::models::load_models_for_workspace;
use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
use marklet_core::config::tools::{
    parse_tools_yaml, validate_tools_diagnostics_with_connections,
    validate_tools_diagnostics_with_workspace, ToolConfig, ToolType, ToolsYamlFile, TsRuntime,
};
use marklet_core::config::workflow::{parse_workflow_markdown, DiagnosticSeverity};
use marklet_core::engine::approval::{ApprovalBroker, ApprovalDecision};
use marklet_core::engine::events::{RunOrigin, RunStatus};
use marklet_core::engine::runner::{
    execute_workflow_run_in_sandbox, execute_workflow_run_with_origin, ExecuteRunParams,
};
use marklet_core::registry::ts::{
    detect_ts_host_runtime, execute_ts_tool, execute_ts_tool_with_runtime_override,
};
use marklet_core::registry::ts_types::generate_marklet_env_dts;
use marklet_core::registry::ToolRegistry;
use marklet_core::store::turso::{TursoStore, WorkspaceRecord};
use marklet_core::testing::{TestFixtures, TestSandbox, WorkflowTestCase};
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

async fn setup_store(tmp: &TempDir) -> (Arc<TursoStore>, WorkspaceRecord) {
    let store = Arc::new(TursoStore::open(&tmp.path().join("state.db")).await.unwrap());
    let ws = WorkspaceRecord {
        id: "ws_5b".to_string(),
        name: "ws_5b".to_string(),
        path: tmp.path().to_str().unwrap().to_string(),
        created_at: "2026-12-03T00:00:00Z".to_string(),
    };
    store.upsert_workspace(&ws).await.unwrap();
    (store, ws)
}

fn make_ts_tool(name: &str, script: Option<&str>, code: Option<&str>) -> ToolConfig {
    let mut cfg = serde_yaml::from_str::<ToolConfig>(&format!(
        "name: {name}\ntype: ts\ndescription: test tool\n"
    ))
    .unwrap();
    cfg.script = script.map(str::to_string);
    cfg.code = code.map(str::to_string);
    cfg.runtime = Some(TsRuntime::Sandbox);
    cfg
}

#[test]
fn static_connection_and_sandbox_import_diagnostics() {
    let tmp = TempDir::new().unwrap();
    let ws = tmp.path();
    fs::create_dir_all(ws.join("config")).unwrap();
    fs::create_dir_all(ws.join("scripts/lib")).unwrap();
    fs::create_dir_all(ws.join("scripts/sub")).unwrap();

    fs::write(
        ws.join("scripts/lib/fmt.ts"),
        r#"export interface Unused { n: number }
export const PREFIX: string = "ok";
export function wrap(s: string): string { return `${PREFIX}:${s}`; }
"#,
    )
    .unwrap();
    fs::write(
        ws.join("scripts/sub/index.ts"),
        r#"import { wrap } from "../lib/fmt";
export function tag(v: string): string { return wrap(v); }
"#,
    )
    .unwrap();
    fs::write(
        ws.join("scripts/good.ts"),
        r#"import type { MarkletCtxLike } from "nonexistent-types-pkg";
import { tag, type DoesNotExistAtRuntime } from "./sub";
import * as time from "marklet:std/time";
export default async function (input: { name: string }, ctx: MarkletCtxLike) {
  return { out: tag(input.name), hasNow: typeof time.now === "function", run: ctx?.toolName ?? null };
}
"#,
    )
    .unwrap();
    fs::write(
        ws.join("scripts/cycle_a.ts"),
        r#"import { b } from "./cycle_b"; export const a: number = b + 1;"#,
    )
    .unwrap();
    fs::write(
        ws.join("scripts/cycle_b.ts"),
        r#"import { a } from "./cycle_a"; export const b: number = a + 1;"#,
    )
    .unwrap();
    fs::write(
        ws.join("scripts/escape.ts"),
        r#"import x from "../../outside"; export default async function () { return x; }"#,
    )
    .unwrap();
    fs::write(
        ws.join("scripts/missing_imp.ts"),
        r#"import { z } from "./does_not_exist"; export default async function () { return z; }"#,
    )
    .unwrap();
    fs::write(
        ws.join("scripts/bare_pkg.ts"),
        r#"import _ from "lodash"; export default async function () { return _; }"#,
    )
    .unwrap();
    fs::write(
        ws.join("scripts/bad_std.ts"),
        r#"import fs from "marklet:std/fs"; export default async function () { return fs; }"#,
    )
    .unwrap();

    fs::write(
        ws.join("config/connections.yaml"),
        r#"connections:
  - name: ro_db
    kind: sql
    access: read
    driver: sqlite
    url: sqlite:data.sqlite
  - name: rw_db
    kind: sql
    access: read_write
    driver: sqlite
    url: sqlite:data.sqlite
"#,
    )
    .unwrap();
    let conns: ConnectionsYamlFile = load_connections_yaml(ws).unwrap();

    let mut host_with_conn = make_ts_tool("host_conn", Some("scripts/good.ts"), None);
    host_with_conn.runtime = Some(TsRuntime::Host);
    host_with_conn.connections = vec!["ro_db".to_string()];

    let mut unknown_conn = make_ts_tool("unknown_conn", Some("scripts/good.ts"), None);
    unknown_conn.connections = vec!["nope".to_string()];

    let mut rw_no_approval = make_ts_tool("rw_no_app", Some("scripts/good.ts"), None);
    rw_no_approval.connections = vec!["rw_db".to_string()];
    rw_no_approval.require_approval = false;

    let tools = ToolsYamlFile {
        sandbox_network: Default::default(),
        tools: vec![
            make_ts_tool("good_rel", Some("scripts/good.ts"), None),
            make_ts_tool("cyc", Some("scripts/cycle_a.ts"), None),
            make_ts_tool("esc", Some("scripts/escape.ts"), None),
            make_ts_tool("miss", Some("scripts/missing_imp.ts"), None),
            make_ts_tool("bare", Some("scripts/bare_pkg.ts"), None),
            make_ts_tool("badstd", Some("scripts/bad_std.ts"), None),
            make_ts_tool(
                "inline_rel",
                None,
                Some(r#"import { a } from "./lib/fmt"; export default async function () { return a; }"#),
            ),
            host_with_conn,
            unknown_conn,
            rw_no_approval,
        ],
        mcp_servers: Vec::new(),
        a2a_peers: Vec::new(),
    };

    let diags = validate_tools_diagnostics_with_workspace(&tools, &conns, ws);
    let has_code = |tool: &str, code: &str, sev: DiagnosticSeverity| {
        diags
            .iter()
            .any(|d| d.tool_name == tool && d.code == code && d.severity == sev)
    };

    assert!(!diags.iter().any(|d| d.tool_name == "good_rel"), "{diags:?}");
    assert!(has_code("cyc", "SANDBOX_IMPORT_CYCLE", DiagnosticSeverity::Error));
    assert!(has_code("esc", "SANDBOX_IMPORT_OUTSIDE_WORKSPACE", DiagnosticSeverity::Error));
    assert!(has_code("miss", "SANDBOX_IMPORT_NOT_FOUND", DiagnosticSeverity::Error));
    assert!(has_code("bare", "SANDBOX_IMPORT_NOT_ALLOWED", DiagnosticSeverity::Error));
    assert!(has_code("badstd", "SANDBOX_IMPORT_NOT_ALLOWED", DiagnosticSeverity::Error));
    assert!(has_code("inline_rel", "INLINE_CODE_RELATIVE_IMPORT", DiagnosticSeverity::Error));
    assert!(!has_code("host_conn", "CONNECTIONS_ON_HOST_RUNTIME", DiagnosticSeverity::Error));
    assert!(has_code("unknown_conn", "UNKNOWN_CONNECTION", DiagnosticSeverity::Error));
    assert!(has_code(
        "rw_no_app",
        "WRITE_CONNECTION_WITHOUT_APPROVAL",
        DiagnosticSeverity::Warning
    ));

    let bare_diag = diags
        .iter()
        .find(|d| d.tool_name == "bare" && d.code == "SANDBOX_IMPORT_NOT_ALLOWED")
        .unwrap();
    assert!(bare_diag.message.contains("host"), "{}", bare_diag.message);

    // Non-TS tools cannot set `connections:`
    let mut non_ts = make_ts_tool("bash_conn", None, None);
    non_ts.tool_type = ToolType::Bash;
    non_ts.command = Some("echo hi".to_string());
    non_ts.connections = vec!["ro_db".to_string()];
    let nts_diags = validate_tools_diagnostics_with_connections(
        &ToolsYamlFile {
            sandbox_network: Default::default(),
            tools: vec![non_ts],
            mcp_servers: Vec::new(),
            a2a_peers: Vec::new(),
        },
        &conns,
    );
    assert!(
        nts_diags.iter().any(|d| d.code == "INVALID_TOOL_CONFIG"),
        "{nts_diags:?}"
    );
}

#[tokio::test]
async fn sandbox_relative_imports_diamond_exports_and_web_globals() {
    let tmp = TempDir::new().unwrap();
    let ws = tmp.path();
    fs::create_dir_all(ws.join("scripts/lib")).unwrap();

    fs::write(
        ws.join("scripts/lib/shared.ts"),
        r#"export const BASE: number = 10;"#,
    )
    .unwrap();
    fs::write(
        ws.join("scripts/lib/a.ts"),
        r#"import { BASE } from "./shared"; export const valA: number = BASE + 1;"#,
    )
    .unwrap();
    fs::write(
        ws.join("scripts/lib/b.ts"),
        r#"import { BASE } from "./shared"; export const valB: number = BASE + 2;"#,
    )
    .unwrap();
    fs::write(
        ws.join("scripts/lib/index.ts"),
        r#"export { valA } from "./a"; export * as bmod from "./b";"#,
    )
    .unwrap();
    fs::write(
        ws.join("scripts/entry.ts"),
        r#"
import type { NonExistent } from "missing-external-types";
import { valA, bmod } from "./lib";

export default async function () {
  const u = new URL("https://example.com/api?a=1");
  u.searchParams.set("b", "two words");

  const enc = new TextEncoder();
  const dec = new TextDecoder("utf-8", { fatal: true });
  const bytes = enc.encode("你好Marklet");
  const roundtrip = dec.decode(bytes);

  const b64 = btoa("hello");
  const decoded = atob(b64);

  const uuid = crypto.randomUUID();
  const buf = crypto.getRandomValues(new Uint8Array(8));

  const cyclic: any = { m: new Map([["k", 42]]), s: new Set([1, 2]) };
  cyclic.self = cyclic;
  const cloned = structuredClone(cyclic);

  const ac = new AbortController();
  let aborted = false;
  ac.signal.addEventListener("abort", () => { aborted = true; }, { once: true });
  ac.abort("stop");

  const order: string[] = [];
  queueMicrotask(() => order.push("micro"));
  await new Promise<void>((resolve) => {
    const tid = setTimeout(() => { order.push("should-cancel"); }, 50);
    clearTimeout(tid);
    setTimeout(() => { order.push("timer"); resolve(); }, 5);
  });

  return {
    diamond: valA + bmod.valB,
    href: u.href,
    roundtrip,
    decoded,
    uuidLen: uuid.length,
    randLen: buf.length,
    clonedMap: cloned.m.get("k"),
    cyclicOk: cloned.self === cloned,
    aborted,
    order,
  };
}
"#,
    )
    .unwrap();

    let cfg = make_ts_tool("globals_test", Some("scripts/entry.ts"), None);
    let resolver = SecretResolver::new(ws.to_path_buf(), Some(ws));
    let redactor = SecretRedactor::new();
    let res = execute_ts_tool(&cfg, &json!({}), ws, &resolver, &redactor).await;
    assert!(res.is_ok(), "{}", res.into_tool_content());
    let val: Value = serde_json::from_str(&res.into_tool_content()).unwrap();
    assert_eq!(val["diamond"], 23);
    assert_eq!(val["href"], "https://example.com/api?a=1&b=two%20words");
    assert_eq!(val["roundtrip"], "你好Marklet");
    assert_eq!(val["decoded"], "hello");
    assert_eq!(val["uuidLen"], 36);
    assert_eq!(val["randLen"], 8);
    assert_eq!(val["clonedMap"], 42);
    assert_eq!(val["cyclicOk"], true);
    assert_eq!(val["aborted"], true);
    assert_eq!(val["order"], json!(["micro", "timer"]));
}

#[tokio::test]
async fn marklet_std_modules_and_jiff_dst_zones() {
    let tmp = TempDir::new().unwrap();
    let ws = tmp.path();
    fs::create_dir_all(ws.join("config")).unwrap();
    fs::write(
        ws.join("config/workspace.yaml"),
        "timezone: Asia/Shanghai\nweek_start: monday\n",
    )
    .unwrap();

    let cfg = make_ts_tool(
        "std_all",
        None,
        Some(
            r#"
import * as time from "marklet:std/time";
import * as table from "marklet:std/table";
import * as csv from "marklet:std/csv";
import * as text from "marklet:std/text";
import * as cryptoLib from "marklet:std/crypto";
import * as schema from "marklet:std/schema";

export default async function () {
  const anchorSh = time.parse("2026-04-08 10:30", "Asia/Shanghai");
  const monRange = time.range("last_week", { tz: "Asia/Shanghai", weekStart: "monday", now: anchorSh });
  const sunRange = time.range("last_week", { tz: "Asia/Shanghai", weekStart: "sunday", now: anchorSh });

  const nySpring0 = time.parse("2026-03-08", "America/New_York");
  const nySpring1 = nySpring0.add({ days: 1 });
  const nyFall0 = time.parse("2026-11-01", "America/New_York");
  const nyFall1 = nyFall0.add("P1D");

  const defNow = time.now();

  const rows = [
    { dept: "eng", q: "Q1", rev: 100 },
    { dept: "eng", q: "Q2", rev: 250 },
    { dept: "sales", q: "Q1", rev: 80 },
  ];
  const agg = table.aggregate(rows, {
    by: ["dept"],
    metrics: { total: { op: "sum", field: "rev" }, cnt: { op: "count" } },
  });
  const sorted = table.sortBy(agg, { field: "total", order: "desc" });
  const md = table.toMarkdown(sorted);
  const piv = table.pivot(rows, { rowKey: "dept", colKey: "q", valueField: "rev" });

  const csvStr = csv.stringify([{ name: 'Alice, "A"', score: 9 }]);
  const parsedCsv = csv.parse(csvStr);

  const cjkTokens = text.estimateTokens("你好abcd");
  const chunks = text.chunk("abcdef", { maxChars: 4, overlap: 2 });
  const rendered = text.render("Hello {{user.name}} {{opt?}}", { user: { name: "Ada" } });

  const sig = cryptoLib.hmac("sha256", "key", "The quick brown fox jumps over the lazy dog");
  const sha = cryptoLib.sha256("abc");
  const b64 = cryptoLib.base64Decode(cryptoLib.base64Encode("你好!"));

  const okSchema = schema.validate({ type: "object", required: ["id"], properties: { id: { type: "number" } } }, { id: 1 });
  const badSchema = schema.validate({ type: "object", required: ["id"] }, {});

  return {
    monStart: monRange.start.format("%Y-%m-%d %H:%M"),
    monEnd: monRange.end.format("%Y-%m-%d %H:%M"),
    monWeekday: monRange.start.weekday,
    sunStart: sunRange.start.format("%Y-%m-%d %H:%M"),
    sunWeekday: sunRange.start.weekday,
    springHours: nySpring0.until(nySpring1, "hour").hours,
    fallHours: nyFall0.until(nyFall1).hours,
    defaultTz: defNow.timezone,
    topDept: sorted[0].dept,
    topTotal: sorted[0].total,
    mdHasPipe: md.includes("| eng |"),
    pivEngQ2: piv.find((r) => r.dept === "eng")?.Q2,
    csvCell: parsedCsv[0].name,
    cjkTokens,
    chunks,
    rendered,
    sigPrefix: sig.slice(0, 8),
    shaPrefix: sha.slice(0, 8),
    b64,
    okValid: okSchema.valid,
    badValid: badSchema.valid,
    badErrCount: badSchema.errors.length,
  };
}
"#,
        ),
    );

    let resolver = SecretResolver::new(ws.to_path_buf(), Some(ws));
    let redactor = SecretRedactor::new();
    let res = execute_ts_tool(&cfg, &json!({}), ws, &resolver, &redactor).await;
    assert!(res.is_ok(), "{}", res.into_tool_content());
    let val: Value = serde_json::from_str(&res.into_tool_content()).unwrap();

    assert_eq!(val["monStart"], "2026-03-30 00:00");
    assert_eq!(val["monEnd"], "2026-04-06 00:00");
    assert_eq!(val["monWeekday"], 1);
    assert_eq!(val["sunStart"], "2026-03-29 00:00");
    assert_eq!(val["sunWeekday"], 7);
    assert_eq!(val["springHours"], 23);
    assert_eq!(val["fallHours"], 25);
    assert_eq!(val["defaultTz"], "Asia/Shanghai");
    assert_eq!(val["topDept"], "eng");
    assert_eq!(val["topTotal"], 350);
    assert_eq!(val["mdHasPipe"], true);
    assert_eq!(val["pivEngQ2"], 250);
    assert_eq!(val["csvCell"], r#"Alice, "A""#);
    assert_eq!(val["cjkTokens"], 3);
    assert_eq!(val["chunks"], json!(["abcd", "cdef"]));
    assert_eq!(val["rendered"], "Hello Ada ");
    assert_eq!(val["sigPrefix"], "f7bc83f4");
    assert_eq!(val["shaPrefix"], "ba7816bf");
    assert_eq!(val["b64"], "你好!");
    assert_eq!(val["okValid"], true);
    assert_eq!(val["badValid"], false);
    assert_eq!(val["badErrCount"], 1);
}

#[tokio::test]
async fn ctx_conn_security_sources_and_kv_persistence_and_test_isolation() {
    let tmp = TempDir::new().unwrap();
    let ws = tmp.path();
    let (store, ws_rec) = setup_store(&tmp).await;
    fs::create_dir_all(ws.join("config")).unwrap();
    fs::create_dir_all(ws.join("docs")).unwrap();
    fs::write(ws.join("docs/hello.txt"), "hello world").unwrap();
    fs::write(
        ws.join("config/models.yaml"),
        "default: mock-fast\nmodels:\n  mock-fast:\n    provider: mock\n    model_id: mock-fast\n",
    )
    .unwrap();
    let outside_secret = tmp.path().join("outside_secret.txt");
    fs::write(&outside_secret, "TOP_SECRET").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside_secret, ws.join("docs/escape_link.txt")).unwrap();

    // Seed a SQLite file inside workspace
    let db_path = ws.join("app.sqlite");
    {
        let db = marklet_core::store::db::Builder::new_local(db_path.to_str().unwrap())
            .build()
            .await
            .unwrap();
        let conn = db.connect().unwrap();
        conn.execute("CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT)", ())
            .await
            .unwrap();
        conn.execute(
            "INSERT INTO items (id, name) VALUES (1, 'alpha'), (2, 'beta')",
            (),
        )
        .await
        .unwrap();
    }

    // Minimal local HTTP server
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf).await;
                let body = r#"{"pong":true}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes()).await;
                let _ = stream.shutdown().await;
            });
        }
    });

    fs::write(
        ws.join("config/connections.yaml"),
        format!(
            r#"connections:
  - name: ro_db
    kind: sql
    access: read
    driver: sqlite
    url: sqlite:app.sqlite
  - name: rw_db
    kind: sql
    access: read_write
    driver: sqlite
    url: sqlite:app.sqlite
  - name: api
    kind: http
    base_url: http://{addr}
  - name: docs
    kind: files
    access: read
    root: ./docs
"#
        ),
    )
    .unwrap();

    fs::write(
        ws.join("config/tools.yaml"),
        r#"tools:
  - name: undeclared_conn
    type: ts
    description: undeclared conn test
    code: |
      export default async function (_input, ctx) {
        return ctx.conn("ro_db");
      }
  - name: ro_sql_write
    type: ts
    description: ro sql write test
    connections: [ro_db]
    code: |
      export default async function (_input, ctx) {
        return await ctx.conn("ro_db").query("DELETE FROM items WHERE id = 1");
      }
  - name: path_escape
    type: ts
    description: path escape test
    connections: [docs]
    code: |
      export default async function (input: { path: string }, ctx) {
        return await ctx.conn("docs").read(input.path);
      }
  - name: rw_approved
    type: ts
    description: rw approved test
    connections: [rw_db]
    require_approval: true
    code: |
      export default async function (_input, ctx) {
        await ctx.conn("rw_db").query("INSERT INTO items (id, name) VALUES (3, 'gamma')");
        const sel = await ctx.conn("rw_db").query("SELECT id, name FROM items ORDER BY id");
        return { rowCount: sel.rowCount, sourceId: sel.sourceId, stepId: ctx.run.stepId, attempt: ctx.run.attempt };
      }
  - name: kv_and_conn
    type: ts
    description: kv and conn test
    connections: [ro_db, api, docs]
    code: |
      export default async function (input: { mode?: string }, ctx) {
        if (input.mode === "no_ttl") {
          await ctx.kv.set("k", 1);
          return {};
        }
        if (input.mode === "bad_ttl") {
          await ctx.kv.set("k", 1, { ttl: "31d" });
          return {};
        }
        const before = await ctx.kv.get("counter");
        const nextVal = (typeof before === "number" ? before : 0) + 1;
        await ctx.kv.set("counter", nextVal, { ttl: "1h" });

        const sqlRes = await ctx.conn("ro_db").query("SELECT name FROM items ORDER BY id");
        const httpRes = await ctx.conn("api").request({ method: "GET", path: "/ping" });
        const filesList = await ctx.conn("docs").list();
        const fileRead = await ctx.conn("docs").read("hello.txt");
        ctx.log("kv_next", nextVal);
        return {
          before,
          nextVal,
          sqlSource: sqlRes.sourceId,
          httpSource: httpRes.sourceId,
          httpPong: httpRes.json?.pong,
          fileSource: fileRead.sourceId,
          filesCount: filesList.length,
          runTz: ctx.run.timezone,
          testMode: ctx.run.testMode,
        };
      }
"#,
    )
    .unwrap();

    let tools_file = parse_tools_yaml(
        &fs::read_to_string(ws.join("config/tools.yaml")).unwrap(),
        "config/tools.yaml",
    )
    .unwrap();
    let resolver = Arc::new(SecretResolver::new(ws.to_path_buf(), Some(ws)));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(ToolRegistry::new(ws.to_path_buf()));
    registry.attach_store(ws_rec.id.clone(), store.clone()).await;
    registry.attach_marklet_home(ws.to_path_buf()).await;
    registry.reload(ws, &tools_file, &resolver, &redactor).await;

    // 1. Undeclared ctx.conn rejects
    let und = registry
        .execute_tool_detailed("undeclared_conn", &json!({}), &resolver, &redactor, None)
        .await;
    assert!(!und.outcome.is_ok());
    assert!(und.outcome.into_tool_content().contains("connection_not_declared"));

    // 2. Write SQL on read connection rejects
    let ro_wr = registry
        .execute_tool_detailed("ro_sql_write", &json!({}), &resolver, &redactor, None)
        .await;
    assert!(!ro_wr.outcome.is_ok());
    assert!(ro_wr
        .outcome
        .into_tool_content()
        .contains("sql_write_on_read_connection"));

    // 3. Path traversal + symlink escape on FilesConn
    let esc1 = registry
        .execute_tool_detailed(
            "path_escape",
            &json!({"path": "../outside_secret.txt"}),
            &resolver,
            &redactor,
            None,
        )
        .await;
    assert!(!esc1.outcome.is_ok());
    assert!(esc1.outcome.into_tool_content().contains("path_outside_root"));
    #[cfg(unix)]
    {
        let esc2 = registry
            .execute_tool_detailed(
                "path_escape",
                &json!({"path": "escape_link.txt"}),
                &resolver,
                &redactor,
                None,
            )
            .await;
        assert!(!esc2.outcome.is_ok());
        assert!(esc2.outcome.into_tool_content().contains("path_outside_root"));
    }

    // 4. KV validation errors
    let no_ttl = registry
        .execute_tool_detailed(
            "kv_and_conn",
            &json!({"mode": "no_ttl"}),
            &resolver,
            &redactor,
            None,
        )
        .await;
    assert!(!no_ttl.outcome.is_ok());
    assert!(no_ttl.outcome.into_tool_content().contains("kv_ttl_required"));

    let bad_ttl = registry
        .execute_tool_detailed(
            "kv_and_conn",
            &json!({"mode": "bad_ttl"}),
            &resolver,
            &redactor,
            None,
        )
        .await;
    assert!(!bad_ttl.outcome.is_ok());
    assert!(bad_ttl.outcome.into_tool_content().contains("kv_invalid_ttl"));

    // 5. Production persistence across two calls + sources & connection_calls
    let run1 = registry
        .execute_tool_detailed("kv_and_conn", &json!({}), &resolver, &redactor, None)
        .await;
    assert!(run1.outcome.is_ok(), "{}", run1.outcome.clone().into_tool_content());
    let v1: Value = serde_json::from_str(&run1.outcome.into_tool_content()).unwrap();
    assert_eq!(v1["before"], Value::Null);
    assert_eq!(v1["nextVal"], 1);
    assert_eq!(v1["httpPong"], true);
    assert_eq!(run1.sources.len(), 3);
    assert_eq!(run1.connection_calls.len(), 4);
    assert_eq!(run1.logs, vec!["kv_next 1".to_string()]);

    let run2 = registry
        .execute_tool_detailed("kv_and_conn", &json!({}), &resolver, &redactor, None)
        .await;
    let v2: Value = serde_json::from_str(&run2.outcome.into_tool_content()).unwrap();
    assert_eq!(v2["before"], 1);
    assert_eq!(v2["nextVal"], 2);

    // 6. TestSandbox isolation: reads fixtures.kv and discards writes, never mutating persistent KV
    let wf = parse_workflow_markdown(
        r#"---
name: kv_wf
model: mock-fast
tools: [kv_and_conn]
steps:
  - id: step1
    type: tool
    tool: kv_and_conn
    terminal: true
---
"#,
    )
    .unwrap();
    let models = load_models_for_workspace(ws, Some(ws)).unwrap();
    let (events_tx, _) = broadcast::channel(64);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));
    let sb = Arc::new(TestSandbox::new(
        &WorkflowTestCase {
            name: "seeded_case".to_string(),
            description: None,
            conversation: None,
            input: json!({}),
            allow_real: vec!["kv_and_conn".to_string()],
            allow_real_llm: false,
            checkpoints: Vec::new(),
            fixtures: TestFixtures {
                kv: BTreeMap::from([("counter".to_string(), json!(100))]),
            },
            mocks: Default::default(),
            expect: Default::default(),
        },
        store.clone(),
    ));
    let sb_run = execute_workflow_run_in_sandbox(
        ExecuteRunParams {
            trace_id: "trc_kv_sb".to_string(),
            session_id: "sess_kv_sb".to_string(),
            workspace: ws_rec.clone(),
            workflow: wf,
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
            approval_timeout_ms: 5000,
            cancel_token: None,
            depth: 0,
            parent_trace_id: None,
            actor: None,
            conversation_key: None,
        },
        None,
        sb,
    )
    .await
    .unwrap();
    assert_eq!(sb_run.status, RunStatus::Completed, "{:?}", sb_run.error);
    let sb_out: Value = serde_json::from_str(&sb_run.final_output.unwrap()).unwrap();
    assert_eq!(sb_out["before"], 100);
    assert_eq!(sb_out["nextVal"], 101);
    assert_eq!(sb_out["testMode"], true);

    let persisted = store.kv_get(&ws_rec.id, "kv_and_conn", "counter").await.unwrap();
    assert_eq!(persisted, Some(json!(2)));

    // 7. Single tool-level Approval Gate covers inner read_write SQL queries
    let rw_wf = parse_workflow_markdown(
        r#"---
name: rw_wf
model: mock-fast
tools: [rw_approved]
steps:
  - id: write_step
    type: tool
    tool: rw_approved
    terminal: true
---
"#,
    )
    .unwrap();
    let broker_rw = broker.clone();
    let store_rw = store.clone();
    tokio::spawn(async move {
        loop {
            let pending = store_rw.list_pending_approvals().await.unwrap();
            if let Some(req) = pending.first() {
                let _ = broker_rw
                    .decide(
                        &req.approval_id,
                        ApprovalDecision {
                            approved: true,
                            reason: None,
                            decided_by: "tester".to_string(),
                            edited_args: None,
                        },
                    )
                    .await;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    });
    let rw_run = execute_workflow_run_with_origin(
        ExecuteRunParams {
            trace_id: "trc_rw".to_string(),
            session_id: "sess_rw".to_string(),
            workspace: ws_rec,
            workflow: rw_wf,
            input: json!({}),
            source: "manual".to_string(),
            models,
            default_model: Some("mock-fast".to_string()),
            registry,
            resolver,
            redactor,
            store,
            approval_broker: broker,
            events_tx,
            approval_timeout_ms: 5000,
            cancel_token: None,
            depth: 0,
            parent_trace_id: None,
            actor: None,
            conversation_key: None,
        },
        Some(RunOrigin {
            kind: "manual".to_string(),
            trigger_id: None,
            catch_up: false,
        }),
    )
    .await
    .unwrap();
    srv.abort();
    assert_eq!(rw_run.status, RunStatus::Completed, "{:?}", rw_run.error);
    let rw_val: Value = serde_json::from_str(&rw_run.final_output.unwrap()).unwrap();
    assert_eq!(rw_val["rowCount"], 3);
    assert_eq!(rw_val["stepId"], "write_step");
    assert_eq!(rw_val["attempt"], 1);
}

#[tokio::test]
async fn ctx_signal_abort_grace_and_host_scope() {
    let tmp = TempDir::new().unwrap();
    let ws = tmp.path();
    let resolver = SecretResolver::new(ws.to_path_buf(), Some(ws));
    let redactor = SecretRedactor::new();

    let registry = ToolRegistry::new(ws.to_path_buf());
    let tools = ToolsYamlFile {
        sandbox_network: Default::default(),
        tools: vec![make_ts_tool(
            "graceful_abort",
            None,
            Some(
                r#"
export default async function (_input, ctx) {
  return await new Promise((resolve) => {
    ctx.signal.addEventListener("abort", () => {
      resolve({ aborted: ctx.signal.aborted, runId: ctx.run.runId });
    });
  });
}
"#,
            ),
        )],
        mcp_servers: Vec::new(),
        a2a_peers: Vec::new(),
    };
    registry.reload(ws, &tools, &resolver, &redactor).await;

    let token = CancellationToken::new();
    let tok_fire = token.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(60)).await;
        tok_fire.cancel();
    });
    let det = registry
        .execute_tool_detailed("graceful_abort", &json!({}), &resolver, &redactor, Some(token))
        .await;
    assert!(det.outcome.is_ok(), "{}", det.outcome.into_tool_content());
    let val: Value = serde_json::from_str(&det.outcome.into_tool_content()).unwrap();
    assert_eq!(val["aborted"], true);

    // Long setTimeout beyond short tool timeout must NOT fire prematurely at soft_deadline
    let mut late_timer_cfg = make_ts_tool(
        "late_timer",
        None,
        Some(
            r#"
export default async function () {
  return await new Promise((resolve) => {
    setTimeout(() => resolve("late"), 5000);
  });
}
"#,
        ),
    );
    late_timer_cfg.timeout_ms = 150;
    let late_res = execute_ts_tool(&late_timer_cfg, &json!({}), ws, &resolver, &redactor).await;
    assert!(!late_res.is_ok(), "unexpected success: {}", late_res.clone().into_tool_content());
    assert!(late_res.into_tool_content().contains("timed out"));

    if let Ok(rt) = detect_ts_host_runtime() {
        let mut host_cfg = make_ts_tool(
            "host_check",
            None,
            Some(
                r#"
export default async function (_input: unknown, ctx: any) {
  return {
    hasRun: Boolean(ctx.run && ctx.run.runId),
    hasSignal: ctx.signal instanceof AbortSignal,
    hasConn: ctx.conn !== undefined,
    hasKv: ctx.kv !== undefined,
  };
}
"#,
            ),
        );
        host_cfg.runtime = Some(TsRuntime::Host);
        let host_res = execute_ts_tool_with_runtime_override(
            &host_cfg,
            &json!({}),
            ws,
            &resolver,
            &redactor,
            Some(&rt.kind),
        )
        .await;
        assert!(host_res.is_ok(), "{}", host_res.into_tool_content());
        let hv: Value = serde_json::from_str(&host_res.into_tool_content()).unwrap();
        assert_eq!(hv["hasRun"], true);
        assert_eq!(hv["hasSignal"], true);
        assert_eq!(hv["hasConn"], true);
        assert_eq!(hv["hasKv"], true);
    }
}

#[test]
fn marklet_env_dts_is_deterministic_ambient_declarations() {
    let dts1 = generate_marklet_env_dts();
    let dts2 = generate_marklet_env_dts();
    assert_eq!(dts1, dts2);
    assert!(dts1.contains("interface MarkletCtx"));
    assert!(dts1.contains("interface MarkletKvSetOptions"));
    assert!(dts1.contains("interface MarkletKvStore"));
    assert!(dts1.contains("interface HttpConn"));
    assert!(dts1.contains("interface SqlConn"));
    assert!(dts1.contains("interface FilesConn"));
    assert!(dts1.contains("interface KnowledgeConn"));
    assert!(dts1.contains(r#"declare module "marklet:std/time""#));
    assert!(dts1.contains(r#"declare module "marklet:std/table""#));
    assert!(dts1.contains(r#"declare module "marklet:std/csv""#));
    assert!(dts1.contains(r#"declare module "marklet:std/text""#));
    assert!(dts1.contains(r#"declare module "marklet:std/crypto""#));
    assert!(dts1.contains(r#"declare module "marklet:std/schema""#));
    let top_level_lines: Vec<_> = dts1
        .split("declare module ")
        .next()
        .unwrap()
        .lines()
        .collect();
    assert!(!top_level_lines
        .iter()
        .any(|l| l.starts_with("export ") || l.starts_with("import ")));
}

#[tokio::test]
async fn ctx_kv_nx_workspace_scope_and_eval_sandbox_isolation() {
    use marklet_core::config::tools::load_tools_file;
    use marklet_core::engine::runner::execute_workflow_run_in_eval_sandbox;
    use marklet_core::evals::{EvalCase, EvalSandbox};
    use std::sync::atomic::AtomicU64;

    let tmp = TempDir::new().unwrap();
    let ws = tmp.path();
    let (store, ws_rec) = setup_store(&tmp).await;
    fs::create_dir_all(ws.join("config")).unwrap();
    fs::write(
        ws.join("config/models.yaml"),
        "default: mock-fast\nmodels:\n  mock-fast:\n    provider: mock\n    model_id: mock-fast\n",
    )
    .unwrap();
    fs::write(
        ws.join("config/tools.yaml"),
        r#"tools:
  - name: kv_writer
    type: ts
    runtime: sandbox
    description: test nx and workspace kv
    code: |
      export default async function (input: { key?: string; holder?: string }, ctx) {
        const k = input.key ?? "ws_lock";
        const first = await ctx.kv.set(k, { holder: input.holder ?? "w1" }, { ttl: "30s", scope: "workspace", nx: true });
        const second = await ctx.kv.set(k, { holder: "w2" }, { ttl: "30s", scope: "workspace", nx: true });
        await ctx.kv.set("local_only", "secret_a", { ttl: "30s", memoryOnly: true });
        return { first, second };
      }
  - name: kv_reader
    type: ts
    runtime: sandbox
    description: read shared workspace kv
    code: |
      export default async function (_input: unknown, ctx) {
        const wsVal = await ctx.kv.get("ws_lock", { scope: "workspace" });
        const toolVal = await ctx.kv.get("local_only");
        return { wsVal, toolVal };
      }
"#,
    )
    .unwrap();

    let tools_file = load_tools_file(ws).unwrap();
    let resolver = Arc::new(SecretResolver::new(ws.to_path_buf(), Some(ws)));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(ToolRegistry::new(ws.to_path_buf()));
    registry.attach_store(ws_rec.id.clone(), store.clone()).await;
    registry.attach_marklet_home(ws.to_path_buf()).await;
    let models = load_models_for_workspace(ws, Some(ws)).unwrap();
    registry.attach_models(models.clone()).await;
    registry.load_local_and_seed_mcp(ws, &tools_file).await;

    let w_res = registry
        .execute_tool_detailed("kv_writer", &json!({}), &resolver, &redactor, None)
        .await;
    assert!(w_res.outcome.is_ok(), "{}", w_res.outcome.into_tool_content());
    let wv: Value = serde_json::from_str(&w_res.outcome.into_tool_content()).unwrap();
    assert_eq!(wv["first"], json!(true));
    assert_eq!(wv["second"], json!(false));

    let r_res = registry
        .execute_tool_detailed("kv_reader", &json!({}), &resolver, &redactor, None)
        .await;
    assert!(r_res.outcome.is_ok(), "{}", r_res.outcome.into_tool_content());
    let rv: Value = serde_json::from_str(&r_res.outcome.into_tool_content()).unwrap();
    assert_eq!(rv["wsVal"], json!({ "holder": "w1" }));
    assert_eq!(rv["toolVal"], Value::Null);

    // EvalSandbox isolation: eval run clears production view cleanly and never writes to persistent store
    let wf = parse_workflow_markdown(
        r#"---
name: kv_eval_wf
model: mock-fast
tools: [kv_writer]
steps:
  - id: run_writer
    type: tool
    tool: kv_writer
    args:
      key: eval_only_lock
      holder: eval_runner
    terminal: true
---
"#,
    )
    .unwrap();
    let case = EvalCase {
        id: "eval_kv_1".to_string(),
        input: json!({}),
        actor: None,
        conversation: None,
        inputs: BTreeMap::new(),
        expect: Default::default(),
    };
    let eb = Arc::new(EvalSandbox::new(
        &case,
        None,
        Arc::new(AtomicU64::new(0)),
        None,
    ));
    let (events_tx, _) = broadcast::channel(16);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));
    let eval_run = execute_workflow_run_in_eval_sandbox(
        ExecuteRunParams {
            trace_id: "trc_eval_kv".to_string(),
            session_id: "sess_eval_kv".to_string(),
            workspace: ws_rec.clone(),
            workflow: wf,
            input: json!({}),
            source: "eval".to_string(),
            models,
            default_model: Some("mock-fast".to_string()),
            registry,
            resolver,
            redactor,
            store: store.clone(),
            approval_broker: broker,
            events_tx,
            approval_timeout_ms: 5000,
            cancel_token: None,
            depth: 0,
            parent_trace_id: None,
            actor: None,
            conversation_key: None,
        },
        None,
        eb.clone(),
    )
    .await
    .unwrap();
    assert_eq!(eval_run.status, RunStatus::Completed);
    let eval_lock = eb
        .kv_get_scoped(
            "kv_writer",
            marklet_core::store::turso::tool_kv::KvScope::Workspace,
            "eval_only_lock",
        )
        .unwrap();
    assert_eq!(eval_lock, Some(json!({ "holder": "eval_runner" })));
    // Production store must never receive writes made inside EvalSandbox
    assert_eq!(
        store
            .kv_get_scoped(
                &ws_rec.id,
                "kv_writer",
                marklet_core::store::turso::tool_kv::KvScope::Workspace,
                "eval_only_lock"
            )
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn host_ts_tool_bridges_ctx_kv_and_ctx_conn_and_validates_requires_bins() {
    use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
    use marklet_core::config::tools::{
        parse_tools_yaml, validate_tools_diagnostics_with_workspace, ToolConfig, ToolType, TsRuntime,
    };
    use marklet_core::config::workflow::DiagnosticSeverity;
    use marklet_core::registry::ts::detect_ts_host_runtime;
    use marklet_core::registry::ToolRegistry;
    use std::collections::BTreeMap;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    if detect_ts_host_runtime().is_err() {
        return;
    }

    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let ws = tmp.path().join("ws");
    fs::create_dir_all(ws.join("config")).unwrap();
    fs::create_dir_all(ws.join("data")).unwrap();
    fs::write(ws.join("data/readme.txt"), "hello-from-host-files").unwrap();
    fs::write(ws.join(".env"), "HOST_API_KEY=host-bridge-secret-xyz\n").unwrap();

    // Start local HTTP server to test host ctx.conn("api").request + SourceRecord
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let srv = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf).await;
                let body = r#"{"ok":true,"items":["issue-1","issue-2"]}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes()).await;
                let _ = stream.shutdown().await;
            });
        }
    });

    fs::write(
        ws.join("config/connections.yaml"),
        format!(
            r#"connections:
  - name: api
    kind: http
    access: read
    base_url: "http://127.0.0.1:{port}"
    headers:
      Authorization: "Bearer ${{HOST_API_KEY}}"
  - name: docs
    kind: files
    access: read
    root: "./data"
"#
        ),
    )
    .unwrap();

    let (store, ws_rec) = setup_store(&tmp).await;
    fs::write(
        ws.join("config/tools.yaml"),
        r#"tools:
  - name: host_bridge_probe
    type: ts
    runtime: host
    connections: [api, docs]
    requires_bins: [sh]
    description: Host TS bridge test
    code: |
      export default async function (input: { testUndeclared?: boolean }, ctx: any) {
        if (input.testUndeclared) {
          return await ctx.conn("not_declared").list();
        }
        const firstNx = await ctx.kv.set("k1", { n: 1 }, { ttl: "10m", nx: true, scope: "tool" });
        const secondNx = await ctx.kv.set("k1", { n: 2 }, { ttl: "10m", nx: true, scope: "tool" });
        const got = await ctx.kv.get("k1", { scope: "tool" });
        await ctx.kv.delete("k1", { scope: "tool" });
        const afterDel = await ctx.kv.get("k1", { scope: "tool" });

        const fileRes = await ctx.conn("docs").read("readme.txt");
        const httpRes = await ctx.conn("api").request({ method: "GET", path: "/issues" });
        return {
          runtime: ctx.runtime,
          firstNx,
          secondNx,
          got,
          afterDel,
          fileContent: fileRes.content,
          fileSource: fileRes.sourceId,
          httpStatus: httpRes.status,
          httpJson: httpRes.json,
          httpSource: httpRes.sourceId,
        };
      }
"#,
    )
    .unwrap();

    let tools = marklet_core::config::tools::load_tools_file(&ws).unwrap();
    let conns = marklet_core::config::connections::load_connections_yaml(&ws).unwrap();
    let diags = validate_tools_diagnostics_with_workspace(&tools, &conns, &ws);
    assert!(diags.is_empty(), "{diags:?}");

    let resolver = SecretResolver::new(home.clone(), Some(&ws));
    let redactor = SecretRedactor::new();
    let registry = ToolRegistry::new(ws.clone());
    registry.attach_store(ws_rec.id.clone(), store.clone()).await;
    registry.attach_marklet_home(home.clone()).await;
    registry
        .reload_with_connections(&ws, &tools, conns.clone(), Default::default(), &resolver, &redactor)
        .await;

    let res = registry
        .execute_tool_detailed("host_bridge_probe", &json!({}), &resolver, &redactor, None)
        .await;
    srv.abort();
    assert!(res.outcome.is_ok(), "{res:?}");
    let out_json: serde_json::Value = serde_json::from_str(&res.outcome.into_tool_content()).unwrap();
    assert_eq!(out_json["runtime"], "host");
    assert_eq!(out_json["firstNx"], true);
    assert_eq!(out_json["secondNx"], false);
    assert_eq!(out_json["got"], json!({ "n": 1 }));
    assert_eq!(out_json["afterDel"], serde_json::Value::Null);
    assert_eq!(out_json["fileContent"], "hello-from-host-files");
    assert_eq!(out_json["httpStatus"], 200);
    assert_eq!(out_json["httpJson"]["items"], json!(["issue-1", "issue-2"]));
    assert_eq!(res.sources.len(), 2, "{:?}", res.sources);
    assert_eq!(res.connection_calls.len(), 2, "{:?}", res.connection_calls);

    let denied = registry
        .execute_tool_detailed(
            "host_bridge_probe",
            &json!({ "testUndeclared": true }),
            &resolver,
            &redactor,
            None,
        )
        .await;
    assert!(!denied.outcome.is_ok(), "{denied:?}");
    assert!(
        denied
            .outcome
            .into_tool_content()
            .contains("connection_not_declared")
    );

    // requires_bins diagnostic + runtime failure check
    let missing_bin_yaml = r#"tools:
  - name: needs_missing_cli
    type: bash
    requires_bins: [marklet_definitely_missing_bin_987654]
    description: Requires missing CLI binary
    command: echo
    args: ["ok"]
"#;
    let missing_tools = parse_tools_yaml(missing_bin_yaml, "config/tools.yaml").unwrap();
    let missing_diags = validate_tools_diagnostics_with_workspace(&missing_tools, &conns, &ws);
    assert!(
        missing_diags.iter().any(|d| {
            d.tool_name == "needs_missing_cli"
                && d.code == "MISSING_REQUIRED_BINARY"
                && d.severity == DiagnosticSeverity::Warning
        }),
        "{missing_diags:?}"
    );
    let missing_outcome = marklet_core::registry::bash::execute_bash_tool(
        &missing_tools.tools[0],
        &json!({}),
        &ws,
        &resolver,
        &redactor,
    )
    .await;
    assert!(!missing_outcome.is_ok(), "{missing_outcome:?}");
    assert!(
        missing_outcome
            .into_tool_content()
            .contains("missing_required_binary")
    );

    let mut host_missing_cfg = ToolConfig {
        name: "host_missing_bin".to_string(),
        display_name: None,
        tool_type: ToolType::Ts,
        description: "missing bin on host".to_string(),
        command: None,
        args: Vec::new(),
        requires_bins: vec!["marklet_definitely_missing_bin_987654".to_string()],
        cwd: None,
        runtime: Some(TsRuntime::Host),
        script: None,
        code: Some("export default async function () { return 1; }".to_string()),
        env: BTreeMap::new(),
        allowed_hosts: Vec::new(),
        url: None,
        method: None,
        headers: BTreeMap::new(),
        body: None,
        pagination: None,
        poll: None,
        connection: None,
        connections: Vec::new(),
        query: None,
        timeout_ms: 5000,
        max_output_chars: 4000,
        require_approval: false,
        side_effect: false,
        approval_timeout: None,
        parameters: None,
        output_schema: None,
        source_file: None,
    };
    let host_missing_res = marklet_core::registry::ts::execute_ts_tool(
        &host_missing_cfg,
        &json!({}),
        &ws,
        &resolver,
        &redactor,
    )
    .await;
    assert!(!host_missing_res.is_ok(), "{host_missing_res:?}");
    assert!(
        host_missing_res
            .into_tool_content()
            .contains("missing_required_binary")
    );
    host_missing_cfg.requires_bins = vec!["sh".to_string()];
    let host_ok_res = marklet_core::registry::ts::execute_ts_tool(
        &host_missing_cfg,
        &json!({}),
        &ws,
        &resolver,
        &redactor,
    )
    .await;
    assert!(host_ok_res.is_ok(), "{host_ok_res:?}");
}
