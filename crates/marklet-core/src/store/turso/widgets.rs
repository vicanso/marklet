use std::collections::HashMap;

use chrono::{SecondsFormat, Utc};

use crate::store::db::params;
use crate::widgets::{
    make_composite_widget_id, validate_widget_id, WidgetCardRecord, WidgetCardSpec,
    MAX_WIDGET_CARDS_PER_WORKSPACE,
};

use super::rows::{query_all, query_optional, row_i64, row_opt_i64, row_str};
use super::TursoStore;

fn format_widget_timestamp(dt: chrono::DateTime<Utc>) -> String {
    dt.to_rfc3339_opts(SecondsFormat::Millis, true)
}

impl TursoStore {
    async fn workspace_names_map(&self) -> Result<HashMap<String, String>, String> {
        let conn = self.read_conn().await;
        let rows = query_all(&conn, "SELECT id, name FROM workspaces", (), |row| {
            Ok((row_str(row, 0)?, row_str(row, 1)?))
        })
        .await?;
        Ok(rows.into_iter().collect())
    }

    /// Inserts or updates a persistent custom widget card for `(workspace_id, widget_id)`.
    pub async fn upsert_widget_card(
        &self,
        workspace_id: &str,
        widget_id: &str,
        raw_spec: WidgetCardSpec,
    ) -> Result<WidgetCardRecord, String> {
        self.upsert_widget_card_boxed(workspace_id, widget_id, raw_spec)
            .await
    }

    #[inline(never)]
    fn upsert_widget_card_boxed<'a>(
        &'a self,
        workspace_id: &'a str,
        widget_id: &'a str,
        raw_spec: WidgetCardSpec,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<WidgetCardRecord, String>> + Send + 'a>,
    > {
        Box::pin(self.upsert_widget_card_inner(workspace_id, widget_id, raw_spec))
    }

    async fn upsert_widget_card_inner(
        &self,
        workspace_id: &str,
        widget_id: &str,
        raw_spec: WidgetCardSpec,
    ) -> Result<WidgetCardRecord, String> {
        validate_widget_id(widget_id)?;
        let (spec, stale_after_ms) = raw_spec.validate_and_normalize()?;
        let spec_json = serde_json::to_string(&spec)
            .map_err(|e| format!("widget_serialize_error: {e}"))?;
        let stale_i64 = stale_after_ms.map(|v| v as i64);
        let now = format_widget_timestamp(Utc::now());

        let created_at = {
            let conn = self.conn.lock().await;
            let existing_created = query_optional(
                &conn,
                "SELECT created_at FROM widget_cards WHERE workspace_id = ?1 AND widget_id = ?2",
                params![workspace_id, widget_id],
                |row| row_str(row, 0),
            )
            .await?;

            if existing_created.is_none() {
                let existing_count = query_optional(
                    &conn,
                    "SELECT COUNT(*) FROM widget_cards WHERE workspace_id = ?1",
                    params![workspace_id],
                    |row| row_i64(row, 0),
                )
                .await?
                .unwrap_or(0)
                .max(0) as usize;
                if existing_count >= MAX_WIDGET_CARDS_PER_WORKSPACE {
                    return Err(format!(
                        "widget_limit_exceeded: workspace `{workspace_id}` already has {MAX_WIDGET_CARDS_PER_WORKSPACE} widget cards"
                    ));
                }
            }

            conn.execute(
                "INSERT INTO widget_cards (workspace_id, widget_id, spec_json, stale_after_ms, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(workspace_id, widget_id) DO UPDATE SET
                   spec_json = excluded.spec_json,
                   stale_after_ms = excluded.stale_after_ms,
                   updated_at = excluded.updated_at",
                params![
                    workspace_id,
                    widget_id,
                    spec_json,
                    stale_i64,
                    now.as_str(),
                    now.as_str()
                ],
            )
            .await
            .map_err(|e| e.to_string())?;

            existing_created.unwrap_or_else(|| now.clone())
        };

        let ws_names = self.workspace_names_map().await.unwrap_or_default();
        Ok(WidgetCardRecord {
            workspace_id: workspace_id.to_string(),
            workspace_name: ws_names.get(workspace_id).cloned(),
            widget_id: widget_id.to_string(),
            composite_id: make_composite_widget_id(workspace_id, widget_id),
            spec,
            stale_after_ms,
            created_at,
            updated_at: now,
        })
    }

    /// Fetches a single widget card by `(workspace_id, widget_id)`.
    pub async fn get_widget_card(
        &self,
        workspace_id: &str,
        widget_id: &str,
    ) -> Result<Option<WidgetCardRecord>, String> {
        validate_widget_id(widget_id)?;
        let ws_names = self.workspace_names_map().await.unwrap_or_default();
        let conn = self.read_conn().await;
        let row_opt = query_optional(
            &conn,
            "SELECT workspace_id, widget_id, spec_json, stale_after_ms, created_at, updated_at
             FROM widget_cards
             WHERE workspace_id = ?1 AND widget_id = ?2",
            params![workspace_id, widget_id],
            |row| {
                Ok((
                    row_str(row, 0)?,
                    row_str(row, 1)?,
                    row_str(row, 2)?,
                    row_opt_i64(row, 3)?,
                    row_str(row, 4)?,
                    row_str(row, 5)?,
                ))
            },
        )
        .await?;

        let Some((ws_id, wid, spec_json, stale_i64, created_at, updated_at)) = row_opt else {
            return Ok(None);
        };
        let spec: WidgetCardSpec = serde_json::from_str(&spec_json)
            .map_err(|e| format!("corrupt widget spec for `{wid}`: {e}"))?;
        Ok(Some(WidgetCardRecord {
            workspace_name: ws_names.get(&ws_id).cloned(),
            composite_id: make_composite_widget_id(&ws_id, &wid),
            workspace_id: ws_id,
            widget_id: wid,
            spec,
            stale_after_ms: stale_i64.map(|v| v.max(0) as u64),
            created_at,
            updated_at,
        }))
    }

