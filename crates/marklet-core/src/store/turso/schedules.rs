use std::collections::HashMap;

use chrono::Utc;
use crate::store::db::{params, Value};

use super::rows::{query_all, query_optional, row_str};
use super::TursoStore;

impl TursoStore {
    /// Returns the persisted UTC RFC 3339 `last_fire_at` for one Schedule Rule, if seeded.
    pub async fn get_schedule_rule_last_fire(
        &self,
        workspace_id: &str,
        workflow_name: &str,
        rule_key: &str,
    ) -> Result<Option<String>, String> {
        let conn = self.read_conn().await;
        query_optional(
            &conn,
            "SELECT last_fire_at FROM schedule_rule_state WHERE workspace_id = ?1 AND workflow_name = ?2 AND rule_key = ?3",
            params![workspace_id, workflow_name, rule_key],
            |row| row_str(row, 0),
        )
        .await
    }

    /// Lists all persisted `(workspace_id, workflow_name, rule_key) -> last_fire_at` rows,
    /// optionally scoped to one workspace.
    pub async fn list_schedule_rule_states(
        &self,
        workspace_id: Option<&str>,
    ) -> Result<HashMap<(String, String, String), String>, String> {
        let conn = self.read_conn().await;
        let ws_filter = workspace_id
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "all");
        let rows = if let Some(ws) = ws_filter {
            query_all(
                &conn,
                "SELECT workspace_id, workflow_name, rule_key, last_fire_at FROM schedule_rule_state WHERE workspace_id = ?1",
                params![ws],
                |row| Ok((row_str(row, 0)?, row_str(row, 1)?, row_str(row, 2)?, row_str(row, 3)?)),
            )
            .await?
        } else {
            query_all(
                &conn,
                "SELECT workspace_id, workflow_name, rule_key, last_fire_at FROM schedule_rule_state",
                (),
                |row| Ok((row_str(row, 0)?, row_str(row, 1)?, row_str(row, 2)?, row_str(row, 3)?)),
            )
            .await?
        };
        let mut out = HashMap::with_capacity(rows.len());
        for (ws, wf, rk, ts) in rows {
            out.insert((ws, wf, rk), ts);
        }
        Ok(out)
    }

    /// Inserts or updates a Schedule Rule's persisted wall-clock `last_fire_at` (UTC RFC 3339).
    pub async fn upsert_schedule_rule_last_fire(
        &self,
        workspace_id: &str,
        workflow_name: &str,
        rule_key: &str,
        last_fire_at: &str,
    ) -> Result<(), String> {
        let updated_at = Utc::now().to_rfc3339();
        let conn = self.conn.lock().await;
        conn.execute(
            "INSERT INTO schedule_rule_state (workspace_id, workflow_name, rule_key, last_fire_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(workspace_id, workflow_name, rule_key)
             DO UPDATE SET last_fire_at = excluded.last_fire_at, updated_at = excluded.updated_at",
            params![workspace_id, workflow_name, rule_key, last_fire_at, updated_at],
        )
        .await
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Deletes all persisted Schedule Rule clocks for `(workspace_id, workflow_name)`
    /// (called on workflow delete or schedule re-enable to avoid stale catch-ups).
    pub async fn delete_schedule_rule_states(
        &self,
        workspace_id: &str,
        workflow_name: &str,
    ) -> Result<(), String> {
        let conn = self.conn.lock().await;
        conn.execute(
            "DELETE FROM schedule_rule_state WHERE workspace_id = ?1 AND workflow_name = ?2",
            params![workspace_id, workflow_name],
        )
        .await
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Removes stale `rule_key` rows for `(workspace_id, workflow_name)` not in `active_rule_keys`.
    pub async fn prune_stale_schedule_rule_states(
        &self,
        workspace_id: &str,
        workflow_name: &str,
        active_rule_keys: &[String],
    ) -> Result<(), String> {
        if active_rule_keys.is_empty() {
            return self
                .delete_schedule_rule_states(workspace_id, workflow_name)
                .await;
        }
        let conn = self.conn.lock().await;
        let mut bind: Vec<Value> = Vec::with_capacity(active_rule_keys.len() + 2);
        bind.push(Value::from(workspace_id));
        bind.push(Value::from(workflow_name));
        let placeholders: Vec<String> = active_rule_keys
            .iter()
            .map(|rk| {
                bind.push(Value::from(rk.as_str()));
                format!("?{}", bind.len())
            })
            .collect();
        let sql = format!(
            "DELETE FROM schedule_rule_state WHERE workspace_id = ?1 AND workflow_name = ?2 AND rule_key NOT IN ({})",
            placeholders.join(", ")
        );
        conn.execute(&sql, bind).await.map_err(|e| e.to_string())?;
        Ok(())
    }
}
