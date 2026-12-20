use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

use crate::engine::approval::{ApprovalDecision, HumanInputOutcome};
use crate::engine::conversation::ConversationContext;
use crate::engine::events::{
    ApprovalRequestRecord, HumanInputRequestRecord, RunEvent, RunRecoveryEvent, RunStatus,
    StepExecutionRecord,
};
use crate::engine::recovery::PausableActiveTimer;
use crate::llm::TokenUsage;
use crate::registry::bash::ToolExecOutcome;
use crate::registry::connections::sql_adhoc::SqlCallTraceMeta;
use crate::registry::connections::SourceRecord;
use crate::store::turso::{JournalEntryRecord, TursoStore};

pub const RUN_META_POSITION_KEY: &str = "__run_meta__";

/// Structural execution coordinates for deterministic `position_key` generation.
#[derive(Debug, Clone)]
pub struct StepPositionContext {
    pub step_index: usize,
    pub step_id: String,
    pub parallel_group: Option<String>,
    pub visit_num: usize,
    pub item_idx: Option<usize>,
}

impl StepPositionContext {
    pub fn attempt_prefix(&self, attempt: u32) -> String {
        step_position_prefix(
            self.parallel_group.as_deref(),
            &self.step_id,
            self.visit_num,
            self.item_idx,
            attempt,
        )
    }
}

