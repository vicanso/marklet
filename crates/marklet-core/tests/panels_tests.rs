use std::collections::BTreeMap;
use std::fs;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use marklet_core::config::connections::{load_connections_yaml, ConnectionConfig, ConnectionsYamlFile};
use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
use marklet_core::config::workflow::DiagnosticSeverity;
use marklet_core::config::workspace::WorkspaceConfig;
use marklet_core::panels::{
    discover_workspace_panels, load_single_panel_bundle, starter_panel_template,
    transform_tsx_to_ts, validate_workspace_panels, PanelHostCallbacks, PanelNavCommand,
    PanelRuntimeDeps, PanelSessionHandle, PanelUiNode, PanelViewportState, PanelWorkbenchState,
    PanelWorkflowSummary,
};
use marklet_core::registry::ts_strip::strip_typescript_module;
use marklet_core::store::turso::tool_kv::KvScope;
use marklet_core::store::turso::{TursoStore, WorkspaceRecord};
use serde_json::{json, Value};
use tempfile::TempDir;

struct MockPanelCallbacks {
    workflow_runs: Mutex<Vec<(String, Value)>>,
    snapshot_updates: AtomicUsize,
}

impl MockPanelCallbacks {
    fn new() -> Self {
        Self {
            workflow_runs: Mutex::new(Vec::new()),
            snapshot_updates: AtomicUsize::new(0),
        }
    }
}

impl PanelHostCallbacks for MockPanelCallbacks {
    fn list_workflows(
        &self,
        _workspace_id: String,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<PanelWorkflowSummary>, String>> + Send + '_>> {
        Box::pin(async {
            Ok(vec![PanelWorkflowSummary {
                name: "summarize".to_string(),
                title: Some("Summarize".to_string()),
                description: Some("Test summary workflow".to_string()),
            }])
        })
    }

    fn start_workflow_run(
        &self,
        _workspace_id: String,
        _panel_name: String,
        workflow_name: String,
        input: Value,
        _conversation_key: Option<String>,
    ) -> Pin<Box<dyn Future<Output = Result<Value, String>> + Send + '_>> {
        self.workflow_runs
            .lock()
            .unwrap()
            .push((workflow_name.clone(), input));
        Box::pin(async move {
            Ok(json!({
                "traceId": "trc_mock_1",
                "sessionId": "ses_mock_1",
                "status": "queued",
                "workflow": workflow_name,
            }))
        })
    }

    fn on_snapshot_updated(&self, _workspace_id: String, _panel_name: String, _revision: u64) {
        self.snapshot_updates.fetch_add(1, Ordering::SeqCst);
    }
}

fn find_node<'a>(node: &'a PanelUiNode, test_id: &str) -> Option<&'a PanelUiNode> {
    if node.props.get("testID").and_then(|v| v.as_str()) == Some(test_id) {
        return Some(node);
    }
    for child in &node.children {
        if let Some(found) = find_node(child, test_id) {
            return Some(found);
        }
    }
    None
}

fn collect_text(node: &PanelUiNode) -> String {
    let mut out = String::new();
    if let Some(ref t) = node.text {
        out.push_str(t);
    }
    for child in &node.children {
        out.push_str(&collect_text(child));
    }
    out
}

async fn setup_ws(tmp: &TempDir) -> (Arc<TursoStore>, WorkspaceRecord) {
    let store = Arc::new(TursoStore::open(&tmp.path().join("state.db")).await.unwrap());
    let ws = WorkspaceRecord {
        id: "ws_panels".to_string(),
        name: "ws_panels".to_string(),
        path: tmp.path().to_str().unwrap().to_string(),
        created_at: "2026-12-05T00:00:00Z".to_string(),
    };
    store.upsert_workspace(&ws).await.unwrap();
    (store, ws)
}

