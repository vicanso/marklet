use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use chrono::Utc;
use serde_json::Value;

use crate::engine::conversation::{
    fold_turns_into_rolling_summary, ConversationContext, ConversationTurnView,
    DEFAULT_MAX_CONVERSATION_SUMMARY_CHARS,
};
use crate::store::turso::tool_kv::{InMemoryKvOverlay, KvScope, KvSetOptions};
use crate::testing::TestConversationTurn;
use crate::widgets::{InMemoryWidgetOverlay, WidgetCardRecord, WidgetCardSpec};

use super::types::{EvalCase, EvalInterceptedCall};

pub struct EvalSandbox {
    pub case_id: String,
    pub model_override: Option<String>,
    inputs: BTreeMap<String, Value>,
    intercepted_calls: Mutex<Vec<EvalInterceptedCall>>,
    sql_results: Mutex<Vec<(String, Vec<Value>)>>,
    suite_tokens: Arc<AtomicU64>,
    max_tokens: Option<u64>,
    kv_overlay: Mutex<InMemoryKvOverlay>,
    widget_overlay: Mutex<InMemoryWidgetOverlay>,
    conversation_turns: Mutex<HashMap<(String, String), Vec<ConversationTurnView>>>,
    conversation_summaries: Mutex<HashMap<(String, String), String>>,
}

impl EvalSandbox {
    pub fn new(
        case: &EvalCase,
        model_override: Option<String>,
        suite_tokens: Arc<AtomicU64>,
        max_tokens: Option<u64>,
    ) -> Self {
        Self {
            case_id: case.id.clone(),
            model_override,
            inputs: case.inputs.clone(),
            intercepted_calls: Mutex::new(Vec::new()),
            sql_results: Mutex::new(Vec::new()),
            suite_tokens,
            max_tokens,
            kv_overlay: Mutex::new(InMemoryKvOverlay::default()),
            widget_overlay: Mutex::new(InMemoryWidgetOverlay::default()),
            conversation_turns: Mutex::new(HashMap::new()),
            conversation_summaries: Mutex::new(HashMap::new()),
        }
    }

    pub fn kv_get_scoped(
        &self,
        tool_name: &str,
        scope: KvScope,
        key: &str,
    ) -> Result<Option<Value>, String> {
        self.kv_overlay
            .lock()
            .expect("eval kv_overlay mutex")
            .get(tool_name, scope, key)
    }

    pub fn kv_set_scoped(
        &self,
        tool_name: &str,
        key: &str,
        value: &Value,
        opts: KvSetOptions,
    ) -> Result<bool, String> {
        self.kv_overlay
            .lock()
            .expect("eval kv_overlay mutex")
            .set(tool_name, key, value, opts)
    }

    pub fn kv_delete_scoped(
        &self,
        tool_name: &str,
        scope: KvScope,
        key: &str,
    ) -> Result<(), String> {
        self.kv_overlay
            .lock()
            .expect("eval kv_overlay mutex")
            .delete(tool_name, scope, key)
    }

    pub fn widget_upsert(
        &self,
        workspace_id: &str,
        widget_id: &str,
        spec: &WidgetCardSpec,
    ) -> Result<WidgetCardRecord, String> {
        self.widget_overlay
            .lock()
            .expect("eval widget_overlay mutex")
            .upsert(workspace_id, widget_id, spec.clone())
    }

    pub fn widget_get(
        &self,
        workspace_id: &str,
        widget_id: &str,
    ) -> Result<Option<WidgetCardRecord>, String> {
        self.widget_overlay
            .lock()
            .expect("eval widget_overlay mutex")
            .get(workspace_id, widget_id)
    }

    pub fn widget_list(&self, workspace_id: &str) -> Result<Vec<WidgetCardRecord>, String> {
        self.widget_overlay
            .lock()
            .expect("eval widget_overlay mutex")
            .list(workspace_id)
    }

    pub fn widget_remove(&self, workspace_id: &str, widget_id: &str) -> Result<bool, String> {
        self.widget_overlay
            .lock()
            .expect("eval widget_overlay mutex")
            .remove(workspace_id, widget_id)
    }

    pub fn get_input(&self, workflow_name: &str, depth: usize, step_id: &str) -> Option<Value> {
        if depth > 0 {
            let scoped = format!("{workflow_name}/{step_id}");
            if let Some(v) = self.inputs.get(&scoped) {
                return Some(v.clone());
            }
        }
        self.inputs.get(step_id).cloned()
    }

    pub fn record_intercepted_call(&self, tool: String, arguments: Value) {
        if let Ok(mut guard) = self.intercepted_calls.lock() {
            guard.push(EvalInterceptedCall { tool, arguments });
        }
    }

