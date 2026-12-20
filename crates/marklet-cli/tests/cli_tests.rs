use std::path::PathBuf;
use std::process::Command;

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("{prefix}_{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn cli_marklet_test_exit_codes_and_json_output() {
    let bin = env!("CARGO_BIN_EXE_marklet");
    let home = TempDirGuard::new("marklet_cli_home");
    let ws = TempDirGuard::new("marklet_cli_ws");
    std::fs::create_dir_all(ws.path().join("config")).unwrap();
    std::fs::create_dir_all(ws.path().join("workflows")).unwrap();
    std::fs::write(ws.path().join("config/tools.yaml"), "tools: []\n").unwrap();

    // 1. Empty workspace exits 0 with "No test cases found"
    let out_empty = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args(["test", "--workspace"])
        .arg(ws.path())
        .output()
        .unwrap();
    assert!(
        out_empty.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out_empty.stderr)
    );
    assert!(
        String::from_utf8_lossy(&out_empty.stdout).contains("No test cases found"),
        "{}",
        String::from_utf8_lossy(&out_empty.stdout)
    );

    // 2. Existing workflow with no test file exits 0 with "No test cases for <wf>"
    std::fs::write(
        ws.path().join("workflows/echo_wf.md"),
        r#"---
name: echo_wf
steps:
  - id: out
    type: end
---
## out
{"ok":true}
"#,
    )
    .unwrap();
    let out_no_wf_tests = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args(["test", "echo_wf", "--workspace"])
        .arg(ws.path())
        .output()
        .unwrap();
    assert!(out_no_wf_tests.status.success());
    assert!(
        String::from_utf8_lossy(&out_no_wf_tests.stdout).contains("No test cases for echo_wf"),
        "{}",
        String::from_utf8_lossy(&out_no_wf_tests.stdout)
    );

    // 3. Unknown workflow exits 1
    let out_unknown_wf = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args(["test", "does_not_exist", "--workspace"])
        .arg(ws.path())
        .output()
        .unwrap();
    assert!(!out_unknown_wf.status.success());

    // 4. 1 passing + 1 failing case: full suite exits 1, --case <passing> exits 0, --json returns structured array
    std::fs::write(
        ws.path().join("workflows/echo_wf.test.yaml"),
        r#"cases:
  - name: passing_case
    input: {}
    expect:
      status: completed
      assertions:
        - { path: output.ok, equals: true }
  - name: failing_case
    input: {}
    expect:
      status: completed
      assertions:
        - { path: output.ok, equals: false }
"#,
    )
    .unwrap();

    let out_fail = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args(["test", "--workspace"])
        .arg(ws.path())
        .output()
        .unwrap();
    assert!(!out_fail.status.success());
    let fail_stdout = String::from_utf8_lossy(&out_fail.stdout);
    assert!(fail_stdout.contains("✓ echo_wf :: passing_case"), "{fail_stdout}");
    assert!(fail_stdout.contains("✗ echo_wf :: failing_case —"), "{fail_stdout}");

    let out_pass_single = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args(["test", "echo_wf", "--case", "passing_case", "--workspace"])
        .arg(ws.path())
        .output()
        .unwrap();
    assert!(
        out_pass_single.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out_pass_single.stdout),
        String::from_utf8_lossy(&out_pass_single.stderr)
    );

    let out_json = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args(["test", "--workspace"])
        .arg(ws.path())
        .arg("--json")
        .output()
        .unwrap();
    assert!(!out_json.status.success());
    let parsed: serde_json::Value =
        serde_json::from_slice(&out_json.stdout).expect("valid JSON output");
    let arr = parsed.as_array().unwrap();
    assert_eq!(arr.len(), 2, "{parsed}");
    assert_eq!(arr[0]["workflow"], "echo_wf");
    assert_eq!(arr[0]["case"], "passing_case");
    assert_eq!(arr[0]["passed"], true);
    assert!(arr[0]["duration_ms"].as_u64().is_some());
    assert_eq!(arr[1]["case"], "failing_case");
    assert_eq!(arr[1]["passed"], false);
    assert!(!arr[1]["failures"].as_array().unwrap().is_empty());
}

#[test]
fn cli_check_validates_workspace_config_connections_and_sql_tools() {
    let home = TempDirGuard::new("marklet_cli_check_home");
    let ws = TempDirGuard::new("marklet_cli_check_ws");
    std::fs::create_dir_all(ws.path().join("config")).unwrap();
    std::fs::create_dir_all(ws.path().join("workflows")).unwrap();
    std::fs::create_dir_all(ws.path().join("docs")).unwrap();

    std::fs::write(
        ws.path().join("config/models.yaml"),
        "default: mock-fast\nmodels:\n  mock-fast:\n    provider: mock\n    model_id: mock-fast\n",
    )
    .unwrap();
    std::fs::write(
        ws.path().join("config/workspace.yaml"),
        "timezone: Invalid/Zone\nweek_start: monday\n",
    )
    .unwrap();
    std::fs::write(
        ws.path().join("config/connections.yaml"),
        "connections:\n  - name: ro_db\n    kind: sql\n    driver: sqlite\n    url: sqlite:data.sqlite\n  - name: docs\n    kind: files\n    root: ./docs\n",
    )
    .unwrap();
    std::fs::write(
        ws.path().join("config/tools.yaml"),
        r#"tools:
  - name: bad_sql
    type: sql
    connection: ro_db
    description: Write on read
    query: "DELETE FROM items"
"#,
    )
    .unwrap();
    std::fs::write(
        ws.path().join("workflows/demo.md"),
        "---\nname: demo\nmodel: mock-fast\ntools: [builtin.*, docs.*]\nsteps:\n  - id: s1\n    type: tool\n    tool: builtin.now\n    terminal: true\n---\n",
    )
    .unwrap();

    let bin = env!("CARGO_BIN_EXE_marklet");
    let bad = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args(["check", "--workspace"])
        .arg(ws.path())
        .output()
        .unwrap();
    assert!(!bad.status.success());
    let bad_stdout = String::from_utf8_lossy(&bad.stdout);
    assert!(bad_stdout.contains("INVALID_TIMEZONE"), "{bad_stdout}");
    assert!(
        bad_stdout.contains("SQL_WRITE_ON_READ_CONNECTION"),
        "{bad_stdout}"
    );

    // Fix workspace.yaml and SQL query -> passes exit 0
    std::fs::write(
        ws.path().join("config/workspace.yaml"),
        "timezone: America/New_York\nweek_start: monday\n",
    )
    .unwrap();
    std::fs::write(
        ws.path().join("config/tools.yaml"),
        r#"tools:
  - name: ok_sql
    type: sql
    connection: ro_db
    description: Read query
    query: "SELECT 1 AS ok WHERE :flag = 1"
"#,
    )
    .unwrap();

    let ok = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args(["check", "--workspace"])
        .arg(ws.path())
        .output()
        .unwrap();
    assert!(
        ok.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&ok.stdout),
        String::from_utf8_lossy(&ok.stderr)
    );
}