    /// Lists widget cards across all workspaces or for a single `workspace_id`, newest first.
    pub async fn list_widget_cards(
        &self,
        workspace_id: Option<&str>,
    ) -> Result<Vec<WidgetCardRecord>, String> {
        let ws_names = self.workspace_names_map().await.unwrap_or_default();
        let conn = self.read_conn().await;
        let rows = match workspace_id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(ws) => {
                query_all(
                    &conn,
                    "SELECT workspace_id, widget_id, spec_json, stale_after_ms, created_at, updated_at
                     FROM widget_cards
                     WHERE workspace_id = ?1
                     ORDER BY updated_at DESC, widget_id ASC",
                    params![ws],
                    |row| {
                        Ok((
                            row_str(row, 0)?,
                            row_str(row, 1)?,
                            row_str(row, 2)?,
                            row_opt_i64(row, 3)?,
                            row_str(row, 4)?,
                            row_str(row, 5)?,
                        ))
                    },
                )
                .await?
            }
            None => {
                query_all(
                    &conn,
                    "SELECT workspace_id, widget_id, spec_json, stale_after_ms, created_at, updated_at
                     FROM widget_cards
                     ORDER BY updated_at DESC, workspace_id ASC, widget_id ASC",
                    (),
                    |row| {
                        Ok((
                            row_str(row, 0)?,
                            row_str(row, 1)?,
                            row_str(row, 2)?,
                            row_opt_i64(row, 3)?,
                            row_str(row, 4)?,
                            row_str(row, 5)?,
                        ))
                    },
                )
                .await?
            }
        };

        let mut out = Vec::with_capacity(rows.len());
        for (ws_id, wid, spec_json, stale_i64, created_at, updated_at) in rows {
            if let Ok(spec) = serde_json::from_str::<WidgetCardSpec>(&spec_json) {
                out.push(WidgetCardRecord {
                    workspace_name: ws_names.get(&ws_id).cloned(),
                    composite_id: make_composite_widget_id(&ws_id, &wid),
                    workspace_id: ws_id,
                    widget_id: wid,
                    spec,
                    stale_after_ms: stale_i64.map(|v| v.max(0) as u64),
                    created_at,
                    updated_at,
                });
            }
        }
        Ok(out)
    }

    /// Removes a widget card by `(workspace_id, widget_id)`. Returns `true` if a row existed.
    pub async fn delete_widget_card(
        &self,
        workspace_id: &str,
        widget_id: &str,
    ) -> Result<bool, String> {
        validate_widget_id(widget_id)?;
        let conn = self.conn.lock().await;
        let deleted = conn
            .execute(
                "DELETE FROM widget_cards WHERE workspace_id = ?1 AND widget_id = ?2",
                params![workspace_id, widget_id],
            )
            .await
            .map_err(|e| e.to_string())?;
        Ok(deleted > 0)
    }

    /// Removes all widget cards belonging to `workspace_id`.
    pub async fn delete_workspace_widget_cards(&self, workspace_id: &str) -> Result<u64, String> {
        let conn = self.conn.lock().await;
        let deleted = conn
            .execute(
                "DELETE FROM widget_cards WHERE workspace_id = ?1",
                params![workspace_id],
            )
            .await
            .map_err(|e| e.to_string())?;
        Ok(deleted as u64)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::store::turso::WorkspaceRecord;
    use crate::widgets::{WidgetCardSpec, WidgetTemplateKind};

    use super::super::TursoStore;

    #[tokio::test]
    async fn widget_cards_crud_and_workspace_delete() {
        let dir = tempfile::tempdir().unwrap();
        let store = TursoStore::open(&dir.path().join("state.db")).await.unwrap();
        store
            .upsert_workspace(&WorkspaceRecord {
                id: "starter".to_string(),
                name: "Starter WS".to_string(),
                path: dir.path().join("ws").to_string_lossy().to_string(),
                created_at: "2027-01-01T00:00:00Z".to_string(),
            })
            .await
            .unwrap();

        let spec: WidgetCardSpec = serde_json::from_value(json!({
            "template": "list",
            "title": "My Todos",
            "items": [{ "title": "Ship widgets", "tone": "info" }]
        }))
        .unwrap();

        let saved = store
            .upsert_widget_card("starter", "todos", spec)
            .await
            .unwrap();
        assert_eq!(saved.composite_id, "starter:todos");
        assert_eq!(saved.workspace_name.as_deref(), Some("Starter WS"));
        assert_eq!(saved.spec.template, WidgetTemplateKind::List);

        let fetched = store
            .get_widget_card("starter", "todos")
            .await
            .unwrap()
            .expect("card exists");
        assert_eq!(fetched.created_at, saved.created_at);

        let listed = store.list_widget_cards(Some("starter")).await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].widget_id, "todos");

        assert!(store.delete_widget_card("starter", "todos").await.unwrap());
        assert!(!store.delete_widget_card("starter", "todos").await.unwrap());
        assert!(store.get_widget_card("starter", "todos").await.unwrap().is_none());

        let spec2: WidgetCardSpec = serde_json::from_value(json!({
            "template": "text",
            "title": "Briefing",
            "body": "OK"
        }))
        .unwrap();
        store
            .upsert_widget_card("starter", "brief", spec2)
            .await
            .unwrap();
        store.delete_workspace("starter").await.unwrap();
        assert!(store.list_widget_cards(None).await.unwrap().is_empty());
    }
}