#[test]
fn tsx_transform_preserves_generics_and_lowers_jsx_lazily() {
    let src = r#"import { signal, Text, View } from "nsh";
interface Item { id: string; label: string }
export default function Demo(ctx: any) {
  const rows = signal<Array<Item>>([{ id: "a", label: "Alpha" }]);
  const open = signal<boolean>(true);
  return (
    <>
      <View class="p-2" style={{ gap: 8 }}>
        <If when={open()} else={<Text>Closed</Text>}>
          <Each of={rows()} key={(r) => r.id}>
            {(item) => <Text testID={item().id}>{item().label}</Text>}
          </Each>
        </If>
        <Separator />
      </View>
    </>
  );
}
"#;
    let (ts_out, tags) = transform_tsx_to_ts(src).expect("transform tsx");
    assert!(tags.iter().any(|t| t == "View"));
    assert!(tags.iter().any(|t| t == "Text"));
    assert!(tags.iter().any(|t| t == "If"));
    assert!(tags.iter().any(|t| t == "Each"));
    assert!(tags.iter().any(|t| t == "Separator"));

    let stripped = strip_typescript_module(&ts_out).expect("strip typescript");
    assert!(stripped.js.contains("__marklet_jsx("), "{}", stripped.js);
    assert!(!stripped.js.contains("<Array<Item>>"), "{}", stripped.js);
}