#[test]
fn cli_types_command_and_sandbox_import_checks() {
    let home = TempDirGuard::new("marklet_cli_types_home");
    let ws = TempDirGuard::new("marklet_cli_types_ws");
    std::fs::create_dir_all(ws.path().join("config")).unwrap();
    std::fs::create_dir_all(ws.path().join("workflows")).unwrap();
    std::fs::create_dir_all(ws.path().join("scripts/lib")).unwrap();
    std::fs::write(
        ws.path().join("config/models.yaml"),
        "default: mock-fast\nmodels:\n  mock-fast:\n    provider: mock\n    model_id: mock-fast\n",
    )
    .unwrap();
    std::fs::write(
        ws.path().join("scripts/lib/util.ts"),
        "export const label: string = 'ok';\n",
    )
    .unwrap();
    std::fs::write(
        ws.path().join("scripts/good.ts"),
        "import { label } from './lib/util';\nimport * as time from 'marklet:std/time';\nexport default async function () { return { label, tz: time.now().timezone }; }\n",
    )
    .unwrap();
    std::fs::write(
        ws.path().join("scripts/bad.ts"),
        "import fs from 'node:fs';\nexport default async function () { return fs; }\n",
    )
    .unwrap();
    std::fs::write(
        ws.path().join("workflows/demo.md"),
        "---\nname: demo\nmodel: mock-fast\nsteps:\n  - id: s1\n    type: tool\n    tool: good_ts\n    terminal: true\n---\n",
    )
    .unwrap();
    std::fs::write(
        ws.path().join("config/tools.yaml"),
        "tools:\n  - name: good_ts\n    type: ts\n    description: good tool\n    script: scripts/good.ts\n  - name: bad_ts\n    type: ts\n    description: bad tool\n    script: scripts/bad.ts\n",
    )
    .unwrap();

    let bin = env!("CARGO_BIN_EXE_marklet");

    // 1. `marklet types --workspace <ws>` creates scripts/marklet-env.d.ts
    let types_out = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args(["types", "--workspace"])
        .arg(ws.path())
        .output()
        .unwrap();
    assert!(
        types_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&types_out.stderr)
    );
    let dts = std::fs::read_to_string(ws.path().join("scripts/marklet-env.d.ts")).unwrap();
    assert!(dts.contains("interface MarkletCtx"));
    assert!(dts.contains(r#"declare module "marklet:std/schema""#));

    // 2. `marklet check` catches SANDBOX_IMPORT_NOT_ALLOWED with runtime: host hint
    let bad_chk = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args(["check", "--workspace"])
        .arg(ws.path())
        .output()
        .unwrap();
    assert!(!bad_chk.status.success());
    let bad_stdout = String::from_utf8_lossy(&bad_chk.stdout);
    assert!(bad_stdout.contains("SANDBOX_IMPORT_NOT_ALLOWED"), "{bad_stdout}");
    assert!(bad_stdout.contains("host"), "{bad_stdout}");

    // 3. Remove bad_ts -> passes check cleanly
    std::fs::write(
        ws.path().join("config/tools.yaml"),
        "tools:\n  - name: good_ts\n    type: ts\n    description: good tool\n    script: scripts/good.ts\n",
    )
    .unwrap();
    let ok_chk = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args(["check", "--workspace"])
        .arg(ws.path())
        .output()
        .unwrap();
    assert!(
        ok_chk.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&ok_chk.stdout),
        String::from_utf8_lossy(&ok_chk.stderr)
    );
}

#[test]
fn phase6a_marklet_check_offline_without_sql_db_and_actors() {
    let home = TempDirGuard::new("marklet_p6a_home");
    let ws = TempDirGuard::new("marklet_p6a_ws");
    std::fs::create_dir_all(ws.path().join("workflows")).unwrap();
    std::fs::create_dir_all(ws.path().join("config")).unwrap();
    std::fs::write(
        ws.path().join("config/models.yaml"),
        "default: mock-smart\nmodels:\n  mock-smart:\n    provider: mock\n    model_id: mock-smart\n",
    )
    .unwrap();
    std::fs::write(
        ws.path().join("config/actors.yaml"),
        "groups:\n  finance:\n    - alice@acme.com\n",
    )
    .unwrap();
    // Deliberately point at nonexistent data/orders.db!
    std::fs::write(
        ws.path().join("config/connections.yaml"),
        r#"connections:
  - name: orders
    kind: sql
    driver: sqlite
    access: read
    url: sqlite://data/orders.db
    adhoc:
      enabled: true
      tables:
        orders:
          columns: [id, total_cents]
"#,
    )
    .unwrap();
    std::fs::write(
        ws.path().join("workflows/data_qa.md"),
        r#"---
name: data_qa
model: mock-smart
allowed_actors:
  - group:finance
steps:
  - id: q
    type: tool
    tool: orders.query
    args:
      sql: "SELECT id FROM orders"
    terminal: true
---
"#,
    )
    .unwrap();

    let bin = env!("CARGO_BIN_EXE_marklet");
    assert!(!ws.path().join("data/orders.db").exists());

    let ok_chk = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args(["check", "--workspace"])
        .arg(ws.path())
        .output()
        .unwrap();
    assert!(
        ok_chk.status.success(),
        "expected offline check pass without DB file:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&ok_chk.stdout),
        String::from_utf8_lossy(&ok_chk.stderr)
    );

    // Removing allowed_actors fails with ADHOC_SQL_REQUIRES_ALLOWED_ACTORS
    std::fs::write(
        ws.path().join("workflows/data_qa.md"),
        r#"---
name: data_qa
model: mock-smart
steps:
  - id: q
    type: tool
    tool: orders.query
    args:
      sql: "SELECT id FROM orders"
    terminal: true
---
"#,
    )
    .unwrap();
    let bad_chk = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args(["check", "--workspace"])
        .arg(ws.path())
        .output()
        .unwrap();
    assert!(!bad_chk.status.success());
    let stdout = String::from_utf8_lossy(&bad_chk.stdout);
    assert!(stdout.contains("ADHOC_SQL_REQUIRES_ALLOWED_ACTORS"), "{stdout}");
}

#[test]
fn phase7a_cli_index_and_model_kind_check() {
    let home = TempDirGuard::new("marklet_p7_home");
    let ws = TempDirGuard::new("marklet_p7_ws");
    std::fs::create_dir_all(ws.path().join("config")).unwrap();
    std::fs::create_dir_all(ws.path().join("docs")).unwrap();
    std::fs::create_dir_all(ws.path().join("workflows")).unwrap();

    std::fs::write(
        ws.path().join("docs/guide.md"),
        "---\ntitle: Deployment Guide\n---\n\nDeploy daemon safely using systemd.\n",
    )
    .unwrap();
    std::fs::write(ws.path().join("docs/bad.pdf"), b"%PDF-1.4\nbroken").unwrap();
    std::fs::write(
        ws.path().join("config/connections.yaml"),
        r#"
connections:
  - name: docs
    kind: knowledge
    sources:
      - path: ./docs
"#,
    )
    .unwrap();
    std::fs::write(
        ws.path().join("config/models.yaml"),
        r#"
default: chat_m
models:
  chat_m:
    provider: mock
    model_id: mock-smart
  embedder:
    kind: embedding
    provider: mock
    model_id: mock-embed
"#,
    )
    .unwrap();
    std::fs::write(
        ws.path().join("workflows/qa.md"),
        r#"---
name: qa
steps:
  - id: find
    type: tool
    tool: docs.search
    args:
      query: "systemd"
  - id: ans
    type: llm
    citations: required
    terminal: true
---
## ans
Use {{steps.find.output}}
"#,
    )
    .unwrap();

    let bin = env!("CARGO_BIN_EXE_marklet");

    // 1. `marklet check` passes cleanly for valid KB + citations workflow
    let ok_chk = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args(["check", "--workspace"])
        .arg(ws.path())
        .output()
        .unwrap();
    assert!(
        ok_chk.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&ok_chk.stdout),
        String::from_utf8_lossy(&ok_chk.stderr)
    );

    // 2. `marklet index --connection docs --workspace <ws>` builds index offline and logs bad.pdf
    let idx_out = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args(["index", "--connection", "docs", "--workspace"])
        .arg(ws.path())
        .output()
        .unwrap();
    assert!(
        idx_out.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&idx_out.stdout),
        String::from_utf8_lossy(&idx_out.stderr)
    );
    let idx_stdout = String::from_utf8_lossy(&idx_out.stdout);
    let idx_stderr = String::from_utf8_lossy(&idx_out.stderr);
    assert!(idx_stdout.contains("Indexed `docs`: state=idle, docs=1"), "{idx_stdout}");
    assert!(idx_stderr.contains("bad.pdf"), "{idx_stderr}");
    assert!(home.path().join("indexes").exists());

    // 3. `models.yaml` default pointing to embedding -> INVALID_DEFAULT_MODEL_KIND
    std::fs::write(
        ws.path().join("config/models.yaml"),
        r#"
default: embedder
models:
  embedder:
    kind: embedding
    provider: mock
    model_id: mock-embed
"#,
    )
    .unwrap();
    let bad_chk = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args(["check", "--workspace"])
        .arg(ws.path())
        .output()
        .unwrap();
    assert!(!bad_chk.status.success());
    let bad_stdout = String::from_utf8_lossy(&bad_chk.stdout);
    assert!(bad_stdout.contains("INVALID_DEFAULT_MODEL_KIND"), "{bad_stdout}");
}