    pub fn intercepted_calls(&self) -> Vec<EvalInterceptedCall> {
        self.intercepted_calls
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn record_sql_rows(&self, connection: String, rows: Vec<Value>) {
        if let Ok(mut guard) = self.sql_results.lock() {
            guard.push((connection, rows));
        }
    }

    pub fn sql_rows_for_connection(&self, connection: &str) -> Vec<Value> {
        let Ok(guard) = self.sql_results.lock() else {
            return Vec::new();
        };
        guard
            .iter()
            .filter(|(c, _)| c == connection)
            .flat_map(|(_, rows)| rows.iter().cloned())
            .collect()
    }

    pub fn record_tokens(&self, tokens: u64) -> u64 {
        self.suite_tokens.fetch_add(tokens, Ordering::SeqCst) + tokens
    }

    pub fn suite_tokens(&self) -> u64 {
        self.suite_tokens.load(Ordering::SeqCst)
    }

    pub fn check_token_cap(&self) -> Result<(), String> {
        check_suite_token_cap(&self.suite_tokens, self.max_tokens)
    }

    pub fn seed_conversation(
        &self,
        workflow_name: &str,
        key: &str,
        turns: &[TestConversationTurn],
    ) {
        let now = Utc::now().to_rfc3339();
        let seeded: Vec<ConversationTurnView> = turns
            .iter()
            .enumerate()
            .map(|(i, t)| ConversationTurnView {
                turn_index: i + 1,
                run_id: t
                    .run_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("eval_turn_{}", i + 1)),
                actor: t
                    .actor
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("local")
                    .to_string(),
                input: t.input.clone().unwrap_or(Value::Null),
                output: t.output.clone().unwrap_or(Value::Null),
                at: t
                    .at
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| now.clone()),
            })
            .collect();
        if let Ok(mut guard) = self.conversation_turns.lock() {
            guard.insert((workflow_name.to_string(), key.to_string()), seeded);
        }
    }

    pub fn load_conversation(
        &self,
        workflow_name: &str,
        key: &str,
        max_turns: usize,
        max_chars: usize,
        compact: bool,
    ) -> ConversationContext {
        let scope = (workflow_name.to_string(), key.to_string());
        let mut turns = self
            .conversation_turns
            .lock()
            .ok()
            .and_then(|g| g.get(&scope).cloned())
            .unwrap_or_default();
        let stored_summary = if compact {
            self.conversation_summaries
                .lock()
                .ok()
                .and_then(|g| g.get(&scope).cloned())
        } else {
            None
        };
        let evicted = if max_turns > 0 && turns.len() > max_turns {
            let drain_count = turns.len() - max_turns;
            turns.drain(..drain_count).collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let summary = if !compact {
            None
        } else if evicted.is_empty() {
            stored_summary
        } else {
            let folded = fold_turns_into_rolling_summary(
                stored_summary.as_deref(),
                &evicted,
                DEFAULT_MAX_CONVERSATION_SUMMARY_CHARS,
            );
            if folded.trim().is_empty() {
                None
            } else {
                Some(folded)
            }
        };
        ConversationContext {
            key: key.to_string(),
            owner_workflow: workflow_name.to_string(),
            max_chars,
            turns,
            summary,
            compact,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn append_conversation_turn(
        &self,
        workflow_name: &str,
        key: &str,
        run_id: &str,
        actor: &str,
        input: &Value,
        output: &Value,
        at: &str,
        max_turns: usize,
    ) {
        let scope = (workflow_name.to_string(), key.to_string());
        let mut evicted = Vec::new();
        if let Ok(mut guard) = self.conversation_turns.lock() {
            let entry = guard.entry(scope.clone()).or_default();
            let next_idx = entry.iter().map(|t| t.turn_index).max().unwrap_or(0) + 1;
            entry.push(ConversationTurnView {
                turn_index: next_idx,
                run_id: run_id.to_string(),
                actor: actor.to_string(),
                input: input.clone(),
                output: output.clone(),
                at: at.to_string(),
            });
            if max_turns > 0 && entry.len() > max_turns {
                let drain_count = entry.len() - max_turns;
                evicted = entry.drain(..drain_count).collect();
            }
        }
        if !evicted.is_empty()
            && let Ok(mut sum_guard) = self.conversation_summaries.lock()
        {
            let prev = sum_guard.get(&scope).map(String::as_str);
            let next_summary = fold_turns_into_rolling_summary(
                prev,
                &evicted,
                DEFAULT_MAX_CONVERSATION_SUMMARY_CHARS,
            );
            if !next_summary.is_empty() {
                sum_guard.insert(scope, next_summary);
            }
        }
    }
}

pub(crate) fn check_suite_token_cap(
    suite_tokens: &AtomicU64,
    max_tokens: Option<u64>,
) -> Result<(), String> {
    if let Some(cap) = max_tokens {
        let used = suite_tokens.load(Ordering::SeqCst);
        if cap == 0 || used >= cap {
            return Err(format!(
                "eval_token_cap_exceeded: eval suite exceeded max_tokens ({used} / {cap})"
            ));
        }
    }
    Ok(())
}
