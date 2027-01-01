use marklet_core::config::preferences::{QuickRunPresetConfig, UserPreferencesFile};
use marklet_daemon::{DaemonConfig, DaemonState};
use serde_json::{json, Value};
use tempfile::TempDir;

#[tokio::test]
async fn daemon_widgets_crud_snapshot_presets_refresh_and_shutdown() {
    let home = TempDir::new().unwrap();
    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 5_000,
    })
    .await
    .unwrap();

    // 1. Debounced snapshot writer persists <marklet_home>/widgets/snapshot.json
    state.notify_widget_snapshot_dirty();
    let snap_path = state.widget_snapshot_path();
    let mut initial_snap_raw = None;
    for _ in 0..30 {
        if let Ok(raw) = std::fs::read_to_string(&snap_path) {
            initial_snap_raw = Some(raw);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(80)).await;
    }
    let initial_snap: Value =
        serde_json::from_str(&initial_snap_raw.expect("expected initial snapshot.json")).unwrap();
    assert_eq!(initial_snap["schemaVersion"], 1);
    assert!(initial_snap["daemonPid"].as_u64().is_some());
    assert!(initial_snap["workspaces"]
        .as_array()
        .unwrap()
        .iter()
        .any(|w| w["id"] == "starter"));

    // 2. Configure deterministic TS sandbox tool + fast workflow + quick-run presets in TempDir
    let starter = state.store.get_workspace("starter").await.unwrap().unwrap();
    let ws_path = std::path::PathBuf::from(&starter.path);
    std::fs::create_dir_all(ws_path.join("config")).unwrap();
    std::fs::create_dir_all(ws_path.join("workflows")).unwrap();
    std::fs::write(
        ws_path.join("config/tools.yaml"),
        r#"tools:
  - name: refresh_deploy_card
    type: ts
    runtime: sandbox
    description: "Refresh deploy card via ctx.widgets.upsert"
    code: |
      export default async function (input: { note?: string }, ctx: { widgets: any }) {
        return await ctx.widgets.upsert("deploy-card", {
          title: "Deploy Card Synced",
          template: "metrics",
          staleAfter: "5m",
          refreshWorkflow: { name: "refresh_widget_wf", input: { note: input.note ?? "refreshed" } },
          metrics: [{ label: "Deploys", value: "19", delta: "+1", sparkline: [10, 14, 19] }],
          summary: input.note ?? "refreshed",
        });
      }
    timeout_ms: 5000
"#,
    )
    .unwrap();
    std::fs::write(
        ws_path.join("workflows/refresh_widget_wf.md"),
        r#"---
name: refresh_widget_wf
description: Fast deterministic card refresh workflow
input_schema:
  type: object
  properties:
    note:
      type: string
      default: synced
steps:
  - id: sync_card
    type: tool
    tool: refresh_deploy_card
    args:
      note: "{{input.note}}"
    terminal: true
---
"#,
    )
    .unwrap();
    state.reload_workspace("starter").await.unwrap();

    let mut prefs = UserPreferencesFile::default();
    prefs.quick_run_presets = vec![
        QuickRunPresetConfig {
            id: "preset_direct".to_string(),
            title: "Direct Sync".to_string(),
            workflow: "refresh_widget_wf".to_string(),
            workspace: Some("starter".to_string()),
            input: json!({ "note": "direct" }),
            pinned: true,
            use_clipboard: false,
            created_at: "2027-01-01T00:00:00Z".to_string(),
        },
        QuickRunPresetConfig {
            id: "preset_clip".to_string(),
            title: "Clipboard Sync".to_string(),
            workflow: "refresh_widget_wf".to_string(),
            workspace: Some("starter".to_string()),
            input: json!({}),
            pinned: true,
            use_clipboard: true,
            created_at: "2027-01-01T00:00:00Z".to_string(),
        },
    ];
    let (pref_st, pref_raw) = state
        .in_process_request(
            "PUT",
            "/api/v1/preferences",
            Some(serde_json::to_string(&prefs).unwrap()),
        )
        .await
        .unwrap();
    assert_eq!(pref_st, 200, "{pref_raw}");

    // 3. Upsert cards via PUT /api/v1/workspaces/{id}/widgets/{widget_id}
    let (put1_st, put1_raw) = state
        .in_process_request(
            "PUT",
            "/api/v1/workspaces/starter/widgets/deploy-card",
            Some(
                json!({
                    "template": "metrics",
                    "title": "Deploy Card",
                    "staleAfter": "5m",
                    "refreshWorkflow": {
                        "name": "refresh_widget_wf",
                        "input": { "note": "via-refresh" }
                    },
                    "metrics": [
                        { "label": "Deploys", "value": "12", "sparkline": [1.0, 2.0, 3.0] }
                    ]
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(put1_st, 200, "{put1_raw}");
    let put1_val: Value = serde_json::from_str(&put1_raw).unwrap();
    assert_eq!(put1_val["card"]["widgetId"], "deploy-card");
    assert_eq!(put1_val["card"]["staleAfterMs"], 300_000);

    let (put2_st, put2_raw) = state
        .in_process_request(
            "PUT",
            "/api/v1/workspaces/starter/widgets/static-note",
            Some(
                json!({
                    "template": "text",
                    "title": "Static Note",
                    "summary": "No refresh workflow"
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(put2_st, 200, "{put2_raw}");

    // 4. Read / list / snapshot / reload endpoints
    let (get_st, get_raw) = state
        .in_process_request(
            "GET",
            "/api/v1/workspaces/starter/widgets/deploy-card",
            None,
        )
        .await
        .unwrap();
    assert_eq!(get_st, 200, "{get_raw}");
    assert_eq!(
        serde_json::from_str::<Value>(&get_raw).unwrap()["card"]["spec"]["title"],
        "Deploy Card"
    );

    let (list_st, list_raw) = state
        .in_process_request("GET", "/api/v1/widgets?workspace_id=starter", None)
        .await
        .unwrap();
    assert_eq!(list_st, 200, "{list_raw}");
    let list_val: Value = serde_json::from_str(&list_raw).unwrap();
    assert_eq!(list_val["cards"].as_array().unwrap().len(), 2);

    let (empty_st, empty_raw) = state
        .in_process_request("GET", "/api/v1/widgets?workspace_id=missing", None)
        .await
        .unwrap();
    assert_eq!(empty_st, 200, "{empty_raw}");
    assert_eq!(
        serde_json::from_str::<Value>(&empty_raw).unwrap()["cards"]
            .as_array()
            .unwrap()
            .len(),
        0
    );

    let (snap_st, snap_raw) = state
        .in_process_request("GET", "/api/v1/widgets/snapshot", None)
        .await
        .unwrap();
    assert_eq!(snap_st, 200, "{snap_raw}");
    let snap_val: Value = serde_json::from_str(&snap_raw).unwrap();
    assert!(snap_val["snapshot"]["customCards"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["widgetId"] == "deploy-card"));
    let quick_runs = snap_val["snapshot"]["quickRuns"].as_array().unwrap();
    let direct_qr = quick_runs.iter().find(|q| q["id"] == "preset_direct").unwrap();
    let clip_qr = quick_runs.iter().find(|q| q["id"] == "preset_clip").unwrap();
    assert_eq!(direct_qr["canDirectRun"], true);
    assert_eq!(clip_qr["canDirectRun"], false);

    let (rel_st, rel_raw) = state
        .in_process_request("POST", "/api/v1/widgets/reload", None)
        .await
        .unwrap();
    assert_eq!(rel_st, 200, "{rel_raw}");
    assert_eq!(
        serde_json::from_str::<Value>(&rel_raw).unwrap()["card_count"],
        2
    );

    // 5. Refresh card action: configured -> 200 updates card, unconfigured -> 400
    let (ref_ok_st, ref_ok_raw) = state
        .in_process_request(
            "POST",
            "/api/v1/widgets/actions/refresh-card",
            Some(
                json!({
                    "workspace_id": "starter",
                    "widget_id": "deploy-card"
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(ref_ok_st, 200, "{ref_ok_raw}");
    let ref_ok_val: Value = serde_json::from_str(&ref_ok_raw).unwrap();
    assert_eq!(ref_ok_val["started"], true);
    assert_eq!(ref_ok_val["status"], "completed");
    assert_eq!(ref_ok_val["card"]["spec"]["title"], "Deploy Card Synced");
    assert_eq!(ref_ok_val["card"]["spec"]["summary"], "via-refresh");

    let (ref_bad_st, ref_bad_raw) = state
        .in_process_request(
            "POST",
            "/api/v1/widgets/actions/refresh-card",
            Some(
                json!({
                    "workspace_id": "starter",
                    "widget_id": "static-note"
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(ref_bad_st, 400, "{ref_bad_raw}");

    // 6. Quick run preset action: direct -> 200 started, clipboard -> 400
    let (run_ok_st, run_ok_raw) = state
        .in_process_request(
            "POST",
            "/api/v1/widgets/actions/run-preset",
            Some(json!({ "preset_id": "preset_direct" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(run_ok_st, 200, "{run_ok_raw}");
    let run_ok_val: Value = serde_json::from_str(&run_ok_raw).unwrap();
    assert_eq!(run_ok_val["started"], true);
    assert_eq!(run_ok_val["status"], "completed");

    let (run_bad_st, run_bad_raw) = state
        .in_process_request(
            "POST",
            "/api/v1/widgets/actions/run-preset",
            Some(json!({ "preset_id": "preset_clip" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(run_bad_st, 400, "{run_bad_raw}");

    // 7. Delete card -> 200 deleted=true, follow-up GET -> 404
    let (del_st, del_raw) = state
        .in_process_request(
            "DELETE",
            "/api/v1/workspaces/starter/widgets/deploy-card",
            None,
        )
        .await
        .unwrap();
    assert_eq!(del_st, 200, "{del_raw}");
    assert_eq!(
        serde_json::from_str::<Value>(&del_raw).unwrap()["deleted"],
        true
    );

    let (missing_st, _) = state
        .in_process_request(
            "GET",
            "/api/v1/workspaces/starter/widgets/deploy-card",
            None,
        )
        .await
        .unwrap();
    assert_eq!(missing_st, 404);

    // 8. Graceful shutdown writes offline snapshot (no daemonPid / daemonUrl)
    state.shutdown().await;
    let offline_raw = std::fs::read_to_string(&snap_path).unwrap();
    let offline_snap: Value = serde_json::from_str(&offline_raw).unwrap();
    assert!(offline_snap.get("daemonPid").is_none() || offline_snap["daemonPid"].is_null());
    assert!(offline_snap.get("daemonUrl").is_none() || offline_snap["daemonUrl"].is_null());
    assert!(offline_snap["customCards"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["widgetId"] == "static-note"));
}