#[test]
fn phase8a_cli_run_conversation_key_and_test_seeding() {
    let bin = env!("CARGO_BIN_EXE_marklet");
    let home = TempDirGuard::new("marklet_p8a_cli_home");
    let ws = TempDirGuard::new("marklet_p8a_cli_ws");
    std::fs::create_dir_all(ws.path().join("config")).unwrap();
    std::fs::create_dir_all(ws.path().join("workflows")).unwrap();
    std::fs::write(ws.path().join("config/tools.yaml"), "tools: []\n").unwrap();
    std::fs::write(
        ws.path().join("workflows/chat_cli.md"),
        r#"---
name: chat_cli
conversation:
  max_turns: 5
steps:
  - id: out
    type: end
---
## out
msg={{input.msg}};prev={{conversation.last.output.text?}};key={{conversation.key}}
"#,
    )
    .unwrap();
    std::fs::write(
        ws.path().join("workflows/plain_cli.md"),
        "---\nname: plain_cli\nsteps:\n  - id: out\n    type: end\n---\n## out\nok\n",
    )
    .unwrap();
    std::fs::write(
        ws.path().join("workflows/chat_cli.test.yaml"),
        r#"cases:
  - name: seeded_cli
    conversation:
      key: cli-seed
      turns:
        - input: { msg: "seeded_in" }
          output: { text: "first_cli_turn" }
    input: { msg: "second" }
    expect:
      status: completed
      conversation_appended: true
      assertions:
        - { path: output, contains: "key=cli-seed" }
        - { path: output, contains: "prev=first_cli_turn" }
"#,
    )
    .unwrap();

    // 1. `marklet run chat_cli --conversation-key ck-1` twice executes turn 1 and turn 2 sequentially.
    let r1 = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args([
            "run",
            "chat_cli",
            "--workspace",
            &ws.path().display().to_string(),
            "--input",
            r#"{"msg":"hello1"}"#,
            "--conversation-key",
            "ck-1",
            "--json",
            "--no-interactive",
        ])
        .output()
        .unwrap();
    assert!(
        r1.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&r1.stdout),
        String::from_utf8_lossy(&r1.stderr)
    );
    let j1: serde_json::Value = serde_json::from_slice(&r1.stdout).unwrap();
    assert_eq!(j1["conversation_key"], "ck-1");
    assert_eq!(j1["conversation_owner"], "chat_cli");

    let r2 = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args([
            "run",
            "chat_cli",
            "--workspace",
            &ws.path().display().to_string(),
            "--input",
            r#"{"msg":"hello2"}"#,
            "--conversation-key",
            "ck-1",
            "--json",
            "--no-interactive",
        ])
        .output()
        .unwrap();
    assert!(
        r2.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&r2.stdout),
        String::from_utf8_lossy(&r2.stderr)
    );
    let j2: serde_json::Value = serde_json::from_slice(&r2.stdout).unwrap();
    let final_out2 = j2["final_output"].as_str().unwrap();
    assert!(final_out2.contains("key=ck-1"), "{final_out2}");
    assert!(final_out2.contains("msg=hello1"), "{final_out2}");

    // 2. `marklet run plain_cli --conversation-key ck-1` fails with conversation_not_declared.
    let bad = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args([
            "run",
            "plain_cli",
            "--workspace",
            &ws.path().display().to_string(),
            "--conversation-key",
            "ck-1",
            "--no-interactive",
        ])
        .output()
        .unwrap();
    assert!(!bad.status.success());
    let bad_err = String::from_utf8_lossy(&bad.stderr);
    assert!(bad_err.contains("conversation_not_declared"), "{bad_err}");

    // 3. `marklet test chat_cli` runs seeded conversation test cleanly.
    let t_out = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args(["test", "chat_cli", "--workspace"])
        .arg(ws.path())
        .output()
        .unwrap();
    assert!(
        t_out.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&t_out.stdout),
        String::from_utf8_lossy(&t_out.stderr)
    );
}