#[test]
fn validate_workspace_panels_enforces_containment_and_ignores_helpers() {
    let tmp = TempDir::new().unwrap();
    let ws = tmp.path();
    fs::create_dir_all(ws.join("config")).unwrap();
    fs::create_dir_all(ws.join("panels")).unwrap();

    fs::write(
        ws.join("config/connections.yaml"),
        "connections:\n  - name: local_files\n    kind: files\n    access: read\n    root: ./\n",
    )
    .unwrap();
    let conns: ConnectionsYamlFile = load_connections_yaml(ws).unwrap();

    // Underscore helper module should NOT be discovered as a standalone panel entry
    fs::write(
        ws.join("panels/_helper.tsx"),
        r#"import { Text } from "nsh";
export function HelperBadge({ text }: { text: string }) {
  return <Text>{text}</Text>;
}
"#,
    )
    .unwrap();

    fs::write(
        ws.join("panels/good.tsx"),
        r#"import { View } from "nsh";
import { HelperBadge } from "./_helper";
export const panel = { title: "Good", icon: "panel-right", order: 1, connections: ["local_files"] };
export default function GoodPanel() {
  return <View><HelperBadge text="ok" /></View>;
}
"#,
    )
    .unwrap();

    fs::write(
        ws.join("panels/bad_webview.tsx"),
        r#"import { View } from "nsh";
export default function BadWebView() {
  return <View><WebView src="https://example.com" /></View>;
}
"#,
    )
    .unwrap();

    fs::write(
        ws.join("panels/bad_desktop.tsx"),
        r#"import { View } from "nsh";
import { Window } from "nsh/desktop";
export default function BadDesktop() {
  void Window;
  return <View />;
}
"#,
    )
    .unwrap();

    fs::write(
        ws.join("panels/bad_conn.tsx"),
        r#"import { View } from "nsh";
export const panel = { title: "BadConn", connections: ["unknown_conn"] };
export default function BadConn() { return <View />; }
"#,
    )
    .unwrap();

    fs::write(
        ws.join("panels/bad_host.tsx"),
        r#"import { View } from "nsh";
export const panel = { title: "BadHost", allowedHosts: ["https://bad.example/path"] };
export default function BadHost() { return <View />; }
"#,
    )
    .unwrap();

    let (bundles, _all_diags) = discover_workspace_panels(ws, &conns);
    let names: Vec<&str> = bundles.iter().map(|b| b.meta.name.as_str()).collect();
    assert!(!names.contains(&"_helper"), "helper leaked into panel list: {names:?}");
    assert!(names.contains(&"good"), "{names:?}");

    let diags = validate_workspace_panels(ws, &conns);
    let has = |panel: &str, code: &str| {
        diags
            .iter()
            .any(|d| d.panel_name == panel && d.code == code && d.severity == DiagnosticSeverity::Error)
    };
    assert!(!diags.iter().any(|d| d.panel_name == "good"), "{diags:?}");
    assert!(has("bad_webview", "PANEL_DISALLOWED_COMPONENT"), "{diags:?}");
    assert!(has("bad_desktop", "PANEL_IMPORT_NOT_ALLOWED"), "{diags:?}");
    assert!(has("bad_conn", "UNKNOWN_PANEL_CONNECTION"), "{diags:?}");
    assert!(has("bad_host", "INVALID_PANEL_HOST"), "{diags:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn panel_session_reactivity_each_kv_sharing_and_read_only_guards() {
    let tmp = TempDir::new().unwrap();
    let ws = tmp.path();
    fs::create_dir_all(ws.join("config")).unwrap();
    fs::create_dir_all(ws.join("panels")).unwrap();
    fs::create_dir_all(ws.join("files")).unwrap();
    fs::write(ws.join("files/note.txt"), "hello-file").unwrap();

    let db_path = ws.join("orders.sqlite");
    let db = turso::Builder::new_local(db_path.to_str().unwrap())
        .build()
        .await
        .unwrap();
    let sql_conn = db.connect().unwrap();
    sql_conn
        .execute("CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT);", ())
        .await
        .unwrap();
    sql_conn
        .execute("INSERT INTO items (id, name) VALUES (1, 'widget');", ())
        .await
        .unwrap();
    drop(sql_conn);
    drop(db);

    fs::write(
        ws.join("config/connections.yaml"),
        r#"connections:
  - name: rw_db
    kind: sql
    access: read_write
    driver: sqlite
    url: sqlite:orders.sqlite
  - name: rw_files
    kind: files
    access: read_write
    root: ./files
  - name: ext_http
    kind: http
    base_url: http://127.0.0.1:1
"#,
    )
    .unwrap();
    let conns_file = load_connections_yaml(ws).unwrap();

    let (store, _ws_rec) = setup_ws(&tmp).await;

    fs::write(
        ws.join("panels/inspector.tsx"),
        r#"import { signal, Text, View } from "nsh";
import { Button } from "marklet:ui";

export const panel = {
  title: "Inspector",
  icon: "panel-right",
  order: 1,
  connections: ["rw_db", "rw_files", "ext_http"],
  allowedHosts: ["127.0.0.1:1"],
};

function RowCard({ item }: { item: () => { id: string } }) {
  const clicks = signal(0);
  return (
    <View testID={`row-${item().id}`}>
      <Text testID={`row-count-${item().id}`}>{`${item().id}:${clicks()}`}</Text>
      <Button testID={`row-inc-${item().id}`} label="+" onPress={() => clicks.set(clicks() + 1)} />
    </View>
  );
}

export default function InspectorPanel(ctx: PanelCtx) {
  const items = signal<Array<{ id: string }>>([{ id: "a" }]);
  const status = signal("idle");

  return (
    <View>
      <Text testID="wb-wf">{ctx.workbench.selectedWorkflow() ?? "none"}</Text>
      <Text testID="guard-status">{status()}</Text>
      <Each of={items()} key={(it) => it.id}>
        {(it) => <RowCard item={it} />}
      </Each>
      <Button
        testID="prepend-row-btn"
        label="Prepend"
        onPress={() => items.set([{ id: "b" }, ...items()])}
      />
      <Button
        testID="test-ro-btn"
        label="Test RO"
        onPress={async () => {
          const rows = await ctx.conn("rw_db").query("SELECT name FROM items");
          let sqlBlocked = false;
          try {
            await ctx.conn("rw_db").query("INSERT INTO items (id, name) VALUES (2, 'bad')");
          } catch (_) {
            sqlBlocked = true;
          }
          let httpBlocked = false;
          try {
            await ctx.conn("ext_http").request({ method: "POST", path: "/" });
          } catch (_) {
            httpBlocked = true;
          }
          let fileWriteHiddenAndBlocked = typeof (ctx.conn("rw_files") as any).write === "undefined";
          try {
            const rawRes = JSON.parse(
              (globalThis as any).__marklet_conn_call("rw_files", "write", JSON.stringify({ path: "hack.txt", content: "x" })),
            );
            if (rawRes && rawRes.ok) fileWriteHiddenAndBlocked = false;
          } catch (_) {}
          let fetchBlocked = false;
          try {
            await ctx.fetch("http://127.0.0.1:1/", { method: "POST", body: "x" });
          } catch (_) {
            fetchBlocked = true;
          }
          await ctx.kv.set("shared_panel_key", "shared-ok", { scope: "workspace", ttl: "1h" });
          const fTxt = await ctx.conn("rw_files").read("note.txt");
          const row0 = rows && rows.rows && rows.rows[0] ? rows.rows[0] : null;
          const first = row0 ? row0.name : "missing";
          status.set(`read=${first};f=${fTxt && fTxt.content};ro=${sqlBlocked && httpBlocked && fileWriteHiddenAndBlocked && fetchBlocked}`);
        }}
      />
      <Button
        testID="nav-run-btn"
        label="Open Run"
        onPress={() => ctx.workbench.openRun("trc_123")}
      />
    </View>
  );
}
"#,
    )
    .unwrap();

    let (bundle, diags) = load_single_panel_bundle(ws, "inspector", &conns_file).unwrap();
    assert!(diags.is_empty(), "{diags:?}");

    let conns_map: BTreeMap<String, ConnectionConfig> = conns_file
        .connections
        .iter()
        .map(|c| (c.name.clone(), c.clone()))
        .collect();
    let callbacks = Arc::new(MockPanelCallbacks::new());
    let deps = PanelRuntimeDeps {
        workspace_id: "ws_panels".to_string(),
        workspace_dir: ws.to_path_buf(),
        marklet_home: ws.to_path_buf(),
        workspace_config: WorkspaceConfig::default(),
        connections: conns_map,
        resolver: SecretResolver::new(ws.to_path_buf(), Some(ws)),
        redactor: SecretRedactor::new(),
        store: store.clone(),
        rt_handle: tokio::runtime::Handle::current(),
        callbacks: callbacks.clone(),
    };

    let session = PanelSessionHandle::spawn(
        bundle,
        deps,
        PanelWorkbenchState {
            active_section: "overview".to_string(),
            selected_workflow: Some("initial_wf".to_string()),
            selected_run: None,
        },
    );

    let snap0 = session.get_snapshot().await.unwrap();
    let root0 = snap0.root.as_ref().expect("root0");
    assert_eq!(
        collect_text(find_node(root0, "wb-wf").unwrap()),
        "initial_wf"
    );

    // Increment row "a" twice, then prepend row "b": row "a" keeps count=2 via <Each> key retention!
    let inc_a_cb = find_node(root0, "row-inc-a")
        .unwrap()
        .props
        .get("onPress")
        .unwrap()
        .get("__cb")
        .unwrap()
        .as_str()
        .unwrap()
        .to_string();
    session.invoke_event(inc_a_cb.clone(), None).await.unwrap();
    let snap_inc = session.invoke_event(inc_a_cb, None).await.unwrap();
    let prepend_cb = find_node(snap_inc.root.as_ref().unwrap(), "prepend-row-btn")
        .unwrap()
        .props
        .get("onPress")
        .unwrap()
        .get("__cb")
        .unwrap()
        .as_str()
        .unwrap()
        .to_string();
    let snap_prep = session.invoke_event(prepend_cb, None).await.unwrap();
    let root_prep = snap_prep.root.as_ref().unwrap();
    assert_eq!(collect_text(find_node(root_prep, "row-count-a").unwrap()), "a:2");
    assert_eq!(collect_text(find_node(root_prep, "row-count-b").unwrap()), "b:0");

    // Verify workbench reactive signal update
    let snap_wb = session
        .update_workbench(PanelWorkbenchState {
            active_section: "workflows".to_string(),
            selected_workflow: Some("updated_wf".to_string()),
            selected_run: None,
        })
        .await
        .unwrap();
    assert_eq!(
        collect_text(find_node(snap_wb.root.as_ref().unwrap(), "wb-wf").unwrap()),
        "updated_wf"
    );

    // Invoke read-only guard check & shared workspace KV write
    let test_ro_cb = find_node(snap_wb.root.as_ref().unwrap(), "test-ro-btn")
        .unwrap()
        .props
        .get("onPress")
        .unwrap()
        .get("__cb")
        .unwrap()
        .as_str()
        .unwrap()
        .to_string();
    session.invoke_event(test_ro_cb, None).await.unwrap();

    // Poll until async DB/KV ops settle on QuickJS thread
    let mut final_status = String::new();
    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(25)).await;
        let s = session.get_snapshot().await.unwrap();
        let txt = collect_text(find_node(s.root.as_ref().unwrap(), "guard-status").unwrap());
        if txt != "idle" {
            final_status = txt;
            break;
        }
    }
    assert_eq!(final_status, "read=widget;f=hello-file;ro=true");

    // Verify `scope: "workspace"` is readable by workflow tools using KvScope::Workspace
    let stored = store
        .kv_get_scoped("ws_panels", "any_tool", KvScope::Workspace, "shared_panel_key")
        .await
        .unwrap();
    assert_eq!(stored, Some(json!("shared-ok")));

    // Verify ctx.workbench.openRun emits host nav command
    let latest_snap = session.get_snapshot().await.unwrap();
    let nav_cb = find_node(latest_snap.root.as_ref().unwrap(), "nav-run-btn")
        .unwrap()
        .props
        .get("onPress")
        .unwrap()
        .get("__cb")
        .unwrap()
        .as_str()
        .unwrap()
        .to_string();
    let nav_snap = session.invoke_event(nav_cb, None).await.unwrap();
    assert_eq!(
        nav_snap.nav_commands,
        vec![PanelNavCommand::OpenRun {
            trace_id: "trc_123".to_string()
        }]
    );

    session.dispose();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn starter_panel_template_compiles_and_pause_and_timeout_work() {
    let tmp = TempDir::new().unwrap();
    let ws = tmp.path();
    fs::create_dir_all(ws.join("config")).unwrap();
    fs::create_dir_all(ws.join("panels")).unwrap();

    // Verify starter template compiles and mounts cleanly
    fs::write(
        ws.join("panels/starter.tsx"),
        starter_panel_template("My Companion"),
    )
    .unwrap();
    let conns = ConnectionsYamlFile::default();
    let (starter_bundle, starter_diags) =
        load_single_panel_bundle(ws, "starter", &conns).unwrap();
    assert!(starter_diags.is_empty(), "{starter_diags:?}");

    let (store, _ws_rec) = setup_ws(&tmp).await;
    let callbacks = Arc::new(MockPanelCallbacks::new());
    let base_deps = PanelRuntimeDeps {
        workspace_id: "ws_panels".to_string(),
        workspace_dir: ws.to_path_buf(),
        marklet_home: ws.to_path_buf(),
        workspace_config: WorkspaceConfig::default(),
        connections: BTreeMap::new(),
        resolver: SecretResolver::new(ws.to_path_buf(), Some(ws)),
        redactor: SecretRedactor::new(),
        store,
        rt_handle: tokio::runtime::Handle::current(),
        callbacks,
    };

    let starter_sess = PanelSessionHandle::spawn(
        starter_bundle,
        base_deps.clone(),
        PanelWorkbenchState {
            active_section: "overview".to_string(),
            selected_workflow: None,
            selected_run: None,
        },
    );
    let starter_snap = starter_sess.get_snapshot().await.unwrap();
    assert!(starter_snap.error.is_none(), "{:?}", starter_snap.error);
    assert!(find_node(starter_snap.root.as_ref().unwrap(), "starter-panel-note-input").is_some());
    starter_sess.dispose();

    // Verify timer pauses when collapsed and infinite loop interrupts cleanly
    fs::write(
        ws.join("panels/timer_loop.tsx"),
        r#"import { signal, Text, View } from "nsh";
import { Button } from "marklet:ui";
export default function TimerPanel() {
  const ticks = signal(0);
  setInterval(() => ticks.set(ticks() + 1), 25);
  return (
    <View>
      <Text testID="ticks">{String(ticks())}</Text>
      <Button testID="spin-btn" label="Spin" onPress={() => { while (true) {} }} />
    </View>
  );
}
"#,
    )
    .unwrap();
    let (timer_bundle, _) = load_single_panel_bundle(ws, "timer_loop", &conns).unwrap();
    let sess = PanelSessionHandle::spawn(timer_bundle, base_deps, PanelWorkbenchState::default());

    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    let mut t1: usize = 0;
    while std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(30)).await;
        let snap_t1 = sess.get_snapshot().await.unwrap();
        assert!(snap_t1.error.is_none(), "{:?}", snap_t1.error);
        t1 = collect_text(find_node(snap_t1.root.as_ref().unwrap(), "ticks").unwrap())
            .parse()
            .unwrap();
        if t1 >= 1 {
            break;
        }
    }
    assert!(t1 >= 1, "expected timer ticks > 0, got {t1}");

    sess.set_paused(true);
    let paused_ticks: usize = collect_text(
        find_node(sess.get_snapshot().await.unwrap().root.as_ref().unwrap(), "ticks").unwrap(),
    )
    .parse()
    .unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let paused_after: usize = collect_text(
        find_node(sess.get_snapshot().await.unwrap().root.as_ref().unwrap(), "ticks").unwrap(),
    )
    .parse()
    .unwrap();
    assert_eq!(paused_after, paused_ticks, "timer ticked while paused");

    sess.set_paused(false);
    let snap_resumed = sess.get_snapshot().await.unwrap();
    let spin_cb = find_node(snap_resumed.root.as_ref().unwrap(), "spin-btn")
        .unwrap()
        .props
        .get("onPress")
        .unwrap()
        .get("__cb")
        .unwrap()
        .as_str()
        .unwrap()
        .to_string();
    let err_snap = sess.invoke_event(spin_cb, None).await.unwrap();
    assert!(err_snap.error.is_some(), "expected interrupt error: {err_snap:?}");
    sess.dispose();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn if_and_each_dispose_child_cleanups_and_timers_without_leaks() {
    let tmp = TempDir::new().unwrap();
    let ws = tmp.path();
    fs::create_dir_all(ws.join("config")).unwrap();
    fs::create_dir_all(ws.join("panels")).unwrap();

    fs::write(
        ws.join("panels/lifecycle.tsx"),
        r#"import { cleanup, Each, If, signal, Text, View } from "nsh";
import { Button } from "marklet:ui";

let nextInstanceId = 1;

function IfChild(props: { onCleanupCount: () => void; onTick: () => void }) {
  const id = nextInstanceId++;
  const localClicks = signal(0);
  setInterval(() => props.onTick(), 20);
  cleanup(() => props.onCleanupCount());
  return (
    <View>
      <Text testID="if-child-info">{`${id}:${localClicks()}`}</Text>
      <Button testID="if-child-inc" label="Inc" onPress={() => localClicks.update((n) => n + 1)} />
    </View>
  );
}

function EachRow(props: { id: string; onCleanupCount: () => void; onRowTick: () => void }) {
  const clicks = signal(0);
  setInterval(() => props.onRowTick(), 20);
  cleanup(() => props.onCleanupCount());
  return (
    <View>
      <Text testID={`row-info-${props.id}`}>{`${props.id}:${clicks()}`}</Text>
      <Button testID={`row-inc-${props.id}`} label="Inc" onPress={() => clicks.update((n) => n + 1)} />
    </View>
  );
}

export default function LifecyclePanel() {
  const showIf = signal(true);
  const ifCleanups = signal(0);
  const ifTicks = signal(0);
  const rows = signal(["a", "b"]);
  const rowCleanups = signal(0);
  const rowTicks = signal(0);

  return (
    <View>
      <Text testID="if-cleanups">{String(ifCleanups())}</Text>
      <Text testID="if-ticks">{String(ifTicks())}</Text>
      <Text testID="row-cleanups">{String(rowCleanups())}</Text>
      <Text testID="row-ticks">{String(rowTicks())}</Text>
      <Button testID="toggle-if" label="Toggle" onPress={() => showIf.update((v) => !v)} />
      <Button testID="remove-a" label="RemoveA" onPress={() => rows.set(["b"])} />
      <If when={showIf()}>
        <IfChild
          onCleanupCount={() => ifCleanups.update((n) => n + 1)}
          onTick={() => ifTicks.update((n) => n + 1)}
        />
      </If>
      <Each of={rows()} key={(r) => r}>
        {(item) => (
          <EachRow
            id={item()}
            onCleanupCount={() => rowCleanups.update((n) => n + 1)}
            onRowTick={() => rowTicks.update((n) => n + 1)}
          />
        )}
      </Each>
    </View>
  );
}
"#,
    )
    .unwrap();

    let conns = ConnectionsYamlFile::default();
    let (bundle, diags) = load_single_panel_bundle(ws, "lifecycle", &conns).unwrap();
    assert!(diags.is_empty(), "{diags:?}");

    let (store, _ws_rec) = setup_ws(&tmp).await;
    let deps = PanelRuntimeDeps {
        workspace_id: "ws_panels".to_string(),
        workspace_dir: ws.to_path_buf(),
        marklet_home: ws.to_path_buf(),
        workspace_config: WorkspaceConfig::default(),
        connections: BTreeMap::new(),
        resolver: SecretResolver::new(ws.to_path_buf(), Some(ws)),
        redactor: SecretRedactor::new(),
        store,
        rt_handle: tokio::runtime::Handle::current(),
        callbacks: Arc::new(MockPanelCallbacks::new()),
    };
    let sess = PanelSessionHandle::spawn(bundle, deps, PanelWorkbenchState::default());

    let get_cb = |snap: &marklet_core::panels::PanelStateSnapshot, test_id: &str| -> String {
        find_node(snap.root.as_ref().unwrap(), test_id)
            .unwrap()
            .props
            .get("onPress")
            .unwrap()
            .get("__cb")
            .unwrap()
            .as_str()
            .unwrap()
            .to_string()
    };
    let get_num = |snap: &marklet_core::panels::PanelStateSnapshot, test_id: &str| -> usize {
        collect_text(find_node(snap.root.as_ref().unwrap(), test_id).unwrap())
            .parse()
            .unwrap()
    };

    let snap0 = sess.get_snapshot().await.unwrap();
    assert!(snap0.error.is_none(), "{:?}", snap0.error);
    assert_eq!(
        collect_text(find_node(snap0.root.as_ref().unwrap(), "if-child-info").unwrap()),
        "1:0"
    );

    // Increment both `<If>` child state and surviving `<Each>` row "b"
    let snap1 = sess
        .invoke_event(get_cb(&snap0, "if-child-inc"), None)
        .await
        .unwrap();
    assert_eq!(
        collect_text(find_node(snap1.root.as_ref().unwrap(), "if-child-info").unwrap()),
        "1:1"
    );
    let snap2 = sess
        .invoke_event(get_cb(&snap1, "row-inc-b"), None)
        .await
        .unwrap();
    assert_eq!(
        collect_text(find_node(snap2.root.as_ref().unwrap(), "row-info-b").unwrap()),
        "b:1"
    );

    // Wait for `<If>` child interval to fire at least once
    tokio::time::sleep(Duration::from_millis(60)).await;
    let before_off = sess.get_snapshot().await.unwrap();
    assert!(get_num(&before_off, "if-ticks") >= 1);

    // Toggle `<If>` off -> cleanup runs & interval stops
    let off_snap = sess
        .invoke_event(get_cb(&before_off, "toggle-if"), None)
        .await
        .unwrap();
    assert_eq!(get_num(&off_snap, "if-cleanups"), 1);
    assert!(find_node(off_snap.root.as_ref().unwrap(), "if-child-info").is_none());
    let ticks_at_off = get_num(&off_snap, "if-ticks");
    tokio::time::sleep(Duration::from_millis(90)).await;
    let still_off = sess.get_snapshot().await.unwrap();
    assert_eq!(
        get_num(&still_off, "if-ticks"),
        ticks_at_off,
        "IfChild setInterval continued ticking after <If> unmounted"
    );

    // Toggle `<If>` back on -> mounts fresh instance ("2:0", NOT stale "1:1")
    let on_snap = sess
        .invoke_event(get_cb(&still_off, "toggle-if"), None)
        .await
        .unwrap();
    assert_eq!(
        collect_text(find_node(on_snap.root.as_ref().unwrap(), "if-child-info").unwrap()),
        "2:0"
    );

    // Remove row "a" from `<Each>` -> row cleanup runs, row "b" retains state
    let rm_snap = sess
        .invoke_event(get_cb(&on_snap, "remove-a"), None)
        .await
        .unwrap();
    assert_eq!(get_num(&rm_snap, "row-cleanups"), 1);
    assert!(find_node(rm_snap.root.as_ref().unwrap(), "row-info-a").is_none());
    assert_eq!(
        collect_text(find_node(rm_snap.root.as_ref().unwrap(), "row-info-b").unwrap()),
        "b:1"
    );

    sess.dispose();
}

