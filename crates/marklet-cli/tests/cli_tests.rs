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