#[test]
fn cli_marklet_eval_and_check_exit_codes_model_override_and_json() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let seen_models = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_clone = seen_models.clone();

    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let sm = seen_clone.clone();
            std::thread::spawn(move || {
                let mut socket = stream;
                let mut buf = [0u8; 32768];
                let Ok(n) = socket.read(&mut buf) else {
                    return;
                };
                if n == 0 {
                    return;
                }
                let raw = String::from_utf8_lossy(&buf[..n]);
                let body_str = raw.split("\r\n\r\n").nth(1).unwrap_or("{}");
                let req: serde_json::Value = serde_json::from_str(body_str).unwrap_or_default();
                let model = req
                    .get("model")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown")
                    .to_string();
                let is_stream = req.get("stream").and_then(|v| v.as_bool()).unwrap_or(false);
                sm.lock().unwrap().push(model.clone());
                let content = format!("replied with model={model}");
                let resp = if is_stream {
                    let c1 = serde_json::json!({ "id": "c1", "object": "chat.completion.chunk", "model": model, "choices": [{ "index": 0, "delta": { "role": "assistant", "content": content }, "finish_reason": serde_json::Value::Null }] });
                    let c2 = serde_json::json!({ "id": "c1", "object": "chat.completion.chunk", "model": model, "choices": [{ "index": 0, "delta": {}, "finish_reason": "stop" }], "usage": { "prompt_tokens": 4, "completion_tokens": 4, "total_tokens": 8 } });
                    let sse = format!("data: {c1}\n\ndata: {c2}\n\ndata: [DONE]\n\n");
                    format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", sse.len(), sse)
                } else {
                    let body = serde_json::json!({ "id": "c1", "object": "chat.completion", "model": model, "choices": [{ "index": 0, "message": { "role": "assistant", "content": content }, "finish_reason": "stop" }], "usage": { "prompt_tokens": 4, "completion_tokens": 4, "total_tokens": 8 } }).to_string();
                    format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body)
                };
                let _ = socket.write_all(resp.as_bytes());
            });
        }
    });

    let bin = env!("CARGO_BIN_EXE_marklet");
    let home = TempDirGuard::new("marklet_cli_eval_home");
    let ws = TempDirGuard::new("marklet_cli_eval_ws");
    std::fs::create_dir_all(ws.path().join("config")).unwrap();
    std::fs::create_dir_all(ws.path().join("workflows")).unwrap();

    std::fs::write(
        ws.path().join("config/models.yaml"),
        format!(
            r#"default: base-m
models:
  base-m:
    provider: openai_compatible
    base_url: "http://{addr}/v1"
    api_key: dummy
    model_id: base-m
  override-m:
    provider: openai_compatible
    base_url: "http://{addr}/v1"
    api_key: dummy
    model_id: override-m
"#
        ),
    )
    .unwrap();
    let marker = ws.path().join("side_effect_ran.marker");
    std::fs::write(
        ws.path().join("config/tools.yaml"),
        format!(
            r#"tools:
  - name: gated_touch
    type: bash
    require_approval: true
    description: Gated write
    command: "/bin/sh"
    args: ["-c", "touch '{}'"]
    parameters:
      type: object
      properties:
        ticket: {{ type: string }}
"#,
            marker.display()
        ),
    )
    .unwrap();
    std::fs::write(
        ws.path().join("workflows/wf_eval.md"),
        r#"---
name: wf_eval
model: base-m
tools: ["gated_touch"]
steps:
  - id: side
    type: tool
    tool: gated_touch
    args:
      ticket: "{{input.ticket}}"
  - id: reply
    type: llm
    terminal: true
---
## reply
{{input.prompt}}
"#,
    )
    .unwrap();

    // 1. marklet check catches static error EVAL_UNKNOWN_WORKFLOW without executing workflow
    std::fs::write(
        ws.path().join("workflows/wf_eval.eval.yaml"),
        "workflow: missing_wf\ncases:\n  - id: c1\n    input: {}\n",
    )
    .unwrap();
    let bad_chk = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args(["check", "--workspace"])
        .arg(ws.path())
        .output()
        .unwrap();
    assert!(!bad_chk.status.success());
    let chk_out = String::from_utf8_lossy(&bad_chk.stdout);
    assert!(chk_out.contains("EVAL_UNKNOWN_WORKFLOW"), "{chk_out}");
    assert!(seen_models.lock().unwrap().is_empty(), "check must never run evals");

    // 2. Valid eval suite with pass + fail case
    std::fs::write(
        ws.path().join("workflows/wf_eval.eval.yaml"),
        r#"workflow: wf_eval
cases:
  - id: pass_case
    input: { prompt: "hello", ticket: "T-1" }
    expect:
      status: completed
      output_contains: ["replied with model="]
      side_effect_args:
        - { tool: gated_touch, contains: { ticket: T-1 } }
  - id: fail_case
    input: { prompt: "hello", ticket: "T-2" }
    expect:
      status: completed
      output_contains: ["never_present_text"]
"#,
    )
    .unwrap();

    let ok_chk = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args(["check", "--workspace"])
        .arg(ws.path())
        .output()
        .unwrap();
    assert!(
        ok_chk.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&ok_chk.stdout),
        String::from_utf8_lossy(&ok_chk.stderr)
    );

    let fail_eval = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args(["eval", "--workspace"])
        .arg(ws.path())
        .arg("--json")
        .output()
        .unwrap();
    assert!(!fail_eval.status.success());
    assert!(!marker.exists(), "side effect must be intercepted");
    let parsed: serde_json::Value = serde_json::from_slice(&fail_eval.stdout).unwrap();
    assert_eq!(parsed["passed"], 1, "{parsed}");
    assert_eq!(parsed["failed"], 1, "{parsed}");
    assert_eq!(parsed["results"][0]["case_id"], "pass_case");
    assert_eq!(parsed["results"][0]["passed"], true);
    assert_eq!(parsed["results"][1]["case_id"], "fail_case");
    assert_eq!(parsed["results"][1]["passed"], false);

    // 3. --case pass_case --model override-m exits 0 and routes to override-m
    let pass_eval = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args(["eval", "wf_eval", "--case", "pass_case", "--model", "override-m", "--workspace"])
        .arg(ws.path())
        .arg("--json")
        .output()
        .unwrap();
    assert!(
        pass_eval.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&pass_eval.stdout),
        String::from_utf8_lossy(&pass_eval.stderr)
    );
    let pass_v: serde_json::Value = serde_json::from_slice(&pass_eval.stdout).unwrap();
    assert_eq!(pass_v["passed"], 1, "{pass_v}");
    assert_eq!(pass_v["runs"][0]["model_override"], "override-m");
    assert!(seen_models.lock().unwrap().iter().any(|m| m == "override-m"));

    // 4. Regression diff when previously passing case fails
    std::fs::write(
        ws.path().join("workflows/wf_eval.eval.yaml"),
        r#"workflow: wf_eval
cases:
  - id: pass_case
    input: { prompt: "hello", ticket: "T-1" }
    expect:
      status: completed
      output_contains: ["broken_expectation"]
"#,
    )
    .unwrap();
    let reg_eval = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args(["eval", "wf_eval", "--case", "pass_case", "--workspace"])
        .arg(ws.path())
        .arg("--json")
        .output()
        .unwrap();
    assert!(!reg_eval.status.success());
    let reg_v: serde_json::Value = serde_json::from_slice(&reg_eval.stdout).unwrap();
    assert_eq!(reg_v["results"][0]["diff_status"], "regression", "{reg_v}");
}