#[tokio::test]
async fn sandboxed_panel_receives_reactive_viewport_state() {
    let tmp = TempDir::new().unwrap();
    let ws = tmp.path();
    fs::create_dir_all(ws.join("panels")).unwrap();
    fs::write(
        ws.join("panels/adaptive.tsx"),
        r#"import { Text, View } from "nsh";

export const panel = {
  title: "Adaptive",
  icon: "activity",
  order: 1,
};

export default function AdaptivePanel(ctx: PanelCtx) {
  return (
    <View>
      <Text testID="vp-state">{`${ctx.viewport.detached() ? "detached" : "docked"}:${ctx.viewport.width()}x${ctx.viewport.height()}`}</Text>
    </View>
  );
}
"#,
    )
    .unwrap();

    let conns = ConnectionsYamlFile::default();
    let (bundle, diags) = load_single_panel_bundle(ws, "adaptive", &conns).unwrap();
    assert!(diags.is_empty(), "{diags:?}");

    let (store, _ws_rec) = setup_ws(&tmp).await;
    let deps = PanelRuntimeDeps {
        workspace_id: "ws_panels".to_string(),
        workspace_dir: ws.to_path_buf(),
        marklet_home: ws.to_path_buf(),
        workspace_config: WorkspaceConfig::default(),
        connections: BTreeMap::new(),
        resolver: SecretResolver::new(ws.to_path_buf(), Some(ws)),
        redactor: SecretRedactor::new(),
        store,
        rt_handle: tokio::runtime::Handle::current(),
        callbacks: Arc::new(MockPanelCallbacks::new()),
    };

    let sess = PanelSessionHandle::spawn_with_viewport(
        bundle,
        deps,
        PanelWorkbenchState::default(),
        PanelViewportState {
            detached: false,
            width: 420,
            height: 700,
        },
    );

    let snap0 = sess.get_snapshot().await.unwrap();
    assert!(snap0.error.is_none(), "{:?}", snap0.error);
    assert_eq!(
        collect_text(find_node(snap0.root.as_ref().unwrap(), "vp-state").unwrap()),
        "docked:420x700"
    );

    let snap1 = sess
        .update_viewport(PanelViewportState {
            detached: true,
            width: 1080,
            height: 760,
        })
        .await
        .unwrap();
    assert!(snap1.error.is_none(), "{:?}", snap1.error);
    assert_eq!(
        collect_text(find_node(snap1.root.as_ref().unwrap(), "vp-state").unwrap()),
        "detached:1080x760"
    );

    sess.dispose();
}