/// Builds `[pg:<group_name>/]s:<step_id>#v<visit_num>[/i:<item_idx>]/a:<attempt>`.
pub fn step_position_prefix(
    parallel_group: Option<&str>,
    step_id: &str,
    visit_num: usize,
    item_idx: Option<usize>,
    attempt: u32,
) -> String {
    let mut out = String::new();
    if let Some(pg) = parallel_group.map(str::trim).filter(|s| !s.is_empty()) {
        out.push_str("pg:");
        out.push_str(pg);
        out.push('/');
    }
    out.push_str("s:");
    out.push_str(step_id);
    out.push_str("#v");
    out.push_str(&visit_num.to_string());
    if let Some(idx) = item_idx {
        out.push_str("/i:");
        out.push_str(&idx.to_string());
    }
    out.push_str("/a:");
    out.push_str(&attempt.to_string());
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PositionLeaf {
    Approval,
    Tool,
    Input,
    Subworkflow,
    LlmTurn(usize),
    LlmToolApproval(usize, usize),
    LlmToolExec(usize, usize),
    LlmSubworkflow(usize, usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedPositionKey {
    pub parallel_group: Option<String>,
    pub step_id: String,
    pub visit_num: usize,
    pub item_idx: Option<usize>,
    pub attempt: u32,
    pub leaf: PositionLeaf,
}

impl ParsedPositionKey {
    /// Returns true when `self` and `other` are concurrent siblings (different steps inside the same
    /// Parallel Group, or different Fan-out items inside the same step visit).
    pub fn is_concurrent_sibling_of(&self, other: &ParsedPositionKey) -> bool {
        if let (Some(pg_a), Some(pg_b)) = (&self.parallel_group, &other.parallel_group) {
            if pg_a == pg_b && self.step_id != other.step_id {
                return true;
            }
        }
        if self.parallel_group == other.parallel_group
            && self.step_id == other.step_id
            && self.visit_num == other.visit_num
        {
            if let (Some(ia), Some(ib)) = (self.item_idx, other.item_idx) {
                if ia != ib {
                    return true;
                }
            }
        }
        false
    }

    pub fn same_attempt(&self, other: &ParsedPositionKey) -> bool {
        self.parallel_group == other.parallel_group
            && self.step_id == other.step_id
            && self.visit_num == other.visit_num
            && self.item_idx == other.item_idx
            && self.attempt == other.attempt
    }

    /// Returns true if `other` is strictly later than `self` within the same attempt
    /// (later LLM round, or later tool call index, or tool exec after approval).
    pub fn is_strictly_before_within_attempt(&self, other: &ParsedPositionKey) -> bool {
        if !self.same_attempt(other) {
            return false;
        }
        match (&self.leaf, &other.leaf) {
            (PositionLeaf::Approval, PositionLeaf::Tool) => true,
            (PositionLeaf::LlmTurn(r1), PositionLeaf::LlmTurn(r2)) => r2 > r1,
            (PositionLeaf::LlmTurn(r1), PositionLeaf::LlmToolApproval(r2, _))
            | (PositionLeaf::LlmTurn(r1), PositionLeaf::LlmToolExec(r2, _))
            | (PositionLeaf::LlmTurn(r1), PositionLeaf::LlmSubworkflow(r2, _)) => r2 >= r1,
            (
                PositionLeaf::LlmToolApproval(r1, k1)
                | PositionLeaf::LlmToolExec(r1, k1)
                | PositionLeaf::LlmSubworkflow(r1, k1),
                PositionLeaf::LlmTurn(r2),
            ) => r2 > r1 && {
                let _ = k1;
                true
            },
            (PositionLeaf::LlmToolApproval(r1, k1), PositionLeaf::LlmToolExec(r2, k2)) => {
                r2 > r1 || (r2 == r1 && k2 >= k1)
            }
            (
                PositionLeaf::LlmToolApproval(r1, k1)
                | PositionLeaf::LlmToolExec(r1, k1)
                | PositionLeaf::LlmSubworkflow(r1, k1),
                PositionLeaf::LlmToolApproval(r2, k2)
                | PositionLeaf::LlmToolExec(r2, k2)
                | PositionLeaf::LlmSubworkflow(r2, k2),
            ) => r2 > r1 || (r2 == r1 && k2 > k1),
            _ => false,
        }
    }
}

pub fn parse_position_key(raw: &str) -> Option<ParsedPositionKey> {
    if raw == RUN_META_POSITION_KEY {
        return None;
    }
    let parts: Vec<&str> = raw.split('/').collect();
    let mut idx = 0usize;
    let parallel_group = if let Some(pg) = parts.get(idx).and_then(|p| p.strip_prefix("pg:")) {
        idx += 1;
        Some(pg.to_string())
    } else {
        None
    };
    let step_seg = parts.get(idx)?.strip_prefix("s:")?;
    idx += 1;
    let (step_id, visit_str) = step_seg.rsplit_once("#v")?;
    let visit_num = visit_str.parse::<usize>().ok()?;

    let item_idx = if let Some(i_str) = parts.get(idx).and_then(|p| p.strip_prefix("i:")) {
        idx += 1;
        Some(i_str.parse::<usize>().ok()?)
    } else {
        None
    };
    let attempt = parts.get(idx)?.strip_prefix("a:")?.parse::<u32>().ok()?;
    idx += 1;

    let rest = &parts[idx..];
    let leaf = match rest {
        ["approval"] => PositionLeaf::Approval,
        ["tool"] => PositionLeaf::Tool,
        ["input"] => PositionLeaf::Input,
        ["subworkflow"] => PositionLeaf::Subworkflow,
        [llm] if llm.starts_with("llm:r") => {
            let r = llm.strip_prefix("llm:r")?.parse::<usize>().ok()?;
            PositionLeaf::LlmTurn(r)
        }
        [llm, tc, kind] if llm.starts_with("llm:r") && tc.starts_with("tc:") => {
            let r = llm.strip_prefix("llm:r")?.parse::<usize>().ok()?;
            let k = tc.strip_prefix("tc:")?.parse::<usize>().ok()?;
            match *kind {
                "approval" => PositionLeaf::LlmToolApproval(r, k),
                "tool" => PositionLeaf::LlmToolExec(r, k),
                "subworkflow" => PositionLeaf::LlmSubworkflow(r, k),
                _ => return None,
            }
        }
        _ => return None,
    };

    Some(ParsedPositionKey {
        parallel_group,
        step_id: step_id.to_string(),
        visit_num,
        item_idx,
        attempt,
        leaf,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunMetaPayload {
    pub run_timezone: String,
    pub run_now: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<ConversationContext>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JournalToolCallPayload {
    pub outcome: ToolExecOutcome,
    #[serde(default)]
    pub sources: Vec<SourceRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sql_trace: Option<SqlCallTraceMeta>,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JournalSubworkflowPayload {
    pub child_trace_id: String,
    pub workflow_name: String,
    pub status: RunStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_output: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub total_tokens: TokenUsage,
    pub latency_ms: u64,
    pub started_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JournalApprovalPayload {
    pub approval_id: String,
    pub decision: ApprovalDecision,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JournalHumanInputPayload {
    pub request_id: String,
    pub outcome: HumanInputOutcome,
}

#[derive(Debug, Clone)]
pub enum ExistingStepMatch {
    /// Previously finished step — skip DB insert/update and step events during replay.
    AlreadyTerminal { id: i64 },
    /// Previously interrupted `running`/`waiting_*` step — update this row in place.
    ReplaceInPlace { id: i64 },
    /// New step — insert normally.
    InsertNew,
}

#[derive(Debug, Clone)]
pub enum JournalLookupOutcome {
    /// Completed journal entry matched expected kind/tool.
    Completed(JournalEntryRecord),
    /// In-flight non-side-effect call to be re-issued live (or child sub-workflow to recover).
    InFlightStarted(JournalEntryRecord),
    /// No journal entry — safe to execute live at the frontier.
    ExecuteLive,
    /// Fatal divergence or unknown in-flight side effect (must abort run immediately without calling live).
    Fatal(String),
}

#[derive(Debug, Clone)]
pub enum ApprovalLookupOutcome {
    /// Already decided & recorded in `run_journal`.
    Completed(JournalApprovalPayload),
    /// Existing pending row in `approvals` matched tool & args — re-arm (or expire immediately).
    RearmPending(ApprovalRequestRecord),
    /// No journal/pending row — safe to request fresh approval live.
    RequestLive,
    /// Divergence detected; includes optional stale pending approval to mark `system:diverged`.
    Diverged {
        error: String,
        stale_approval: Option<ApprovalRequestRecord>,
    },
}

#[derive(Debug, Clone)]
pub enum HumanInputLookupOutcome {
    /// Already submitted/timed-out & recorded in `run_journal`.
    Completed(JournalHumanInputPayload),
    /// Existing pending row in `human_inputs` — re-arm (or expire immediately).
    RearmPending(HumanInputRequestRecord),
    /// No journal/pending row — safe to request fresh input live.
    RequestLive,
    /// Divergence detected.
    Diverged(String),
}

struct ReplayState {
    entries: HashMap<String, JournalEntryRecord>,
    parsed_entries: Vec<(String, ParsedPositionKey, bool /* is_completed */)>,
    pending_approvals: HashMap<String, ApprovalRequestRecord>,
    resolved_approvals: HashMap<String, ApprovalRequestRecord>,
    consumed_approvals: HashSet<String>,
    pending_inputs: HashMap<String, HumanInputRequestRecord>,
    resolved_inputs: HashMap<String, crate::store::turso::StoredHumanInputRow>,
    consumed_inputs: HashSet<String>,
    /// Existing `run_steps` loaded before replay: keyed by `(step_index, step_id)`.
    recorded_steps: Vec<StepExecutionRecord>,
    /// Lookup from `(parallel_group, step_id, visit_num)` -> `step_index` observed in `recorded_steps`.
    recorded_step_index_by_visit: HashMap<(Option<String>, String, usize), usize>,
    /// Lookup from `(step_index, step_id)` -> `StepExecutionRecord` (latest matching row).
    recorded_step_by_key: HashMap<(usize, String), StepExecutionRecord>,
}

/// Per-run Run Journal & Replay Recovery coordinator.
pub struct RunJournalSession {
    pub trace_id: String,
    pub workspace_id: String,
    pub workflow_name: String,
    pub store: Arc<TursoStore>,
    pub events_tx: broadcast::Sender<RunEvent>,
    pub enabled: bool,
    pub is_recovering: bool,
    pub previous_status: String,
    pub recovery_reason: String,
    pub workflow_timer: Arc<PausableActiveTimer>,
    recovery_recorded: AtomicBool,
    replay: StdMutex<Option<ReplayState>>,
}

impl RunJournalSession {
    pub fn new_fresh(
        trace_id: String,
        workspace_id: String,
        workflow_name: String,
        store: Arc<TursoStore>,
        events_tx: broadcast::Sender<RunEvent>,
        enabled: bool,
        workflow_timer: Arc<PausableActiveTimer>,
    ) -> Arc<Self> {
        Arc::new(Self {
            trace_id,
            workspace_id,
            workflow_name,
            store,
            events_tx,
            enabled,
            is_recovering: false,
            previous_status: String::new(),
            recovery_reason: String::new(),
            workflow_timer,
            recovery_recorded: AtomicBool::new(true),
            replay: StdMutex::new(None),
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn load_for_recovery(
        trace_id: String,
        workspace_id: String,
        workflow_name: String,
        store: Arc<TursoStore>,
        events_tx: broadcast::Sender<RunEvent>,
        previous_status: String,
        recovery_reason: String,
        workflow_timer: Arc<PausableActiveTimer>,
    ) -> Result<Arc<Self>, String> {
        let entries_vec = store.list_journal_entries(&trace_id).await?;
        let mut entries = HashMap::with_capacity(entries_vec.len());
        let mut parsed_entries = Vec::with_capacity(entries_vec.len());
        for e in entries_vec {
            let is_completed = e.status == "completed";
            if let Some(parsed) = parse_position_key(&e.position_key) {
                parsed_entries.push((e.position_key.clone(), parsed, is_completed));
            }
            entries.insert(e.position_key.clone(), e);
        }

        let all_aprs_raw = store
            .list_all_approvals_with_position_for_trace(&trace_id)
            .await?;
        let mut pending_approvals = HashMap::new();
        let mut resolved_approvals = HashMap::new();
        for (apr, pos_opt) in all_aprs_raw {
            if let Some(pos) = pos_opt.filter(|s| !s.trim().is_empty()) {
                if apr.status == crate::engine::events::ApprovalStatus::Pending {
                    pending_approvals.insert(pos, apr);
                } else {
                    resolved_approvals.insert(pos, apr);
                }
            }
        }

        let all_inputs_raw = store.list_all_human_inputs_for_trace(&trace_id).await?;
        let mut pending_inputs = HashMap::new();
        let mut resolved_inputs = HashMap::new();
        for row in all_inputs_raw {
            if !row.call_position.trim().is_empty() {
                if row.status == "pending" {
                    pending_inputs.insert(row.call_position, row.record);
                } else {
                    resolved_inputs.insert(row.call_position.clone(), row);
                }
            }
        }

        let recorded_steps = store.list_steps_for_trace(&trace_id).await?;
        let mut visit_counts: HashMap<String, usize> = HashMap::new();
        let mut recorded_step_index_by_visit = HashMap::new();
        let mut recorded_step_by_key = HashMap::new();
        for step in &recorded_steps {
            let v = visit_counts.entry(step.step_id.clone()).or_insert(0);
            *v += 1;
            recorded_step_index_by_visit.insert(
                (step.parallel_group.clone(), step.step_id.clone(), *v),
                step.step_index,
            );
            recorded_step_by_key.insert((step.step_index, step.step_id.clone()), step.clone());
        }

        Ok(Arc::new(Self {
            trace_id,
            workspace_id,
            workflow_name,
            store,
            events_tx,
            enabled: true,
            is_recovering: true,
            previous_status,
            recovery_reason,
            workflow_timer,
            recovery_recorded: AtomicBool::new(false),
            replay: StdMutex::new(Some(ReplayState {
                entries,
                parsed_entries,
                pending_approvals,
                resolved_approvals,
                consumed_approvals: HashSet::new(),
                pending_inputs,
                resolved_inputs,
                consumed_inputs: HashSet::new(),
                recorded_steps,
                recorded_step_index_by_visit,
                recorded_step_by_key,
            })),
        }))
    }

    pub fn is_replaying_before_live(&self) -> bool {
        self.is_recovering && !self.recovery_recorded.load(Ordering::SeqCst)
    }

    pub fn load_run_meta(&self) -> Option<RunMetaPayload> {
        let guard = self.replay.lock().expect("replay mutex");
        let state = guard.as_ref()?;
        let entry = state.entries.get(RUN_META_POSITION_KEY)?;
        let raw = entry.payload_json.as_deref()?;
        serde_json::from_str::<RunMetaPayload>(raw).ok()
    }

    pub async fn record_run_meta(&self, meta: &RunMetaPayload) {
        if !self.enabled {
            return;
        }
        if let Ok(json_str) = serde_json::to_string(meta) {
            let _ = self
                .store
                .upsert_journal_completed(
                    &self.trace_id,
                    RUN_META_POSITION_KEY,
                    "run_meta",
                    None,
                    false,
                    None,
                    &json_str,
                    0,
                )
                .await;
        }
    }

    /// Matches an existing `run_steps` row by `(step_index, step_id)` during replay so completed steps
    /// are not duplicated and interrupted `running`/`waiting_*` rows are replaced in place.
    pub fn match_existing_step(&self, step_index: usize, step_id: &str) -> ExistingStepMatch {
        if !self.is_recovering {
            return ExistingStepMatch::InsertNew;
        }
        let guard = self.replay.lock().expect("replay mutex");
        let Some(state) = guard.as_ref() else {
            return ExistingStepMatch::InsertNew;
        };
        let Some(existing) = state
            .recorded_step_by_key
            .get(&(step_index, step_id.to_string()))
        else {
            return ExistingStepMatch::InsertNew;
        };
        match existing.status {
            RunStatus::Completed | RunStatus::Failed | RunStatus::Rejected | RunStatus::Cancelled => {
                ExistingStepMatch::AlreadyTerminal { id: existing.id }
            }
            RunStatus::Queued
            | RunStatus::Running
            | RunStatus::WaitingApproval
            | RunStatus::WaitingInput => ExistingStepMatch::ReplaceInPlace { id: existing.id },
        }
    }

    /// Returns true if any journal entry or pending wait exists under `attempt_prefix`.
    pub fn has_entries_for_prefix(&self, attempt_prefix: &str) -> bool {
        if !self.is_recovering {
            return false;
        }
        let guard = self.replay.lock().expect("replay mutex");
        let Some(state) = guard.as_ref() else {
            return false;
        };
        let prefix_slash = format!("{attempt_prefix}/");
        state.entries.keys().any(|k| k.starts_with(&prefix_slash))
            || state
                .pending_approvals
                .keys()
                .any(|k| k.starts_with(&prefix_slash))
            || state
                .pending_inputs
                .keys()
                .any(|k| k.starts_with(&prefix_slash))
    }

    /// Sums recorded `active_ms` across all journal entries belonging to `attempt_prefix`.
    pub fn sum_attempt_active_ms(&self, attempt_prefix: &str) -> u64 {
        if !self.is_recovering {
            return 0;
        }
        let guard = self.replay.lock().expect("replay mutex");
        let Some(state) = guard.as_ref() else {
            return 0;
        };
        let prefix_slash = format!("{attempt_prefix}/");
        state
            .entries
            .iter()
            .filter(|(k, _)| k.starts_with(&prefix_slash))
            .map(|(_, e)| e.active_ms)
            .sum()
    }

    /// Marks the transition to live execution (resuming active timer and recording the permanent
    /// `RunRecoveryEvent` on the Run once).
    pub async fn mark_recovery_point(&self, step_id: &str, step_index: usize, resume_timer: bool) {
        if resume_timer {
            self.workflow_timer.end_replay_pause();
        }
        if !self.is_recovering {
            return;
        }
        if self
            .recovery_recorded
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }
        let event = RunRecoveryEvent {
            recovered_at: Utc::now().to_rfc3339(),
            step_id: step_id.to_string(),
            step_index,
            previous_status: self.previous_status.clone(),
            reason: self.recovery_reason.clone(),
        };
        let _ = self
            .store
            .append_run_recovery_event(&self.trace_id, &event)
            .await;
        let _ = self.events_tx.send(RunEvent::RunRecovered {
            trace_id: self.trace_id.clone(),
            workspace_id: self.workspace_id.clone(),
            workflow_name: self.workflow_name.clone(),
            event,
        });
    }

    pub async fn persist_active_exec_ms(&self) {
        if !self.enabled {
            return;
        }
        let ms = self.workflow_timer.elapsed_ms();
        let _ = self.store.update_run_active_exec_ms(&self.trace_id, ms).await;
    }

    fn resolve_recorded_step_index(state: &ReplayState, p: &ParsedPositionKey) -> Option<usize> {
        if let Some(&idx) = state.recorded_step_index_by_visit.get(&(
            p.parallel_group.clone(),
            p.step_id.clone(),
            p.visit_num,
        )) {
            return Some(idx);
        }
        // Fallback: match by `(parallel_group, step_id)` in `recorded_steps`.
        state
            .recorded_steps
            .iter()
            .find(|s| s.parallel_group == p.parallel_group && s.step_id == p.step_id)
            .map(|s| s.step_index)
    }

    /// Evaluates spec §4.3.5 divergence conditions when `pos_key` has no journal entry.
    /// `preceded_by_live_wait` is true when the immediately preceding approval/input for this exact
    /// call was just resolved live (not replayed from a pre-existing completed journal entry).
    fn check_miss_before_frontier(
        &self,
        state: &ReplayState,
        pos_ctx: &StepPositionContext,
        pos_key: &str,
        preceded_by_live_wait: bool,
    ) -> Option<String> {
        let cur_parsed = parse_position_key(pos_key)?;

        // Condition 1: Outside concurrent siblings (Parallel Group / Fan-out), a strictly later
        // step_index (or a different non-sibling step at the same step_index) already has completed
        // journal entries.
        for (_k, other_parsed, is_completed) in &state.parsed_entries {
            if !*is_completed {
                continue;
            }
            if cur_parsed.is_concurrent_sibling_of(other_parsed) {
                continue;
            }
            if let Some(other_step_idx) = Self::resolve_recorded_step_index(state, other_parsed) {
                if other_step_idx > pos_ctx.step_index {
                    return Some(format!(
                        "replay_diverged: Workflow diverged at {} ({pos_key}): missing journal entry before recorded frontier",
                        pos_ctx.step_id
                    ));
                }
                if other_step_idx == pos_ctx.step_index && other_parsed.step_id != pos_ctx.step_id {
                    return Some(format!(
                        "replay_diverged: Workflow diverged at {} ({pos_key}): missing journal entry before recorded frontier",
                        pos_ctx.step_id
                    ));
                }
            }
            // Condition 2: Within the same (step_id, visit_num, item_idx, attempt), a strictly
            // later round or tool-call index (or later leaf) already has a completed entry.
            if cur_parsed.is_strictly_before_within_attempt(other_parsed) {
                // If this call is the tool execution right after a live-resolved approval in the
                // same LLM turn, a concurrent tool call `k' > k` in that same turn may have finished
                // before the crash while `k` paused at approval; that's live execution, not divergence.
                let is_same_turn_concurrent_tc = preceded_by_live_wait
                    && matches!(
                        (&cur_parsed.leaf, &other_parsed.leaf),
                        (
                            PositionLeaf::LlmToolExec(r1, k1),
                            PositionLeaf::LlmToolApproval(r2, k2)
                                | PositionLeaf::LlmToolExec(r2, k2)
                                | PositionLeaf::LlmSubworkflow(r2, k2)
                        ) if r1 == r2 && k2 > k1
                    );
                if !is_same_turn_concurrent_tc {
                    return Some(format!(
                        "replay_diverged: Workflow diverged at {} ({pos_key}): missing journal entry before recorded frontier",
                        pos_ctx.step_id
                    ));
                }
            }
        }

        // Condition 3: An unconsumed pending row in `approvals` or `human_inputs` for this trace_id
        // — excluding rows already matched/re-armed during this recovery AND excluding concurrent
        // siblings of `pos` — belongs to an earlier/same sequential step than `pos` (or earlier in
        // the same attempt).
        for (p_key, _apr) in &state.pending_approvals {
            if state.consumed_approvals.contains(p_key) {
                continue;
            }
            if let Some(p_parsed) = parse_position_key(p_key) {
                if cur_parsed.is_concurrent_sibling_of(&p_parsed) {
                    continue;
                }
                let p_step_idx = Self::resolve_recorded_step_index(state, &p_parsed);
                let earlier_or_same_step = p_step_idx.is_some_and(|idx| idx <= pos_ctx.step_index);
                let earlier_in_attempt = p_parsed.is_strictly_before_within_attempt(&cur_parsed);
                if earlier_or_same_step || earlier_in_attempt {
                    return Some(format!(
                        "replay_diverged: Workflow diverged at {} ({pos_key}): unconsumed pending approval at `{p_key}`",
                        pos_ctx.step_id
                    ));
                }
            }
        }
        for (p_key, _inp) in &state.pending_inputs {
            if state.consumed_inputs.contains(p_key) {
                continue;
            }
            if let Some(p_parsed) = parse_position_key(p_key) {
                if cur_parsed.is_concurrent_sibling_of(&p_parsed) {
                    continue;
                }
                let p_step_idx = Self::resolve_recorded_step_index(state, &p_parsed);
                let earlier_or_same_step = p_step_idx.is_some_and(|idx| idx <= pos_ctx.step_index);
                if earlier_or_same_step {
                    return Some(format!(
                        "replay_diverged: Workflow diverged at {} ({pos_key}): unconsumed pending human input at `{p_key}`",
                        pos_ctx.step_id
                    ));
                }
            }
        }

        None
    }

    /// Looks up a call (`llm_turn`, `tool_call`, `subworkflow`) in the replay journal.
    pub fn lookup_call(
        &self,
        pos_ctx: &StepPositionContext,
        pos_key: &str,
        expected_kind: &str,
        expected_tool_name: Option<&str>,
        preceded_by_live_wait: bool,
    ) -> JournalLookupOutcome {
        if !self.is_recovering {
            return JournalLookupOutcome::ExecuteLive;
        }
        let guard = self.replay.lock().expect("replay mutex");
        let Some(state) = guard.as_ref() else {
            return JournalLookupOutcome::ExecuteLive;
        };

        if let Some(entry) = state.entries.get(pos_key) {
            if entry.status == "completed" {
                if entry.kind != expected_kind {
                    return JournalLookupOutcome::Fatal(format!(
                        "replay_diverged: Workflow diverged at {} ({pos_key}): expected {expected_kind}, found {}",
                        pos_ctx.step_id, entry.kind
                    ));
                }
                if let Some(exp_tool) = expected_tool_name {
                    if entry.tool_name.as_deref() != Some(exp_tool) {
                        return JournalLookupOutcome::Fatal(format!(
                            "replay_diverged: Workflow diverged at {} ({pos_key}): expected tool `{exp_tool}`, found `{}`",
                            pos_ctx.step_id,
                            entry.tool_name.as_deref().unwrap_or("<none>")
                        ));
                    }
                }
                return JournalLookupOutcome::Completed(entry.clone());
            }
            if entry.status == "started" {
                let is_recoverable_a2a = entry.kind == "tool_call"
                    && entry
                        .child_trace_id
                        .as_deref()
                        .is_some_and(|id| id.starts_with("tsk_"));
                if entry.side_effect && !is_recoverable_a2a {
                    let tname = entry
                        .tool_name
                        .as_deref()
                        .unwrap_or(expected_tool_name.unwrap_or(&entry.kind));
                    return JournalLookupOutcome::Fatal(format!(
                        "interrupted_side_effect_unknown: {tname} was running when the engine stopped (at {pos_key})"
                    ));
                }
                return JournalLookupOutcome::InFlightStarted(entry.clone());
            }
        }

        if let Some(err) =
            self.check_miss_before_frontier(state, pos_ctx, pos_key, preceded_by_live_wait)
        {
            return JournalLookupOutcome::Fatal(err);
        }

        JournalLookupOutcome::ExecuteLive
    }

    /// Looks up an approval gate position (`.../approval`) during replay.
    pub fn lookup_approval(
        &self,
        pos_ctx: &StepPositionContext,
        pos_key: &str,
        tool_name: &str,
        orig_redacted: &serde_json::Value,
    ) -> ApprovalLookupOutcome {
        if !self.is_recovering {
            return ApprovalLookupOutcome::RequestLive;
        }
        let mut guard = self.replay.lock().expect("replay mutex");
        let Some(state) = guard.as_mut() else {
            return ApprovalLookupOutcome::RequestLive;
        };

        if let Some(entry) = state.entries.get(pos_key) {
            if entry.status == "completed" {
                if entry.kind != "approval" {
                    return ApprovalLookupOutcome::Diverged {
                        error: format!(
                            "replay_diverged: Workflow diverged at {} ({pos_key}): expected approval, found {}",
                            pos_ctx.step_id, entry.kind
                        ),
                        stale_approval: None,
                    };
                }
                if let Some(exp_tool) = entry.tool_name.as_deref() {
                    if exp_tool != tool_name {
                        return ApprovalLookupOutcome::Diverged {
                            error: format!(
                                "replay_diverged: Workflow diverged at {} ({pos_key}): approval tool changed from `{exp_tool}` to `{tool_name}`",
                                pos_ctx.step_id
                            ),
                            stale_approval: None,
                        };
                    }
                }
                if let Some(payload) = entry
                    .payload_json
                    .as_deref()
                    .and_then(|s| serde_json::from_str::<JournalApprovalPayload>(s).ok())
                {
                    return ApprovalLookupOutcome::Completed(payload);
                }
            }
        }

        if let Some(existing) = state.pending_approvals.get(pos_key).cloned() {
            state.consumed_approvals.insert(pos_key.to_string());
            if existing.tool_name != tool_name || existing.arguments != *orig_redacted {
                return ApprovalLookupOutcome::Diverged {
                    error: format!(
                        "replay_diverged: Workflow diverged at {} ({pos_key}): approval tool or arguments changed",
                        pos_ctx.step_id
                    ),
                    stale_approval: Some(existing),
                };
            }
            return ApprovalLookupOutcome::RearmPending(existing);
        }

        if let Some(resolved) = state.resolved_approvals.get(pos_key).cloned() {
            if resolved.tool_name != tool_name || resolved.arguments != *orig_redacted {
                return ApprovalLookupOutcome::Diverged {
                    error: format!(
                        "replay_diverged: Workflow diverged at {} ({pos_key}): approval tool or arguments changed",
                        pos_ctx.step_id
                    ),
                    stale_approval: None,
                };
            }
            return ApprovalLookupOutcome::Completed(JournalApprovalPayload {
                approval_id: resolved.approval_id,
                decision: ApprovalDecision {
                    approved: resolved.status == crate::engine::events::ApprovalStatus::Approved,
                    reason: resolved.reason,
                    decided_by: resolved.decided_by.unwrap_or_default(),
                    edited_args: resolved.edited_args,
                },
            });
        }

        if let Some(err) = self.check_miss_before_frontier(state, pos_ctx, pos_key, false) {
            return ApprovalLookupOutcome::Diverged {
                error: err,
                stale_approval: None,
            };
        }

        ApprovalLookupOutcome::RequestLive
    }

    /// Looks up a human input step position (`.../input`) during replay.
    pub fn lookup_human_input(
        &self,
        pos_ctx: &StepPositionContext,
        pos_key: &str,
    ) -> HumanInputLookupOutcome {
        if !self.is_recovering {
            return HumanInputLookupOutcome::RequestLive;
        }
        let mut guard = self.replay.lock().expect("replay mutex");
        let Some(state) = guard.as_mut() else {
            return HumanInputLookupOutcome::RequestLive;
        };

        if let Some(entry) = state.entries.get(pos_key) {
            if entry.status == "completed" {
                if entry.kind != "human_input" {
                    return HumanInputLookupOutcome::Diverged(format!(
                        "replay_diverged: Workflow diverged at {} ({pos_key}): expected human_input, found {}",
                        pos_ctx.step_id, entry.kind
                    ));
                }
                if let Some(payload) = entry
                    .payload_json
                    .as_deref()
                    .and_then(|s| serde_json::from_str::<JournalHumanInputPayload>(s).ok())
                {
                    return HumanInputLookupOutcome::Completed(payload);
                }
            }
        }

        if let Some(existing) = state.pending_inputs.get(pos_key).cloned() {
            state.consumed_inputs.insert(pos_key.to_string());
            return HumanInputLookupOutcome::RearmPending(existing);
        }

        if let Some(resolved) = state.resolved_inputs.get(pos_key).cloned() {
            let outcome = match resolved.status.as_str() {
                "submitted" => {
                    HumanInputOutcome::Submitted(resolved.response_json.unwrap_or(serde_json::Value::Null))
                }
                "expired" => HumanInputOutcome::TimedOut,
                _ => HumanInputOutcome::Cancelled,
            };
            return HumanInputLookupOutcome::Completed(JournalHumanInputPayload {
                request_id: resolved.record.request_id,
                outcome,
            });
        }

        if let Some(err) = self.check_miss_before_frontier(state, pos_ctx, pos_key, false) {
            return HumanInputLookupOutcome::Diverged(err);
        }

        HumanInputLookupOutcome::RequestLive
    }

    /// Checks at step/run completion whether any persisted `pending` approval or human input for this
    /// `trace_id` remained unconsumed (spec §4.3.5 Condition 3).
    pub fn check_unconsumed_pending_waits(&self) -> Option<(String, Vec<ApprovalRequestRecord>)> {
        if !self.is_recovering {
            return None;
        }
        let guard = self.replay.lock().expect("replay mutex");
        let state = guard.as_ref()?;
        let mut stale_aprs = Vec::new();
        let mut first_err: Option<String> = None;
        for (pos_key, apr) in &state.pending_approvals {
            if !state.consumed_approvals.contains(pos_key) {
                if first_err.is_none() {
                    first_err = Some(format!(
                        "replay_diverged: Workflow diverged at {} ({pos_key}): pending approval was never reached during replay",
                        apr.step_id
                    ));
                }
                stale_aprs.push(apr.clone());
            }
        }
        for (pos_key, inp) in &state.pending_inputs {
            if !state.consumed_inputs.contains(pos_key) && first_err.is_none() {
                first_err = Some(format!(
                    "replay_diverged: Workflow diverged at {} ({pos_key}): pending human input was never reached during replay",
                    inp.step_id
                ));
            }
        }
        first_err.map(|err| (err, stale_aprs))
    }

    /// Two-phase write step 1: persist `'started'` BEFORE executing a live call.
    pub async fn write_started(
        &self,
        pos_key: &str,
        kind: &str,
        tool_name: Option<&str>,
        side_effect: bool,
        child_trace_id: Option<&str>,
    ) {
        if !self.enabled {
            return;
        }
        let _ = self
            .store
            .insert_journal_started(
                &self.trace_id,
                pos_key,
                kind,
                tool_name,
                side_effect,
                child_trace_id,
            )
            .await;
    }

    /// Two-phase write step 2: persist `'completed'` with full raw unredacted payload and `active_ms`.
    pub async fn write_completed<T: Serialize>(&self, pos_key: &str, payload: &T, active_ms: u64) {
        if !self.enabled {
            return;
        }
        if let Ok(json_str) = serde_json::to_string(payload) {
            let _ = self
                .store
                .complete_journal_entry(&self.trace_id, pos_key, &json_str, active_ms)
                .await;
        }
        self.persist_active_exec_ms().await;
    }

    /// Single-phase write for resolved pauses (`approval`, `human_input`) or metadata.
    pub async fn upsert_completed<T: Serialize>(
        &self,
        pos_key: &str,
        kind: &str,
        tool_name: Option<&str>,
        child_trace_id: Option<&str>,
        payload: &T,
        active_ms: u64,
    ) {
        if !self.enabled {
            return;
        }
        if let Ok(json_str) = serde_json::to_string(payload) {
            let _ = self
                .store
                .upsert_journal_completed(
                    &self.trace_id,
                    pos_key,
                    kind,
                    tool_name,
                    false,
                    child_trace_id,
                    &json_str,
                    active_ms,
                )
                .await;
        }
        self.persist_active_exec_ms().await;
    }

    /// Re-registers replayed `SourceRecord`s into the current `RunTaskState` so downstream
    /// live calls and citation checks see consistent source IDs.
    pub fn replay_recorded_sources(sources: &[SourceRecord]) {
        if sources.is_empty() {
            return;
        }
        if let Some(state) = crate::registry::connections::current_run_state() {
            match &state.source_scope {
                crate::registry::connections::SourceScope::Direct(counter) => {
                    for src in sources {
                        if let Some(n) = src
                            .id
                            .strip_prefix('S')
                            .and_then(|s| s.parse::<usize>().ok())
                        {
                            counter.fetch_max(n.saturating_add(1), Ordering::SeqCst);
                        } else {
                            counter.fetch_add(1, Ordering::SeqCst);
                        }
                        if let Some(root_list) = &state.run_sources {
                            if let Ok(mut guard) = root_list.lock() {
                                guard.push(src.clone());
                            }
                        }
                    }
                }
                crate::registry::connections::SourceScope::Buffered(buf) => {
                    for src in sources {
                        buf.record_replayed(src.clone());
                    }
                }
            }
        }
    }
}