#[test]
fn phase10_p2_cli_runs_and_deprecated_sessions_alias() {
    use marklet_core::config::actors::Actor;
    use marklet_core::engine::events::{RunOrigin, RunRecord, RunStatus};
    use marklet_core::llm::TokenUsage;
    use marklet_core::store::turso::{TursoStore, WorkspaceRecord};

    let bin = env!("CARGO_BIN_EXE_marklet");
    let home = TempDirGuard::new("marklet_cli_runs_home");
    let ws = TempDirGuard::new("marklet_cli_runs_ws");
    std::fs::create_dir_all(ws.path().join("config")).unwrap();
    std::fs::create_dir_all(ws.path().join("workflows")).unwrap();
    std::fs::write(ws.path().join("config/tools.yaml"), "tools: []\n").unwrap();
    std::fs::write(
        ws.path().join("workflows/echo_cli.md"),
        "---\nname: echo_cli\nsteps:\n  - id: out\n    type: end\n---\n## out\nok\n",
    )
    .unwrap();

    // 1. Run workflow via CLI -> persisted with origin.kind = "api"
    let run_out = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args([
            "run",
            "echo_cli",
            "--workspace",
            &ws.path().display().to_string(),
            "--input",
            r#"{"q":"cli-api-run"}"#,
            "--no-interactive",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        run_out.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&run_out.stdout),
        String::from_utf8_lossy(&run_out.stderr)
    );
    let cli_run_json: serde_json::Value = serde_json::from_slice(&run_out.stdout).unwrap();
    let cli_trace = cli_run_json["trace_id"].as_str().unwrap().to_string();
    let ws_id = cli_run_json["workspace_id"].as_str().unwrap().to_string();
    assert_eq!(cli_run_json["origin"]["kind"], "api");

    // 2. Seed schedule root, workflow_call child, debug root, and eval root into state.db
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let store = TursoStore::open(&home.path().join("state.db")).await.unwrap();
        let ws_rec = WorkspaceRecord {
            id: ws_id.clone(),
            name: "cli_ws".to_string(),
            path: ws.path().canonicalize().unwrap().to_string_lossy().to_string(),
            created_at: "2026-12-04T10:00:00Z".to_string(),
        };
        store.upsert_workspace(&ws_rec).await.unwrap();
        let mk = |trace_id: &str,
                  source: &str,
                  origin_kind: &str,
                  parent: Option<&str>,
                  ts: &str| RunRecord {
            trace_id: trace_id.to_string(),
            session_id: format!("sess_{trace_id}"),
            workspace_id: ws_id.clone(),
            workspace_name: "cli_ws".to_string(),
            workflow_name: "echo_cli".to_string(),
            source: source.to_string(),
            origin: RunOrigin {
                kind: origin_kind.to_string(),
                trigger_id: None,
                catch_up: false,
            },
            actor: Actor::local(),
            parent_trace_id: parent.map(str::to_string),
            conversation_key: None,
            conversation_owner: None,
            status: RunStatus::Completed,
            input_json: serde_json::json!({ "q": trace_id }),
            final_output: Some("ok".to_string()),
            error: None,
            total_tokens: TokenUsage::default(),
            latency_ms: 5,
            started_at: ts.to_string(),
            finished_at: Some(ts.to_string()),
            recovery_events: Vec::new(),
        };
        store
            .insert_run(&mk(
                "trc_cli_sched",
                "schedule",
                "schedule",
                None,
                "2026-12-04T10:01:00Z",
            ))
            .await
            .unwrap();
        store
            .insert_run(&mk(
                "trc_cli_child",
                "subworkflow:echo_cli",
                "workflow_call",
                Some("trc_cli_sched"),
                "2026-12-04T10:01:05Z",
            ))
            .await
            .unwrap();
        store
            .insert_run(&mk(
                "trc_cli_debug",
                "debug",
                "debug",
                None,
                "2026-12-04T10:02:00Z",
            ))
            .await
            .unwrap();
        store
            .insert_run(&mk(
                "trc_cli_eval",
                "eval",
                "eval",
                None,
                "2026-12-04T10:03:00Z",
            ))
            .await
            .unwrap();
    });

    // 3. `marklet runs` and `marklet sessions` produce identical stdout; `sessions` prints deprecation warning
    let out_runs = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args(["runs", "--workspace", &ws_id])
        .output()
        .unwrap();
    assert!(
        out_runs.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out_runs.stderr)
    );
    let runs_stdout = String::from_utf8_lossy(&out_runs.stdout);
    assert!(out_runs.stderr.is_empty(), "{:?}", String::from_utf8_lossy(&out_runs.stderr));
    assert!(!runs_stdout.contains("SESSION"), "{runs_stdout}");
    assert!(runs_stdout.contains(&cli_trace), "{runs_stdout}");
    assert!(runs_stdout.contains("trc_cli_sched"), "{runs_stdout}");
    assert!(!runs_stdout.contains("trc_cli_child"), "{runs_stdout}");
    assert!(!runs_stdout.contains("trc_cli_debug"), "{runs_stdout}");
    assert!(!runs_stdout.contains("trc_cli_eval"), "{runs_stdout}");

    let out_sessions = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args(["sessions", "--workspace", &ws_id])
        .output()
        .unwrap();
    assert!(out_sessions.status.success());
    assert_eq!(out_sessions.stdout, out_runs.stdout);
    let sess_stderr = String::from_utf8_lossy(&out_sessions.stderr);
    assert!(
        sess_stderr.contains("warning: 'marklet sessions' is deprecated; use 'marklet runs' instead."),
        "{sess_stderr}"
    );

    // 4. --origin and --include-debug filters
    let out_dbg_only = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args(["runs", "--workspace", &ws_id, "--origin", "debug"])
        .output()
        .unwrap();
    assert!(out_dbg_only.status.success());
    let dbg_stdout = String::from_utf8_lossy(&out_dbg_only.stdout);
    assert!(dbg_stdout.contains("trc_cli_debug"), "{dbg_stdout}");
    assert!(!dbg_stdout.contains(&cli_trace), "{dbg_stdout}");
    assert!(!dbg_stdout.contains("trc_cli_sched"), "{dbg_stdout}");

    let out_inc_dbg = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args(["runs", "--workspace", &ws_id, "--include-debug"])
        .output()
        .unwrap();
    assert!(out_inc_dbg.status.success());
    let inc_dbg_stdout = String::from_utf8_lossy(&out_inc_dbg.stdout);
    assert!(inc_dbg_stdout.contains("trc_cli_debug"), "{inc_dbg_stdout}");
    assert!(inc_dbg_stdout.contains(&cli_trace), "{inc_dbg_stdout}");
    assert!(inc_dbg_stdout.contains("trc_cli_sched"), "{inc_dbg_stdout}");
    assert!(!inc_dbg_stdout.contains("trc_cli_eval"), "{inc_dbg_stdout}");

    let out_api_only = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args(["runs", "--workspace", &ws.path().display().to_string(), "--origin", "api"])
        .output()
        .unwrap();
    assert!(out_api_only.status.success());
    let api_stdout = String::from_utf8_lossy(&out_api_only.stdout);
    assert!(api_stdout.contains(&cli_trace), "{api_stdout}");
    assert!(!api_stdout.contains("trc_cli_sched"), "{api_stdout}");
}

#[test]
fn cli_check_validates_workspace_panels_and_rejects_disallowed_ui() {
    let bin = env!("CARGO_BIN_EXE_marklet");
    let home = TempDirGuard::new("marklet_cli_panel_home");
    let ws = TempDirGuard::new("marklet_cli_panel_ws");
    std::fs::create_dir_all(ws.path().join("config")).unwrap();
    std::fs::create_dir_all(ws.path().join("workflows")).unwrap();
    std::fs::create_dir_all(ws.path().join("panels")).unwrap();
    std::fs::write(ws.path().join("config/tools.yaml"), "tools: []\n").unwrap();
    std::fs::write(
        ws.path().join("panels/companion.tsx"),
        marklet_core::panels::starter_panel_template("Companion"),
    )
    .unwrap();

    let ok_out = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args(["check", "--workspace"])
        .arg(ws.path())
        .output()
        .unwrap();
    assert!(
        ok_out.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&ok_out.stdout),
        String::from_utf8_lossy(&ok_out.stderr)
    );
    let ok_stdout = String::from_utf8_lossy(&ok_out.stdout);
    assert!(ok_stdout.contains("OK  panels/companion.tsx"), "{ok_stdout}");

    std::fs::write(
        ws.path().join("panels/bad_panel.tsx"),
        r#"import { View } from "nsh";
export default function BadPanel() {
  return <View><WebView src="https://example.com" /></View>;
}
"#,
    )
    .unwrap();
    let bad_out = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args(["check", "--workspace"])
        .arg(ws.path())
        .output()
        .unwrap();
    assert!(!bad_out.status.success());
    let bad_stdout = String::from_utf8_lossy(&bad_out.stdout);
    assert!(
        bad_stdout.contains("PANEL_DISALLOWED_COMPONENT"),
        "{bad_stdout}"
    );
}

#[test]
fn cli_check_warns_on_unconfigured_schedule_network_and_passes_when_configured() {
    let bin = env!("CARGO_BIN_EXE_marklet");
    let home = TempDirGuard::new("marklet_cli_net_home");
    let ws = TempDirGuard::new("marklet_cli_net_ws");
    std::fs::create_dir_all(ws.path().join("config")).unwrap();
    std::fs::create_dir_all(ws.path().join("workflows")).unwrap();
    std::fs::write(ws.path().join("config/tools.yaml"), "tools: []\n").unwrap();
    std::fs::write(
        ws.path().join("config/models.yaml"),
        "default: mock-smart\nmodels:\n  mock-smart:\n    provider: mock\n    model_id: mock-smart\n",
    )
    .unwrap();
    std::fs::write(
        ws.path().join("workflows/office_sync.md"),
        r#"---
name: office_sync
model: mock-smart
schedule:
  every: "5m"
  network: office
---
Sync on office network.
"#,
    )
    .unwrap();

    // Without global networks.yaml: exit 0 (CI-safe), prints Warning UNKNOWN_SCHEDULE_NETWORK
    let warn_out = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args(["check", "--workspace"])
        .arg(ws.path())
        .output()
        .unwrap();
    assert!(
        warn_out.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&warn_out.stdout),
        String::from_utf8_lossy(&warn_out.stderr)
    );
    let warn_stdout = String::from_utf8_lossy(&warn_out.stdout);
    assert!(
        warn_stdout.contains("WRN office_sync.md:") && warn_stdout.contains("UNKNOWN_SCHEDULE_NETWORK"),
        "{warn_stdout}"
    );

    // Define `office` in global <marklet_home>/config/networks.yaml -> OK with no warning
    std::fs::create_dir_all(home.path().join("config")).unwrap();
    std::fs::write(
        home.path().join("config/networks.yaml"),
        "networks:\n  office:\n    cidrs:\n      - \"10.20.0.0/16\"\n",
    )
    .unwrap();
    let ok_out = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args(["check", "--workspace"])
        .arg(ws.path())
        .output()
        .unwrap();
    assert!(
        ok_out.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&ok_out.stdout),
        String::from_utf8_lossy(&ok_out.stderr)
    );
    let ok_stdout = String::from_utf8_lossy(&ok_out.stdout);
    assert!(ok_stdout.contains("OK  office_sync.md"), "{ok_stdout}");
}

