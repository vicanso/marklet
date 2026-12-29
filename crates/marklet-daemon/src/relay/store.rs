use std::path::{Path, PathBuf};

use marklet_core::config::actors::Actor;
use marklet_core::config::identity::validate_agent_id;
use marklet_core::store::db::{Builder, Connection, Database, Value as DbValue};
use serde_json::{json, Value};
use tokio::sync::Mutex;

const HUB_SCHEMA_SQL: &str = "
CREATE TABLE IF NOT EXISTS agents (
  id TEXT PRIMARY KEY,
  public_key TEXT NOT NULL,
  status TEXT NOT NULL DEFAULT 'active',
  lan_urls TEXT NOT NULL DEFAULT '[]',
  egress_hash TEXT NOT NULL DEFAULT '',
  card TEXT NOT NULL DEFAULT '{}',
  mcp_tools TEXT NOT NULL DEFAULT '[]',
  updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS pending_tasks (
  task_id TEXT PRIMARY KEY,
  target_id TEXT NOT NULL,
  caller_id TEXT NOT NULL,
  auth_header TEXT NOT NULL,
  payload TEXT NOT NULL,
  enqueued_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_pending_target_time
  ON pending_tasks(target_id, enqueued_at ASC);

CREATE TABLE IF NOT EXISTS task_snapshots (
  task_id TEXT NOT NULL,
  target_id TEXT NOT NULL,
  caller_id TEXT NOT NULL,
  state TEXT NOT NULL,
  task_json TEXT NOT NULL,
  updated_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL,
  PRIMARY KEY (target_id, task_id)
);
CREATE INDEX IF NOT EXISTS idx_snapshots_expires
  ON task_snapshots(expires_at ASC);

CREATE TABLE IF NOT EXISTS caller_verifiers (
  token_sha256 TEXT PRIMARY KEY,
  actor_json TEXT NOT NULL,
  updated_at INTEGER NOT NULL
);
";

#[derive(Debug, Clone)]
pub struct StoredAgentRow {
    pub id: String,
    pub public_key: String,
    pub status: String,
    pub lan_urls: Vec<String>,
    pub egress_hash: String,
    pub card: Value,
    pub mcp_tools: Vec<Value>,
    pub display_name: Option<String>,
    pub updated_at: i64,
}

#[derive(Debug, Clone)]
pub struct StoredPendingTask {
    pub task_id: String,
    pub target_id: String,
    pub caller_id: String,
    pub auth_header: String,
    pub payload: String,
    pub enqueued_at: i64,
    pub expires_at: i64,
    pub expires_at_ms: i64,
    pub workspace_id: Option<String>,
    pub verified_actor: Option<Actor>,
}

#[derive(Debug, Clone)]
pub struct StoredTaskSnapshot {
    pub task_id: String,
    pub target_id: String,
    pub caller_id: String,
    pub state: String,
    pub task_json: Value,
    pub updated_at: i64,
    pub expires_at: i64,
    pub expires_at_ms: i64,
}

pub enum EnqueueOfflineResult {
    Enqueued,
    DuplicateSameCaller(Value),
    CallerConflict,
}

struct TempDbGuard(Option<PathBuf>);

impl Drop for TempDbGuard {
    fn drop(&mut self) {
        if let Some(ref p) = self.0 {
            let _ = std::fs::remove_file(p);
            let _ = std::fs::remove_file(format!("{}-wal", p.display()));
            let _ = std::fs::remove_file(format!("{}-shm", p.display()));
        }
    }
}

/// SQLite persistence layer for the Hub (`agents`, `pending_tasks`, `task_snapshots`, `caller_verifiers`)
/// backed by `turso_core` via `marklet_core::store::db`.
pub struct HubSqliteStore {
    _temp_guard: TempDbGuard,
    _db: Database,
    conn: Mutex<Connection>,
}

impl HubSqliteStore {
    pub async fn open(db_path: Option<&Path>) -> Result<Self, String> {
        let mut temp_path: Option<PathBuf> = None;
        let path_str = match db_path {
            Some(path) => {
                if let Some(parent) = path.parent() {
                    if !parent.as_os_str().is_empty() {
                        std::fs::create_dir_all(parent).map_err(|e| {
                            format!("failed to create hub db dir `{}`: {e}", parent.display())
                        })?;
                    }
                }
                path.to_string_lossy().to_string()
            }
            None => {
                let p = std::env::temp_dir().join(format!(
                    "marklet-hub-{}.db",
                    uuid::Uuid::new_v4().simple()
                ));
                temp_path = Some(p.clone());
                p.to_string_lossy().to_string()
            }
        };

        let db = Builder::new_local(&path_str)
            .experimental_vacuum(true)
            .build()
            .await
            .map_err(|e| format!("failed to open hub sqlite db `{path_str}`: {e}"))?;
        let conn = db.connect().map_err(|e| e.to_string())?;
        let _ = conn.busy_timeout(std::time::Duration::from_secs(5));
        let _ = conn.pragma_update("journal_mode", "WAL").await;
        let _ = conn.pragma_update("synchronous", "NORMAL").await;
        conn.execute_batch(HUB_SCHEMA_SQL)
            .await
            .map_err(|e| format!("failed to init hub sqlite schema: {e}"))?;

        ensure_column(&conn, "agents", "display_name", "TEXT").await?;
        ensure_column(&conn, "pending_tasks", "expires_at_ms", "INTEGER NOT NULL DEFAULT 0").await?;
        ensure_column(&conn, "pending_tasks", "verified_actor_json", "TEXT").await?;
        ensure_column(&conn, "pending_tasks", "workspace_id", "TEXT").await?;
        ensure_column(&conn, "task_snapshots", "expires_at_ms", "INTEGER NOT NULL DEFAULT 0").await?;

        Ok(Self {
            _temp_guard: TempDbGuard(temp_path),
            _db: db,
            conn: Mutex::new(conn),
        })
    }

    pub async fn upsert_admin_agent(
        &self,
        agent_id: &str,
        public_key: &str,
        status: &str,
        display_name: Option<&str>,
        now_ms: i64,
    ) -> Result<StoredAgentRow, String> {
        let id = validate_agent_id(agent_id)?;
        let conn = self.conn.lock().await;
        conn.execute(
            "INSERT INTO agents (id, public_key, status, lan_urls, egress_hash, card, mcp_tools, updated_at, display_name)
             VALUES (?1, ?2, ?3, '[]', '', '{}', '[]', ?4, ?5)
             ON CONFLICT(id) DO UPDATE SET
               public_key = excluded.public_key,
               status = excluded.status,
               updated_at = excluded.updated_at,
               display_name = COALESCE(excluded.display_name, agents.display_name)",
            vec![
                DbValue::from(id.as_str()),
                DbValue::from(public_key),
                DbValue::from(status),
                DbValue::from(now_ms),
                DbValue::from(display_name.map(ToString::to_string)),
            ],
        )
        .await
        .map_err(|e| e.to_string())?;
        drop(conn);
        self.get_agent(&id)
            .await?
            .ok_or_else(|| "upserted agent missing".to_string())
    }

    pub async fn ensure_legacy_agent_active(
        &self,
        agent_id: &str,
        egress_hash: &str,
        now_ms: i64,
    ) -> Result<(), String> {
        let conn = self.conn.lock().await;
        conn.execute(
            "INSERT INTO agents (id, public_key, status, lan_urls, egress_hash, card, mcp_tools, updated_at)
             VALUES (?1, '', 'active', '[]', ?2, '{}', '[]', ?3)
             ON CONFLICT(id) DO UPDATE SET
               egress_hash = excluded.egress_hash,
               updated_at = excluded.updated_at
             WHERE agents.status != 'revoked'",
            vec![
                DbValue::from(agent_id),
                DbValue::from(egress_hash),
                DbValue::from(now_ms),
            ],
        )
        .await
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub async fn update_agent_egress(
        &self,
        agent_id: &str,
        egress_hash: &str,
        now_ms: i64,
    ) -> Result<(), String> {
        let conn = self.conn.lock().await;
        conn.execute(
            "UPDATE agents SET egress_hash = ?1, updated_at = ?2 WHERE id = ?3",
            vec![
                DbValue::from(egress_hash),
                DbValue::from(now_ms),
                DbValue::from(agent_id),
            ],
        )
        .await
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub async fn update_agent_registration(
        &self,
        agent_id: &str,
        lan_urls: &[String],
        egress_hash: &str,
        card: &Value,
        mcp_tools: &[Value],
        now_ms: i64,
    ) -> Result<(), String> {
        let lan_json = serde_json::to_string(lan_urls).unwrap_or_else(|_| "[]".to_string());
        let card_json = serde_json::to_string(card).unwrap_or_else(|_| "{}".to_string());
        let tools_json = serde_json::to_string(mcp_tools).unwrap_or_else(|_| "[]".to_string());
        let conn = self.conn.lock().await;
        conn.execute(
            "UPDATE agents
             SET lan_urls = ?1, egress_hash = ?2, card = ?3, mcp_tools = ?4, updated_at = ?5
             WHERE id = ?6 AND status = 'active'",
            vec![
                DbValue::from(lan_json),
                DbValue::from(egress_hash),
                DbValue::from(card_json),
                DbValue::from(tools_json),
                DbValue::from(now_ms),
                DbValue::from(agent_id),
            ],
        )
        .await
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub async fn revoke_agent(
        &self,
        agent_id: &str,
        now_ms: i64,
        now_iso: &str,
    ) -> Result<usize, String> {
        let id = validate_agent_id(agent_id)?;
        let conn = self.conn.lock().await;
        conn.execute("BEGIN", ()).await.map_err(|e| e.to_string())?;

        let res: Result<usize, String> = async {
            conn.execute(
                "INSERT INTO agents (id, public_key, status, lan_urls, egress_hash, card, mcp_tools, updated_at)
                 VALUES (?1, '', 'revoked', '[]', '', '{}', '[]', ?2)
                 ON CONFLICT(id) DO UPDATE SET
                   status = 'revoked',
                   lan_urls = '[]',
                   egress_hash = '',
                   updated_at = excluded.updated_at",
                vec![DbValue::from(id.as_str()), DbValue::from(now_ms)],
            )
            .await
            .map_err(|e| e.to_string())?;

            let mut rows = conn
                .query(
                    "SELECT task_id FROM pending_tasks WHERE target_id = ?1",
                    vec![DbValue::from(id.as_str())],
                )
                .await
                .map_err(|e| e.to_string())?;
            let mut purged_ids = Vec::new();
            while let Some(r) = rows.next().await.map_err(|e| e.to_string())? {
                purged_ids.push(row_str(&r, 0)?);
            }
            drop(rows);

            conn.execute(
                "DELETE FROM pending_tasks WHERE target_id = ?1",
                vec![DbValue::from(id.as_str())],
            )
            .await
            .map_err(|e| e.to_string())?;

            for task_id in &purged_ids {
                let snap_row = {
                    let mut srows = conn
                        .query(
                            "SELECT task_json FROM task_snapshots WHERE target_id = ?1 AND task_id = ?2",
                            vec![DbValue::from(id.as_str()), DbValue::from(task_id.as_str())],
                        )
                        .await
                        .map_err(|e| e.to_string())?;
                    srows
                        .next()
                        .await
                        .map_err(|e| e.to_string())?
                        .map(|r| row_str(&r, 0))
                        .transpose()?
                };
                let mut task_val = snap_row
                    .and_then(|s| serde_json::from_str::<Value>(&s).ok())
                    .unwrap_or_else(|| json!({ "id": task_id, "kind": "task", "artifacts": [] }));
                task_val["status"] = json!({
                    "state": "failed",
                    "message": {
                        "role": "agent",
                        "parts": [{ "kind": "text", "text": "peer_revoked: target agent key was revoked" }]
                    },
                    "timestamp": now_iso
                });
                let tj = serde_json::to_string(&task_val).unwrap_or_else(|_| "{}".to_string());
                conn.execute(
                    "UPDATE task_snapshots SET state = 'failed', task_json = ?1, updated_at = ?2
                     WHERE target_id = ?3 AND task_id = ?4",
                    vec![
                        DbValue::from(tj),
                        DbValue::from(now_ms),
                        DbValue::from(id.as_str()),
                        DbValue::from(task_id.as_str()),
                    ],
                )
                .await
                .map_err(|e| e.to_string())?;
            }

            Ok(purged_ids.len())
        }
        .await;

        match res {
            Ok(count) => {
                conn.execute("COMMIT", ()).await.map_err(|e| e.to_string())?;
                Ok(count)
            }
            Err(err) => {
                let _ = conn.execute("ROLLBACK", ()).await;
                Err(err)
            }
        }
    }

    pub async fn get_agent(&self, agent_id: &str) -> Result<Option<StoredAgentRow>, String> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                "SELECT id, public_key, status, lan_urls, egress_hash, card, mcp_tools, updated_at, display_name
                 FROM agents WHERE id = ?1",
                vec![DbValue::from(agent_id)],
            )
            .await
            .map_err(|e| e.to_string())?;
        let Some(row) = rows.next().await.map_err(|e| e.to_string())? else {
            return Ok(None);
        };
        Ok(Some(row_to_agent(&row)?))
    }

    pub async fn list_agents(&self, status_filter: Option<&str>) -> Result<Vec<StoredAgentRow>, String> {
        let conn = self.conn.lock().await;
        let mut rows = match status_filter {
            Some(status) => {
                conn.query(
                    "SELECT id, public_key, status, lan_urls, egress_hash, card, mcp_tools, updated_at, display_name
                     FROM agents WHERE status = ?1 ORDER BY id ASC",
                    vec![DbValue::from(status)],
                )
                .await
                .map_err(|e| e.to_string())?
            }
            None => {
                conn.query(
                    "SELECT id, public_key, status, lan_urls, egress_hash, card, mcp_tools, updated_at, display_name
                     FROM agents ORDER BY id ASC",
                    (),
                )
                .await
                .map_err(|e| e.to_string())?
            }
        };
        let mut out = Vec::new();
        while let Some(row) = rows.next().await.map_err(|e| e.to_string())? {
            out.push(row_to_agent(&row)?);
        }
        Ok(out)
    }

    pub async fn replace_caller_verifiers(
        &self,
        verifiers: &[(String, Actor)],
        now_ms: i64,
    ) -> Result<(), String> {
        let conn = self.conn.lock().await;
        for (sha, actor) in verifiers {
            if actor.is_local() || actor.id.eq_ignore_ascii_case("local") {
                continue;
            }
            let actor_json = serde_json::to_string(actor).map_err(|e| e.to_string())?;
            conn.execute(
                "INSERT INTO caller_verifiers (token_sha256, actor_json, updated_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(token_sha256) DO UPDATE SET
                   actor_json = excluded.actor_json,
                   updated_at = excluded.updated_at",
                vec![
                    DbValue::from(sha.as_str()),
                    DbValue::from(actor_json),
                    DbValue::from(now_ms),
                ],
            )
            .await
            .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub async fn lookup_caller_verifier(&self, token_sha256: &str) -> Result<Option<Actor>, String> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                "SELECT actor_json FROM caller_verifiers WHERE token_sha256 = ?1",
                vec![DbValue::from(token_sha256)],
            )
            .await
            .map_err(|e| e.to_string())?;
        let Some(row) = rows.next().await.map_err(|e| e.to_string())? else {
            return Ok(None);
        };
        let raw = row_str(&row, 0)?;
        let actor: Actor = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        if actor.is_local() || actor.id.eq_ignore_ascii_case("local") {
            return Ok(None);
        }
        Ok(Some(actor))
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn enqueue_offline_task(
        &self,
        task_id: &str,
        target_id: &str,
        caller_id: &str,
        auth_header: &str,
        payload: &str,
        task_json: &Value,
        enqueued_at_secs: i64,
        expires_at_secs: i64,
        expires_at_ms: i64,
        now_ms: i64,
        workspace_id: Option<&str>,
        verified_actor: Option<&Actor>,
    ) -> Result<EnqueueOfflineResult, String> {
        let conn = self.conn.lock().await;
        conn.execute("BEGIN", ()).await.map_err(|e| e.to_string())?;

        let res: Result<EnqueueOfflineResult, String> = async {
            let mut snap_rows = conn
                .query(
                    "SELECT caller_id, task_json FROM task_snapshots WHERE target_id = ?1 AND task_id = ?2",
                    vec![DbValue::from(target_id), DbValue::from(task_id)],
                )
                .await
                .map_err(|e| e.to_string())?;
            if let Some(row) = snap_rows.next().await.map_err(|e| e.to_string())? {
                let existing_caller = row_str(&row, 0)?;
                let existing_json_str = row_str(&row, 1)?;
                drop(snap_rows);
                if existing_caller != caller_id {
                    return Ok(EnqueueOfflineResult::CallerConflict);
                }
                let val = serde_json::from_str(&existing_json_str).unwrap_or_else(|_| task_json.clone());
                return Ok(EnqueueOfflineResult::DuplicateSameCaller(val));
            }
            drop(snap_rows);

            let mut pend_rows = conn
                .query(
                    "SELECT target_id, caller_id FROM pending_tasks WHERE task_id = ?1",
                    vec![DbValue::from(task_id)],
                )
                .await
                .map_err(|e| e.to_string())?;
            if let Some(row) = pend_rows.next().await.map_err(|e| e.to_string())? {
                let existing_target = row_str(&row, 0)?;
                let existing_caller = row_str(&row, 1)?;
                drop(pend_rows);
                if existing_target != target_id || existing_caller != caller_id {
                    return Ok(EnqueueOfflineResult::CallerConflict);
                }
                return Ok(EnqueueOfflineResult::DuplicateSameCaller(task_json.clone()));
            }
            drop(pend_rows);

            let actor_json = verified_actor.and_then(|a| serde_json::to_string(a).ok());
            let ws_val = workspace_id.map(ToString::to_string);
            conn.execute(
                "INSERT OR IGNORE INTO pending_tasks
                 (task_id, target_id, caller_id, auth_header, payload, enqueued_at, expires_at, expires_at_ms, verified_actor_json, workspace_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                vec![
                    DbValue::from(task_id),
                    DbValue::from(target_id),
                    DbValue::from(caller_id),
                    DbValue::from(auth_header),
                    DbValue::from(payload),
                    DbValue::from(enqueued_at_secs),
                    DbValue::from(expires_at_secs),
                    DbValue::from(expires_at_ms),
                    DbValue::from(actor_json),
                    DbValue::from(ws_val),
                ],
            )
            .await
            .map_err(|e| e.to_string())?;

            let tj = serde_json::to_string(task_json).unwrap_or_else(|_| "{}".to_string());
            conn.execute(
                "INSERT OR IGNORE INTO task_snapshots
                 (task_id, target_id, caller_id, state, task_json, updated_at, expires_at, expires_at_ms)
                 VALUES (?1, ?2, ?3, 'submitted', ?4, ?5, ?6, ?7)",
                vec![
                    DbValue::from(task_id),
                    DbValue::from(target_id),
                    DbValue::from(caller_id),
                    DbValue::from(tj),
                    DbValue::from(now_ms),
                    DbValue::from(expires_at_secs),
                    DbValue::from(expires_at_ms),
                ],
            )
            .await
            .map_err(|e| e.to_string())?;

            Ok(EnqueueOfflineResult::Enqueued)
        }
        .await;

        match res {
            Ok(outcome) => {
                conn.execute("COMMIT", ()).await.map_err(|e| e.to_string())?;
                Ok(outcome)
            }
            Err(err) => {
                let _ = conn.execute("ROLLBACK", ()).await;
                Err(err)
            }
        }
    }

    pub async fn list_pending_tasks_for_target(
        &self,
        target_id: &str,
        now_ms: i64,
    ) -> Result<Vec<StoredPendingTask>, String> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                "SELECT task_id, target_id, caller_id, auth_header, payload, enqueued_at, expires_at, expires_at_ms, verified_actor_json, workspace_id
                 FROM pending_tasks
                 WHERE target_id = ?1 AND (expires_at_ms <= 0 OR expires_at_ms > ?2)
                 ORDER BY enqueued_at ASC, rowid ASC",
                vec![DbValue::from(target_id), DbValue::from(now_ms)],
            )
            .await
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().await.map_err(|e| e.to_string())? {
            let actor_json = row_opt_str(&row, 8)?;
            let workspace_id = row_opt_str(&row, 9)?;
            out.push(StoredPendingTask {
                task_id: row_str(&row, 0)?,
                target_id: row_str(&row, 1)?,
                caller_id: row_str(&row, 2)?,
                auth_header: row_str(&row, 3)?,
                payload: row_str(&row, 4)?,
                enqueued_at: row_i64(&row, 5)?,
                expires_at: row_i64(&row, 6)?,
                expires_at_ms: row_i64(&row, 7)?,
                workspace_id,
                verified_actor: actor_json.and_then(|s| serde_json::from_str(&s).ok()),
            });
        }
        Ok(out)
    }

    pub async fn count_pending_tasks(&self, target_id: Option<&str>, now_ms: i64) -> Result<usize, String> {
        let conn = self.conn.lock().await;
        let mut rows = match target_id {
            Some(tid) => conn
                .query(
                    "SELECT COUNT(*) FROM pending_tasks WHERE target_id = ?1 AND (expires_at_ms <= 0 OR expires_at_ms > ?2)",
                    vec![DbValue::from(tid), DbValue::from(now_ms)],
                )
                .await
                .map_err(|e| e.to_string())?,
            None => conn
                .query(
                    "SELECT COUNT(*) FROM pending_tasks WHERE expires_at_ms <= 0 OR expires_at_ms > ?1",
                    vec![DbValue::from(now_ms)],
                )
                .await
                .map_err(|e| e.to_string())?,
        };
        let Some(row) = rows.next().await.map_err(|e| e.to_string())? else {
            return Ok(0);
        };
        Ok(row_i64(&row, 0)?.max(0) as usize)
    }

    pub async fn ack_offline_task(
        &self,
        target_id: &str,
        task_id: &str,
        state: &str,
        task_json: &Value,
        terminal: bool,
        now_ms: i64,
        expires_at_secs: i64,
        expires_at_ms: i64,
    ) -> Result<(), String> {
        let conn = self.conn.lock().await;
        let tj = serde_json::to_string(task_json).unwrap_or_else(|_| "{}".to_string());
        if terminal || state == "working" {
            conn.execute(
                "DELETE FROM pending_tasks WHERE target_id = ?1 AND task_id = ?2",
                vec![DbValue::from(target_id), DbValue::from(task_id)],
            )
            .await
            .map_err(|e| e.to_string())?;
        }

        if terminal {
            conn.execute(
                "UPDATE task_snapshots
                 SET state = ?1, task_json = ?2, updated_at = ?3,
                     expires_at = MAX(expires_at, ?4),
                     expires_at_ms = MAX(expires_at_ms, ?5)
                 WHERE target_id = ?6 AND task_id = ?7 AND state != 'expired'",
                vec![
                    DbValue::from(state),
                    DbValue::from(tj),
                    DbValue::from(now_ms),
                    DbValue::from(expires_at_secs),
                    DbValue::from(expires_at_ms),
                    DbValue::from(target_id),
                    DbValue::from(task_id),
                ],
            )
            .await
            .map_err(|e| e.to_string())?;
        } else {
            conn.execute(
                "UPDATE task_snapshots
                 SET state = ?1, task_json = ?2, updated_at = ?3
                 WHERE target_id = ?4 AND task_id = ?5
                   AND state NOT IN ('completed', 'failed', 'rejected', 'canceled', 'expired')",
                vec![
                    DbValue::from(state),
                    DbValue::from(tj),
                    DbValue::from(now_ms),
                    DbValue::from(target_id),
                    DbValue::from(task_id),
                ],
            )
            .await
            .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub async fn upsert_task_snapshot(
        &self,
        target_id: &str,
        task_id: &str,
        caller_id: Option<&str>,
        state: &str,
        task_json: &Value,
        now_ms: i64,
        expires_at_secs: i64,
        expires_at_ms: i64,
        terminal: bool,
    ) -> Result<(), String> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                "SELECT caller_id, state FROM task_snapshots WHERE target_id = ?1 AND task_id = ?2",
                vec![DbValue::from(target_id), DbValue::from(task_id)],
            )
            .await
            .map_err(|e| e.to_string())?;
        let existing = rows
            .next()
            .await
            .map_err(|e| e.to_string())?
            .map(|r| Ok::<_, String>((row_str(&r, 0)?, row_str(&r, 1)?)))
            .transpose()?;
        drop(rows);

        let tj = serde_json::to_string(task_json).unwrap_or_else(|_| "{}".to_string());
        if let Some((existing_caller, existing_state)) = existing {
            if let Some(cid) = caller_id {
                if !cid.is_empty() && cid != existing_caller {
                    return Err("task_snapshot caller mismatch".to_string());
                }
            }
            if existing_state == "expired" {
                return Ok(());
            }
            let is_existing_terminal = matches!(
                existing_state.as_str(),
                "completed" | "failed" | "rejected" | "canceled"
            );
            if is_existing_terminal && !terminal {
                return Ok(());
            }
            conn.execute(
                "UPDATE task_snapshots
                 SET state = ?1, task_json = ?2, updated_at = ?3,
                     expires_at = MAX(expires_at, ?4),
                     expires_at_ms = MAX(expires_at_ms, ?5)
                 WHERE target_id = ?6 AND task_id = ?7",
                vec![
                    DbValue::from(state),
                    DbValue::from(tj),
                    DbValue::from(now_ms),
                    DbValue::from(expires_at_secs),
                    DbValue::from(expires_at_ms),
                    DbValue::from(target_id),
                    DbValue::from(task_id),
                ],
            )
            .await
            .map_err(|e| e.to_string())?;
        } else if let Some(cid) = caller_id.filter(|s| !s.is_empty()) {
            conn.execute(
                "INSERT INTO task_snapshots
                 (task_id, target_id, caller_id, state, task_json, updated_at, expires_at, expires_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                vec![
                    DbValue::from(task_id),
                    DbValue::from(target_id),
                    DbValue::from(cid),
                    DbValue::from(state),
                    DbValue::from(tj),
                    DbValue::from(now_ms),
                    DbValue::from(expires_at_secs),
                    DbValue::from(expires_at_ms),
                ],
            )
            .await
            .map_err(|e| e.to_string())?;
        }

        if terminal {
            conn.execute(
                "DELETE FROM pending_tasks WHERE target_id = ?1 AND task_id = ?2",
                vec![DbValue::from(target_id), DbValue::from(task_id)],
            )
            .await
            .map_err(|e| e.to_string())?;
        }

        Ok(())
    }

    pub async fn get_task_snapshot(
        &self,
        target_id: &str,
        task_id: &str,
    ) -> Result<Option<StoredTaskSnapshot>, String> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                "SELECT task_id, target_id, caller_id, state, task_json, updated_at, expires_at, expires_at_ms
                 FROM task_snapshots WHERE target_id = ?1 AND task_id = ?2",
                vec![DbValue::from(target_id), DbValue::from(task_id)],
            )
            .await
            .map_err(|e| e.to_string())?;
        let Some(row) = rows.next().await.map_err(|e| e.to_string())? else {
            return Ok(None);
        };
        let tj_raw = row_str(&row, 4)?;
        Ok(Some(StoredTaskSnapshot {
            task_id: row_str(&row, 0)?,
            target_id: row_str(&row, 1)?,
            caller_id: row_str(&row, 2)?,
            state: row_str(&row, 3)?,
            task_json: serde_json::from_str(&tj_raw).unwrap_or(Value::Null),
            updated_at: row_i64(&row, 5)?,
            expires_at: row_i64(&row, 6)?,
            expires_at_ms: row_i64(&row, 7)?,
        }))
    }

    pub async fn cancel_pending_task(
        &self,
        target_id: &str,
        task_id: &str,
        caller_id: &str,
        now_ms: i64,
        now_iso: &str,
    ) -> Result<Option<Value>, String> {
        let conn = self.conn.lock().await;
        conn.execute("BEGIN", ()).await.map_err(|e| e.to_string())?;

        let res: Result<Option<Value>, String> = async {
            let mut rows = conn
                .query(
                    "SELECT caller_id FROM pending_tasks WHERE target_id = ?1 AND task_id = ?2",
                    vec![DbValue::from(target_id), DbValue::from(task_id)],
                )
                .await
                .map_err(|e| e.to_string())?;
            let Some(row) = rows.next().await.map_err(|e| e.to_string())? else {
                drop(rows);
                return Ok(None);
            };
            let owner = row_str(&row, 0)?;
            drop(rows);
            if owner != caller_id {
                return Ok(None);
            }

            conn.execute(
                "DELETE FROM pending_tasks WHERE target_id = ?1 AND task_id = ?2",
                vec![DbValue::from(target_id), DbValue::from(task_id)],
            )
            .await
            .map_err(|e| e.to_string())?;

            let mut snap_rows = conn
                .query(
                    "SELECT task_json FROM task_snapshots WHERE target_id = ?1 AND task_id = ?2",
                    vec![DbValue::from(target_id), DbValue::from(task_id)],
                )
                .await
                .map_err(|e| e.to_string())?;
            let mut task_val = snap_rows
                .next()
                .await
                .map_err(|e| e.to_string())?
                .and_then(|r| row_str(&r, 0).ok())
                .and_then(|s| serde_json::from_str::<Value>(&s).ok())
                .unwrap_or_else(|| json!({ "id": task_id, "kind": "task", "artifacts": [] }));
            task_val["status"] = json!({
                "state": "canceled",
                "message": {
                    "role": "agent",
                    "parts": [{ "kind": "text", "text": "Canceled in Hub queue" }]
                },
                "timestamp": now_iso
            });
            let tj = serde_json::to_string(&task_val).unwrap_or_else(|_| "{}".to_string());
            conn.execute(
                "UPDATE task_snapshots
                 SET state = 'canceled', task_json = ?1, updated_at = ?2
                 WHERE target_id = ?3 AND task_id = ?4",
                vec![
                    DbValue::from(tj),
                    DbValue::from(now_ms),
                    DbValue::from(target_id),
                    DbValue::from(task_id),
                ],
            )
            .await
            .map_err(|e| e.to_string())?;

            Ok(Some(task_val))
        }
        .await;

        match res {
            Ok(out) => {
                conn.execute("COMMIT", ()).await.map_err(|e| e.to_string())?;
                Ok(out)
            }
            Err(err) => {
                let _ = conn.execute("ROLLBACK", ()).await;
                Err(err)
            }
        }
    }

    pub async fn purge_expired(&self, now_ms: i64, now_iso: &str) -> Result<(), String> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                "SELECT target_id, task_id FROM pending_tasks WHERE expires_at_ms > 0 AND expires_at_ms <= ?1",
                vec![DbValue::from(now_ms)],
            )
            .await
            .map_err(|e| e.to_string())?;
        let mut expired = Vec::new();
        while let Some(r) = rows.next().await.map_err(|e| e.to_string())? {
            expired.push((row_str(&r, 0)?, row_str(&r, 1)?));
        }
        drop(rows);

        if !expired.is_empty() {
            conn.execute(
                "DELETE FROM pending_tasks WHERE expires_at_ms > 0 AND expires_at_ms <= ?1",
                vec![DbValue::from(now_ms)],
            )
            .await
            .map_err(|e| e.to_string())?;

            for (target_id, task_id) in expired {
                let err_msg = json!({
                    "state": "failed",
                    "message": {
                        "role": "agent",
                        "parts": [{ "kind": "text", "text": "inbox_expired: task expired in hub queue after TTL" }]
                    },
                    "timestamp": now_iso
                });
                let mut srows = conn
                    .query(
                        "SELECT task_json FROM task_snapshots WHERE target_id = ?1 AND task_id = ?2",
                        vec![DbValue::from(target_id.as_str()), DbValue::from(task_id.as_str())],
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                let mut val = srows
                    .next()
                    .await
                    .map_err(|e| e.to_string())?
                    .and_then(|r| row_str(&r, 0).ok())
                    .and_then(|s| serde_json::from_str::<Value>(&s).ok())
                    .unwrap_or_else(|| json!({ "id": task_id, "kind": "task" }));
                drop(srows);
                val["status"] = err_msg;
                let tj = serde_json::to_string(&val).unwrap_or_else(|_| "{}".to_string());
                conn.execute(
                    "UPDATE task_snapshots SET state = 'expired', task_json = ?1, updated_at = ?2
                     WHERE target_id = ?3 AND task_id = ?4 AND state = 'submitted'",
                    vec![
                        DbValue::from(tj),
                        DbValue::from(now_ms),
                        DbValue::from(target_id.as_str()),
                        DbValue::from(task_id.as_str()),
                    ],
                )
                .await
                .map_err(|e| e.to_string())?;
            }
        }

        // Remove terminal snapshots only after an extra retention grace period past `expires_at_ms`
        conn.execute(
            "DELETE FROM task_snapshots
             WHERE expires_at_ms > 0 AND (expires_at_ms + 60000) <= ?1 AND state != 'submitted'",
            vec![DbValue::from(now_ms)],
        )
        .await
        .map_err(|e| e.to_string())?;

        Ok(())
    }
}

async fn ensure_column(
    conn: &Connection,
    table: &str,
    column: &str,
    col_def: &str,
) -> Result<bool, String> {
    let pragma = format!("PRAGMA table_info({table})");
    let mut rows = conn.query(&pragma, ()).await.map_err(|e| e.to_string())?;
    let mut exists = false;
    while let Some(row) = rows.next().await.map_err(|e| e.to_string())? {
        if row_str(&row, 1)? == column {
            exists = true;
            break;
        }
    }
    drop(rows);
    if !exists {
        let alter = format!("ALTER TABLE {table} ADD COLUMN {column} {col_def}");
        conn.execute(&alter, ()).await.map_err(|e| e.to_string())?;
        return Ok(true);
    }
    Ok(false)
}

fn row_to_agent(row: &marklet_core::store::db::Row) -> Result<StoredAgentRow, String> {
    let lan_raw = row_str(row, 3)?;
    let card_raw = row_str(row, 5)?;
    let tools_raw = row_str(row, 6)?;
    Ok(StoredAgentRow {
        id: row_str(row, 0)?,
        public_key: row_str(row, 1)?,
        status: row_str(row, 2)?,
        lan_urls: serde_json::from_str(&lan_raw).unwrap_or_default(),
        egress_hash: row_str(row, 4)?,
        card: serde_json::from_str(&card_raw).unwrap_or_else(|_| json!({})),
        mcp_tools: serde_json::from_str(&tools_raw).unwrap_or_default(),
        updated_at: row_i64(row, 7)?,
        display_name: row_opt_str(row, 8)?,
    })
}

fn row_str(row: &marklet_core::store::db::Row, idx: usize) -> Result<String, String> {
    match row.get_value(idx).map_err(|e| e.to_string())? {
        DbValue::Text(s) => Ok(s),
        DbValue::Integer(i) => Ok(i.to_string()),
        DbValue::Real(f) => Ok(f.to_string()),
        DbValue::Null => Err(format!("column {idx} is NULL")),
        DbValue::Blob(b) => Ok(String::from_utf8_lossy(&b).to_string()),
    }
}

fn row_opt_str(row: &marklet_core::store::db::Row, idx: usize) -> Result<Option<String>, String> {
    match row.get_value(idx).map_err(|e| e.to_string())? {
        DbValue::Null => Ok(None),
        DbValue::Text(s) => Ok(Some(s)),
        DbValue::Integer(i) => Ok(Some(i.to_string())),
        DbValue::Real(f) => Ok(Some(f.to_string())),
        DbValue::Blob(b) => Ok(Some(String::from_utf8_lossy(&b).to_string())),
    }
}

fn row_i64(row: &marklet_core::store::db::Row, idx: usize) -> Result<i64, String> {
    match row.get_value(idx).map_err(|e| e.to_string())? {
        DbValue::Integer(i) => Ok(i),
        DbValue::Real(f) => Ok(f as i64),
        DbValue::Null => Ok(0),
        other => Err(format!("column {idx} expected int, got {other:?}")),
    }
}