#[test]
fn cli_check_validates_approval_timeout_and_input_7d_window() {
    let bin = env!("CARGO_BIN_EXE_marklet");
    let home = TempDirGuard::new("marklet_cli_m3_chk_home");
    let ws = TempDirGuard::new("marklet_cli_m3_chk_ws");
    std::fs::create_dir_all(ws.path().join("config")).unwrap();
    std::fs::create_dir_all(ws.path().join("workflows")).unwrap();
    std::fs::write(
        ws.path().join("config/tools.yaml"),
        r#"tools:
  - name: ok_gated
    type: bash
    description: Valid 7d approval timeout
    command: echo
    args: ["ok"]
    require_approval: true
    approval_timeout: "7d"
  - name: warn_ungated
    type: bash
    description: Timeout without approval
    command: echo
    args: ["ok"]
    require_approval: false
    approval_timeout: "2h"
"#,
    )
    .unwrap();
    std::fs::write(
        ws.path().join("workflows/input_7d.md"),
        r#"---
name: input_7d
steps:
  - id: ask
    type: input
    timeout: "7d"
    form_schema:
      type: object
      properties:
        note: { type: string }
---
## ask
Provide note.
"#,
    )
    .unwrap();

    // Valid 7d input + 7d approval_timeout + warning on orphan approval_timeout -> exits 0
    let ok_out = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args(["check", "--workspace"])
        .arg(ws.path())
        .output()
        .unwrap();
    assert!(
        ok_out.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&ok_out.stdout),
        String::from_utf8_lossy(&ok_out.stderr)
    );
    let ok_stdout = String::from_utf8_lossy(&ok_out.stdout);
    assert!(
        ok_stdout.contains("APPROVAL_TIMEOUT_WITHOUT_APPROVAL"),
        "{ok_stdout}"
    );
    assert!(ok_stdout.contains("OK  input_7d.md"), "{ok_stdout}");

    // Invalid approval_timeout (8d) -> exits non-zero with INVALID_APPROVAL_TIMEOUT
    std::fs::write(
        ws.path().join("config/tools.yaml"),
        r#"tools:
  - name: bad_gated
    type: bash
    description: Over 7d
    command: echo
    args: ["ok"]
    require_approval: true
    approval_timeout: "8d"
"#,
    )
    .unwrap();
    let bad_out = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args(["check", "--workspace"])
        .arg(ws.path())
        .output()
        .unwrap();
    assert!(!bad_out.status.success(), "expected check failure on 8d approval_timeout");
    let bad_stdout = String::from_utf8_lossy(&bad_out.stdout);
    assert!(bad_stdout.contains("INVALID_APPROVAL_TIMEOUT"), "{bad_stdout}");
}

#[cfg(unix)]
#[tokio::test]
async fn cli_direct_ctrl_c_marks_run_cancelled_and_writes_lease() {
    let bin = env!("CARGO_BIN_EXE_marklet");
    let home = TempDirGuard::new("marklet_cli_m3_sigint_home");
    let ws = TempDirGuard::new("marklet_cli_m3_sigint_ws");
    std::fs::create_dir_all(ws.path().join("config")).unwrap();
    std::fs::create_dir_all(ws.path().join("workflows")).unwrap();
    let started_flag = ws.path().join("started.flag");
    std::fs::write(
        ws.path().join("config/tools.yaml"),
        format!(
            r#"tools:
  - name: sleepy_tool
    type: bash
    description: Sleeps
    command: sh
    args: ["-c", "touch '{}' && sleep 10"]
"#,
            started_flag.display()
        ),
    )
    .unwrap();
    std::fs::write(
        ws.path().join("workflows/sleep_wf.md"),
        r#"---
name: sleep_wf
steps:
  - id: wait_step
    type: tool
    tool: sleepy_tool
---
"#,
    )
    .unwrap();

    let mut child = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args([
            "run",
            "sleep_wf",
            "--workspace",
            ws.path().to_str().unwrap(),
            "--no-interactive",
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();

    // Wait until the bash tool actually started (avoids racing `ensure_starter_workspace` DDL on state.db)
    for _ in 0..100 {
        if started_flag.exists() {
            break;
        }
        if let Some(status) = child.try_wait().unwrap() {
            let out = child.wait_with_output().unwrap();
            panic!(
                "cli-direct exited early ({status}): stdout={} stderr={}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(started_flag.exists(), "sleepy_tool never started");

    // Send SIGINT (Ctrl-C) while sleepy_tool is running
    let pid = child.id().to_string();
    let _ = Command::new("kill").args(["-INT", &pid]).status();
    let output = child.wait_with_output().unwrap();
    assert!(
        !output.status.success(),
        "SIGINT-cancelled run should exit non-zero"
    );

    let db_path = home.path().join("state.db");
    let store = marklet_core::store::turso::TursoStore::open(&db_path)
        .await
        .unwrap();
    let (runs, _) = store
        .list_runs_page_with_filter(&marklet_core::store::turso::RunListFilter {
            workflow_name: Some("sleep_wf"),
            limit: 10,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(runs.len(), 1, "expected 1 sleep_wf run: {runs:?}");
    let run = &runs[0];
    assert_eq!(
        run.status,
        marklet_core::engine::events::RunStatus::Cancelled,
        "Ctrl-C in cli-direct must mark run Cancelled: {run:?}"
    );
    let (exec_id, lease_exp) = store
        .get_run_lease_meta(&run.trace_id)
        .await
        .unwrap()
        .expect("lease metadata present");
    assert!(
        exec_id
            .as_deref()
            .is_some_and(|e| e.starts_with("cli-direct:")),
        "expected cli-direct executor_id: {exec_id:?}"
    );
    assert!(lease_exp.is_some(), "expected lease_expires_at to be set");
}

#[test]
fn cli_schema_export_and_from_run_partial_replay_work_offline() {
    let bin = env!("CARGO_BIN_EXE_marklet");
    let schema_out = TempDirGuard::new("marklet_cli_schemas");

    // 1. Export all JSON schemas to directory
    let sc_out = Command::new(bin)
        .args(["schema", "--out"])
        .arg(schema_out.path())
        .output()
        .unwrap();
    assert!(
        sc_out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&sc_out.stderr)
    );
    for fname in [
        "workspace.schema.json",
        "models.schema.json",
        "connections.schema.json",
        "tools.schema.json",
        "workflow-frontmatter.schema.json",
    ] {
        let p = schema_out.path().join(fname);
        assert!(p.is_file(), "missing schema `{fname}`");
        let parsed: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(parsed["type"], "object", "{fname}");
    }

    // 2. Offline `marklet run --from-run <trace_id> --from-step <step_id>`
    let home = TempDirGuard::new("marklet_cli_rerun_home");
    let ws = TempDirGuard::new("marklet_cli_rerun_ws");
    let hit_file = ws.path().join("s1_count.txt");
    std::fs::create_dir_all(ws.path().join("config")).unwrap();
    std::fs::create_dir_all(ws.path().join("workflows")).unwrap();
    std::fs::write(
        ws.path().join("config/tools.yaml"),
        format!(
            r#"tools:
  - name: first_step
    type: bash
    description: First step
    command: sh
    args: ["-c", "echo run >> '{}' && printf '{{\"val\":\"alpha\"}}'"]
  - name: second_step
    type: bash
    description: Second step
    command: sh
    args: ["-c", "printf 'res={{{{v}}}}'"]
"#,
            hit_file.display()
        ),
    )
    .unwrap();
    std::fs::write(
        ws.path().join("workflows/pipe.md"),
        r#"---
name: pipe
steps:
  - id: first
    type: tool
    tool: first_step
  - id: second
    type: tool
    tool: second_step
    args:
      v: "{{steps.first.output.val}}"
    terminal: true
---
"#,
    )
    .unwrap();

    let run1 = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args([
            "run",
            "pipe",
            "--workspace",
            ws.path().to_str().unwrap(),
            "--no-interactive",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        run1.status.success(),
        "run1 stderr={}",
        String::from_utf8_lossy(&run1.stderr)
    );
    let r1_json: serde_json::Value =
        serde_json::from_str(&String::from_utf8_lossy(&run1.stdout)).unwrap();
    let trc1 = r1_json["trace_id"].as_str().unwrap();
    assert_eq!(std::fs::read_to_string(&hit_file).unwrap().lines().count(), 1);

    let run2 = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args([
            "run",
            "pipe",
            "--workspace",
            ws.path().to_str().unwrap(),
            "--from-run",
            trc1,
            "--from-step",
            "second",
            "--no-interactive",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        run2.status.success(),
        "run2 stderr={}",
        String::from_utf8_lossy(&run2.stderr)
    );
    let r2_json: serde_json::Value =
        serde_json::from_str(&String::from_utf8_lossy(&run2.stdout)).unwrap();
    assert_eq!(r2_json["origin"]["kind"], "debug", "{r2_json}");
    assert_eq!(r2_json["final_output"], "res=alpha");
    assert_eq!(
        std::fs::read_to_string(&hit_file).unwrap().lines().count(),
        1,
        "first step must not re-run when resuming from second"
    );
}

#[tokio::test]
async fn cli_workspace_export_and_import_roundtrip_registers_and_validates() {
    let bin = env!("CARGO_BIN_EXE_marklet");
    let src_home = TempDirGuard::new("marklet_export_src_home");
    let src_ws = TempDirGuard::new("marklet_export_src_ws");
    std::fs::create_dir_all(src_ws.path().join("config")).unwrap();
    std::fs::create_dir_all(src_ws.path().join("workflows")).unwrap();
    std::fs::create_dir_all(src_ws.path().join("scripts")).unwrap();

    std::fs::write(src_ws.path().join(".env"), "GH_API_KEY=secret-must-not-export\n").unwrap();
    std::fs::write(
        src_ws.path().join("config/tools.yaml"),
        r#"tools:
  - name: check_env
    type: bash
    requires_bins: [sh]
    description: Print tag
    command: sh
    env:
      TOKEN: "${GH_API_KEY}"
    args: ["-c", "echo ok"]
"#,
    )
    .unwrap();
    std::fs::write(
        src_ws.path().join("workflows/daily.md"),
        r#"---
name: daily
steps:
  - id: check
    type: tool
    tool: check_env
    terminal: true
---
"#,
    )
    .unwrap();

    let pack_dir = TempDirGuard::new("marklet_exported_dir_pack");
    let exp_out = Command::new(bin)
        .env("MARKLET_HOME", src_home.path())
        .args(["export", "--workspace"])
        .arg(src_ws.path())
        .arg("--out")
        .arg(pack_dir.path())
        .output()
        .unwrap();
    assert!(
        exp_out.status.success(),
        "export stderr={}",
        String::from_utf8_lossy(&exp_out.stderr)
    );
    let exp_stdout = String::from_utf8_lossy(&exp_out.stdout);
    assert!(exp_stdout.contains("Required secrets: GH_API_KEY"), "{exp_stdout}");
    assert!(exp_stdout.contains("Required binaries: sh"), "{exp_stdout}");
    assert!(pack_dir.path().join("marklet-pack.json").is_file());
    assert!(!pack_dir.path().join(".env").exists());

    let dst_home = TempDirGuard::new("marklet_import_dst_home");
    let dst_ws = TempDirGuard::new("marklet_import_dst_ws");
    let imp_out = Command::new(bin)
        .env("MARKLET_HOME", dst_home.path())
        .args(["import"])
        .arg(pack_dir.path())
        .arg("--into")
        .arg(dst_ws.path())
        .args(["--name", "Imported GitHub"])
        .output()
        .unwrap();
    assert!(
        imp_out.status.success(),
        "import stderr={}",
        String::from_utf8_lossy(&imp_out.stderr)
    );
    let imp_stdout = String::from_utf8_lossy(&imp_out.stdout);
    assert!(imp_stdout.contains("Missing secrets"), "{imp_stdout}");
    assert!(imp_stdout.contains("GH_API_KEY"), "{imp_stdout}");
    assert!(dst_ws.path().join("scripts/marklet-env.d.ts").is_file());

    // Workspace registered in destination state.db
    let store = marklet_core::store::turso::TursoStore::open(&dst_home.path().join("state.db"))
        .await
        .unwrap();
    let canon_dst = dst_ws
        .path()
        .canonicalize()
        .unwrap()
        .to_string_lossy()
        .to_string();
    let rec = store
        .get_workspace_by_path(&canon_dst)
        .await
        .unwrap()
        .expect("workspace registered in state.db");
    assert_eq!(rec.name, "Imported GitHub");

    // Imported workspace passes `marklet check`
    let chk_out = Command::new(bin)
        .env("MARKLET_HOME", dst_home.path())
        .args(["check", "--workspace"])
        .arg(dst_ws.path())
        .output()
        .unwrap();
    assert!(
        chk_out.status.success(),
        "check stdout={}\nstderr={}",
        String::from_utf8_lossy(&chk_out.stdout),
        String::from_utf8_lossy(&chk_out.stderr)
    );
}

#[test]
fn cli_identity_init_and_show() {
    let bin = env!("CARGO_BIN_EXE_marklet");
    let home = TempDirGuard::new("marklet_cli_identity_home");

    // `show` before init fails cleanly
    let show_before = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args(["identity", "show"])
        .output()
        .unwrap();
    assert!(!show_before.status.success());

    // `init --agent-id` creates keypair + metadata
    let init_out = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args(["identity", "init", "--agent-id", "cli-test-node", "--json"])
        .output()
        .unwrap();
    assert!(
        init_out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&init_out.stderr)
    );
    let init_val: serde_json::Value = serde_json::from_slice(&init_out.stdout).unwrap();
    assert_eq!(init_val["agent_id"], serde_json::json!("cli-test-node"));
    let pk1 = init_val["public_key"].as_str().unwrap().to_string();
    assert!(!pk1.is_empty());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(home.path().join("identity/ed25519.key"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }

    // Re-running `init` without `--force` fails
    let init_dup = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args(["identity", "init"])
        .output()
        .unwrap();
    assert!(!init_dup.status.success());

    // `init --force` rotates public_key while preserving agent_id
    let rotate_out = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args(["identity", "init", "--force", "--json"])
        .output()
        .unwrap();
    assert!(rotate_out.status.success());
    let rotate_val: serde_json::Value = serde_json::from_slice(&rotate_out.stdout).unwrap();
    assert_eq!(rotate_val["agent_id"], serde_json::json!("cli-test-node"));
    let pk2 = rotate_val["public_key"].as_str().unwrap().to_string();
    assert_ne!(pk2, pk1);

    // `show --json` prints rotated identity + fingerprint
    let show_out = Command::new(bin)
        .env("MARKLET_HOME", home.path())
        .args(["identity", "show", "--json"])
        .output()
        .unwrap();
    assert!(show_out.status.success());
    let show_val: serde_json::Value = serde_json::from_slice(&show_out.stdout).unwrap();
    assert_eq!(show_val["agent_id"], serde_json::json!("cli-test-node"));
    assert_eq!(show_val["public_key"], serde_json::json!(pk2));
    assert!(show_val["fingerprint"]
        .as_str()
        .unwrap()
        .starts_with("SHA256:"));
}

struct ChildGuard(Option<std::process::Child>);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn free_local_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

fn wait_http_ok(addr: std::net::SocketAddr) {
    use std::io::{Read, Write};
    for _ in 0..80 {
        if let Ok(mut stream) = std::net::TcpStream::connect_timeout(
            &addr,
            std::time::Duration::from_millis(100),
        ) {
            let _ = stream.write_all(
                b"GET /_relay/v1/health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
            );
            let mut buf = String::new();
            let _ = stream.read_to_string(&mut buf);
            if buf.starts_with("HTTP/1.1 200") {
                return;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    panic!("timed out waiting for HTTP {addr}");
}

#[test]
fn cli_hub_relay_db_and_serve_flags() {
    let bin = env!("CARGO_BIN_EXE_marklet");
    let hub_home = TempDirGuard::new("marklet_cli_hub_home");
    let peer_home = TempDirGuard::new("marklet_cli_peer_home");
    let db_path = hub_home.path().join("hub.db");
    let admin_tok = "cli-hub-admin-secret";

    // Initialize peer identity
    let init_peer = Command::new(bin)
        .env("MARKLET_HOME", peer_home.path())
        .args(["identity", "init", "--agent-id", "cli-peer-node", "--json"])
        .output()
        .unwrap();
    assert!(init_peer.status.success());
    let peer_id_json: serde_json::Value = serde_json::from_slice(&init_peer.stdout).unwrap();
    let peer_pk = peer_id_json["public_key"].as_str().unwrap().to_string();

    // Start `marklet relay --db --admin-token`
    let relay_port = free_local_port();
    let relay_url = format!("http://127.0.0.1:{relay_port}");
    let relay_child = Command::new(bin)
        .env("MARKLET_HOME", hub_home.path())
        .args([
            "relay",
            "--host",
            "127.0.0.1",
            "--port",
            &relay_port.to_string(),
            "--db",
            db_path.to_str().unwrap(),
            "--admin-token",
            admin_tok,
        ])
        .spawn()
        .unwrap();
    let mut relay_guard = ChildGuard(Some(relay_child));
    wait_http_ok(std::net::SocketAddr::from(([127, 0, 0, 1], relay_port)));

    // `marklet hub allow`
    let allow_out = Command::new(bin)
        .env("MARKLET_HOME", hub_home.path())
        .args([
            "hub",
            "allow",
            "cli-peer-node",
            "--public-key",
            &peer_pk,
            "--hub-url",
            &relay_url,
            "--admin-token",
            admin_tok,
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        allow_out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&allow_out.stderr)
    );
    let allow_val: serde_json::Value = serde_json::from_slice(&allow_out.stdout).unwrap();
    assert_eq!(allow_val["agent_id"], serde_json::json!("cli-peer-node"));
    assert_eq!(allow_val["status"], serde_json::json!("active"));

    // Start `marklet serve --hub-url --agent-id`
    let serve_port = free_local_port();
    let serve_child = Command::new(bin)
        .env("MARKLET_HOME", peer_home.path())
        .args([
            "serve",
            "--host",
            "127.0.0.1",
            "--port",
            &serve_port.to_string(),
            "--hub-url",
            &relay_url,
            "--agent-id",
            "cli-peer-node",
        ])
        .spawn()
        .unwrap();
    let mut serve_guard = ChildGuard(Some(serve_child));

    // Poll `marklet hub agents --json` until cli-peer-node reports online=true
    let mut saw_online = false;
    for _ in 0..80 {
        let agents_out = Command::new(bin)
            .env("MARKLET_HOME", hub_home.path())
            .args([
                "hub",
                "agents",
                "--hub-url",
                &relay_url,
                "--admin-token",
                admin_tok,
                "--json",
            ])
            .output()
            .unwrap();
        if agents_out.status.success() {
            if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&agents_out.stdout) {
                if val["agents"]
                    .as_array()
                    .is_some_and(|arr| {
                        arr.iter()
                            .any(|a| a["agent_id"] == "cli-peer-node" && a["online"] == true)
                    })
                {
                    saw_online = true;
                    break;
                }
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(75));
    }
    assert!(saw_online, "expected cli-peer-node online via marklet serve --hub-url");

    // Stop serve and restart relay on the SAME --db path to verify SQLite persistence
    if let Some(mut c) = serve_guard.0.take() {
        let _ = c.kill();
        let _ = c.wait();
    }
    if let Some(mut c) = relay_guard.0.take() {
        let _ = c.kill();
        let _ = c.wait();
    }

    let relay_port2 = free_local_port();
    let relay_url2 = format!("http://127.0.0.1:{relay_port2}");
    let relay_child2 = Command::new(bin)
        .env("MARKLET_HOME", hub_home.path())
        .args([
            "relay",
            "--host",
            "127.0.0.1",
            "--port",
            &relay_port2.to_string(),
            "--db",
            db_path.to_str().unwrap(),
            "--admin-token",
            admin_tok,
        ])
        .spawn()
        .unwrap();
    let _relay_guard2 = ChildGuard(Some(relay_child2));
    wait_http_ok(std::net::SocketAddr::from(([127, 0, 0, 1], relay_port2)));

    let agents_after_restart = Command::new(bin)
        .env("MARKLET_HOME", hub_home.path())
        .args([
            "hub",
            "agents",
            "--hub-url",
            &relay_url2,
            "--admin-token",
            admin_tok,
            "--json",
        ])
        .output()
        .unwrap();
    assert!(agents_after_restart.status.success());
    let after_val: serde_json::Value =
        serde_json::from_slice(&agents_after_restart.stdout).unwrap();
    assert!(after_val["agents"]
        .as_array()
        .unwrap()
        .iter()
        .any(|a| a["agent_id"] == "cli-peer-node"));

    // `marklet hub revoke`
    let revoke_out = Command::new(bin)
        .env("MARKLET_HOME", hub_home.path())
        .args([
            "hub",
            "revoke",
            "cli-peer-node",
            "--hub-url",
            &relay_url2,
            "--admin-token",
            admin_tok,
            "--json",
        ])
        .output()
        .unwrap();
    assert!(revoke_out.status.success());
    let revoke_val: serde_json::Value = serde_json::from_slice(&revoke_out.stdout).unwrap();
    assert_eq!(revoke_val["status"], serde_json::json!("revoked"));

    let agents_after_revoke = Command::new(bin)
        .env("MARKLET_HOME", hub_home.path())
        .args([
            "hub",
            "agents",
            "--hub-url",
            &relay_url2,
            "--admin-token",
            admin_tok,
            "--json",
        ])
        .output()
        .unwrap();
    assert!(agents_after_revoke.status.success());
    let revoked_list: serde_json::Value =
        serde_json::from_slice(&agents_after_revoke.stdout).unwrap();
    assert!(!revoked_list["agents"]
        .as_array()
        .unwrap()
        .iter()
        .any(|a| a["agent_id"] == "cli-peer-node"));
}
