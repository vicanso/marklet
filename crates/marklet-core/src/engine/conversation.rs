use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, Weak};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::config::secrets::SecretRedactor;

/// Maximum active + waiting runs allowed per `(workspace_id, owner_workflow, conversation_key)`.
pub const MAX_CONVERSATION_QUEUE_DEPTH: usize = 20;

/// Pre-enqueued admission ticket passed from daemon `start_run` into the runner.
pub struct QueuedRunTicket {
    pub ticket: ConversationTicket,
    pub already_inserted: bool,
    pub started_at: Option<String>,
}

/// Builds the redacted turn `output` JSON payload: validated JSON when `output_schema` is set,
/// or `{ "text": final_output }` when absent.
pub fn build_turn_output_json(
    output_schema: Option<&Value>,
    final_output: Option<&str>,
    redactor: &SecretRedactor,
) -> Value {
    if output_schema.is_some() {
        let parsed =
            serde_json::from_str::<Value>(final_output.unwrap_or("")).unwrap_or(Value::Null);
        redactor.redact_json(&parsed)
    } else {
        json!({ "text": redactor.redact_str(final_output.unwrap_or("")) })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConversationTurnView {
    pub turn_index: usize,
    pub run_id: String,
    pub actor: String,
    pub input: Value,
    pub output: Value,
    pub at: String,
}

impl ConversationTurnView {
    /// Serializes a turn into the template representation `{ run_id, actor, input, output, at }`.
    pub fn to_template_value(&self) -> Value {
        json!({
            "run_id": self.run_id,
            "actor": self.actor,
            "input": self.input,
            "output": self.output,
            "at": self.at,
        })
    }

    /// Serializes a turn into the TypeScript `ConversationTurnView` representation `{ runId, actor, input, output, at }`.
    pub fn to_ts_value(&self) -> Value {
        json!({
            "runId": self.run_id,
            "actor": self.actor,
            "input": self.input,
            "output": self.output,
            "at": self.at,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConversationContext {
    pub key: String,
    pub owner_workflow: String,
    pub max_chars: usize,
    #[serde(default)]
    pub turns: Vec<ConversationTurnView>,
}

impl ConversationContext {
    /// Returns the most recent turn, or `None` when empty.
    pub fn last_turn(&self) -> Option<&ConversationTurnView> {
        self.turns.last()
    }

    /// Returns all turns formatted for `{{conversation.turns}}`.
    pub fn template_turns_value(&self) -> Value {
        Value::Array(
            self.turns
                .iter()
                .map(ConversationTurnView::to_template_value)
                .collect(),
        )
    }

    /// Returns the latest turn formatted for `{{conversation.last}}` (`null` when empty).
    pub fn template_last_value(&self) -> Value {
        self.last_turn()
            .map(ConversationTurnView::to_template_value)
            .unwrap_or(Value::Null)
    }

    /// Returns the TypeScript `ConversationView` JSON payload for `ctx.run.conversation`.
    pub fn to_ts_value(&self) -> Value {
        let turns: Vec<Value> = self
            .turns
            .iter()
            .map(ConversationTurnView::to_ts_value)
            .collect();
        let last = self
            .last_turn()
            .map(ConversationTurnView::to_ts_value)
            .unwrap_or(Value::Null);
        json!({
            "key": self.key,
            "turns": turns,
            "last": last,
        })
    }

    /// Formats the compact Markdown transcript (`Turn i (actor): ...`), dropping oldest turns first
    /// so the rendered character length remains `<= self.max_chars`.
    pub fn format_markdown(&self) -> String {
        format_conversation_markdown(&self.turns, self.max_chars)
    }
}

fn format_turn_payload(val: &Value) -> String {
    match val {
        Value::String(s) => s.clone(),
        other => serde_json::to_string(other).unwrap_or_else(|_| other.to_string()),
    }
}

fn format_single_turn_markdown(ordinal: usize, turn: &ConversationTurnView) -> String {
    let idx = if turn.turn_index > 0 {
        turn.turn_index
    } else {
        ordinal
    };
    let actor = if turn.actor.trim().is_empty() {
        "local"
    } else {
        turn.actor.trim()
    };
    format!(
        "Turn {idx} ({actor}):\nInput: {}\nOutput: {}",
        format_turn_payload(&turn.input),
        format_turn_payload(&turn.output)
    )
}

fn truncate_to_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    if max_chars <= 3 {
        return text.chars().take(max_chars).collect();
    }
    let mut out: String = text.chars().take(max_chars - 3).collect();
    out.push_str("...");
    out
}

/// Formats `turns` as compact Markdown, dropping oldest turns first to fit within `max_chars`.
pub fn format_conversation_markdown(turns: &[ConversationTurnView], max_chars: usize) -> String {
    if turns.is_empty() || max_chars == 0 {
        return String::new();
    }
    let blocks: Vec<String> = turns
        .iter()
        .enumerate()
        .map(|(i, t)| format_single_turn_markdown(i + 1, t))
        .collect();

    for start in 0..blocks.len() {
        let joined = blocks[start..].join("\n\n");
        if joined.chars().count() <= max_chars {
            return joined;
        }
    }

    truncate_to_chars(blocks.last().map(String::as_str).unwrap_or(""), max_chars)
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ConversationScopeKey {
    pub workspace_id: String,
    pub owner_workflow: String,
    pub key: String,
}

impl ConversationScopeKey {
    pub fn new(
        workspace_id: impl Into<String>,
        owner_workflow: impl Into<String>,
        key: impl Into<String>,
    ) -> Self {
        Self {
            workspace_id: workspace_id.into(),
            owner_workflow: owner_workflow.into(),
            key: key.into(),
        }
    }
}

struct WaiterEntry {
    id: u64,
    tx: oneshot::Sender<()>,
}

struct KeyQueueState {
    active: bool,
    waiters: VecDeque<WaiterEntry>,
}

struct KeyQueue {
    scope_key: ConversationScopeKey,
    queues: Weak<StdMutex<HashMap<ConversationScopeKey, Arc<KeyQueue>>>>,
    state: StdMutex<KeyQueueState>,
    next_waiter_id: AtomicU64,
}

/// In-process strict-FIFO coordinator serializing runs sharing `(workspace_id, owner_workflow, key)`.
#[derive(Default)]
pub struct ConversationCoordinator {
    queues: Arc<StdMutex<HashMap<ConversationScopeKey, Arc<KeyQueue>>>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QueuedCancelled;

/// Admission ticket returned synchronously by `ConversationCoordinator::try_enqueue`.
pub enum ConversationTicket {
    Acquired(ConversationLockGuard),
    Queued(QueuedTicket),
}

impl ConversationTicket {
    /// Returns `true` when another run already holds or waits on this key lock.
    pub fn is_queued(&self) -> bool {
        matches!(self, ConversationTicket::Queued(_))
    }

    /// Waits in strict FIFO order until this ticket acquires the key lock or `cancel` fires.
    pub async fn acquire(
        self,
        cancel: Option<&CancellationToken>,
    ) -> Result<ConversationLockGuard, QueuedCancelled> {
        match self {
            ConversationTicket::Acquired(guard) => Ok(guard),
            ConversationTicket::Queued(mut ticket) => {
                let wait_res = match cancel {
                    Some(tok) => {
                        tokio::select! {
                            biased;
                            _ = tok.cancelled() => return Err(QueuedCancelled),
                            res = &mut ticket.rx => res,
                        }
                    }
                    None => (&mut ticket.rx).await,
                };
                match wait_res {
                    Ok(()) => {
                        ticket.handed_off = true;
                        Ok(ConversationLockGuard {
                            queue: ticket.queue.clone(),
                        })
                    }
                    Err(_) => Err(QueuedCancelled),
                }
            }
        }
    }
}

pub struct QueuedTicket {
    queue: Arc<KeyQueue>,
    waiter_id: u64,
    rx: oneshot::Receiver<()>,
    handed_off: bool,
}

impl Drop for QueuedTicket {
    fn drop(&mut self) {
        if self.handed_off {
            return;
        }
        let was_waiting = {
            let mut st = self.queue.state.lock().expect("conversation queue mutex");
            if let Some(pos) = st.waiters.iter().position(|w| w.id == self.waiter_id) {
                st.waiters.remove(pos);
                true
            } else {
                false
            }
        };
        if !was_waiting && self.rx.try_recv().is_ok() {
            release_active(&self.queue);
        }
    }
}

/// Exclusive key lock guard held for the entire lifecycle of an owning conversation run.
pub struct ConversationLockGuard {
    queue: Arc<KeyQueue>,
}

impl Drop for ConversationLockGuard {
    fn drop(&mut self) {
        release_active(&self.queue);
    }
}

fn release_active(queue: &Arc<KeyQueue>) {
    let became_idle = {
        let mut st = queue.state.lock().expect("conversation queue mutex");
        let mut handed = false;
        while let Some(next) = st.waiters.pop_front() {
            if next.tx.send(()).is_ok() {
                handed = true;
                break;
            }
        }
        if !handed {
            st.active = false;
        }
        !st.active && st.waiters.is_empty()
    };

    if became_idle
        && let Some(map_arc) = queue.queues.upgrade()
        && let Ok(mut map) = map_arc.lock()
    {
        if let Some(cur) = map.get(&queue.scope_key)
            && Arc::ptr_eq(cur, queue)
        {
            let idle = queue
                .state
                .lock()
                .map(|st| !st.active && st.waiters.is_empty())
                .unwrap_or(false);
            if idle {
                map.remove(&queue.scope_key);
            }
        }
    }
}

impl ConversationCoordinator {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reserves a FIFO queue slot for `(workspace_id, owner_workflow, key)`, failing immediately
    /// when `active + waiting >= MAX_CONVERSATION_QUEUE_DEPTH`.
    pub fn try_enqueue(
        &self,
        workspace_id: &str,
        owner_workflow: &str,
        key: &str,
    ) -> Result<ConversationTicket, String> {
        let scope_key = ConversationScopeKey::new(workspace_id, owner_workflow, key);
        let mut map = self.queues.lock().expect("conversation coordinator mutex");
        let queue = map
            .entry(scope_key.clone())
            .or_insert_with(|| {
                Arc::new(KeyQueue {
                    scope_key,
                    queues: Arc::downgrade(&self.queues),
                    state: StdMutex::new(KeyQueueState {
                        active: false,
                        waiters: VecDeque::new(),
                    }),
                    next_waiter_id: AtomicU64::new(1),
                })
            })
            .clone();

        // Lock queue state before releasing map lock so release_active cannot prune an active entry.
        let mut st = queue.state.lock().expect("conversation queue mutex");
        let depth = usize::from(st.active) + st.waiters.len();
        if depth >= MAX_CONVERSATION_QUEUE_DEPTH {
            return Err(format!(
                "conversation_queue_full: queue limit ({MAX_CONVERSATION_QUEUE_DEPTH}) reached for conversation key `{key}`"
            ));
        }

        if !st.active && st.waiters.is_empty() {
            st.active = true;
            drop(st);
            return Ok(ConversationTicket::Acquired(ConversationLockGuard { queue }));
        }

        let waiter_id = queue.next_waiter_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        st.waiters.push_back(WaiterEntry { id: waiter_id, tx });
        Ok(ConversationTicket::Queued(QueuedTicket {
            queue: queue.clone(),
            waiter_id,
            rx,
            handed_off: false,
        }))
    }

    /// Returns `(active, waiting)` counts for `(workspace_id, owner_workflow, key)` for diagnostics/tests.
    pub fn queue_depth(&self, workspace_id: &str, owner_workflow: &str, key: &str) -> usize {
        let scope_key = ConversationScopeKey::new(workspace_id, owner_workflow, key);
        let map = self.queues.lock().expect("conversation coordinator mutex");
        let Some(queue) = map.get(&scope_key) else {
            return 0;
        };
        let st = queue.state.lock().expect("conversation queue mutex");
        usize::from(st.active) + st.waiters.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn coordinator_enforces_fifo_cap_20_and_cancellation() {
        let coord = Arc::new(ConversationCoordinator::new());

        let first = coord.try_enqueue("ws", "wf", "k1").unwrap();
        assert!(!first.is_queued());
        let first_guard = first.acquire(None).await.unwrap();

        let mut waiters = Vec::new();
        for _ in 1..MAX_CONVERSATION_QUEUE_DEPTH {
            let t = coord.try_enqueue("ws", "wf", "k1").unwrap();
            assert!(t.is_queued());
            waiters.push(t);
        }
        assert_eq!(coord.queue_depth("ws", "wf", "k1"), MAX_CONVERSATION_QUEUE_DEPTH);

        let err = coord
            .try_enqueue("ws", "wf", "k1")
            .err()
            .expect("21st run must fail");
        assert!(err.starts_with("conversation_queue_full:"), "{err}");

        // Distinct keys remain unblocked and independent.
        let other = coord.try_enqueue("ws", "wf", "k2").unwrap();
        assert!(!other.is_queued());
        drop(other);

        // Cancelling the 2nd waiter removes it cleanly and frees a queue slot.
        let tok = CancellationToken::new();
        tok.cancel();
        let cancelled = waiters.remove(0).acquire(Some(&tok)).await;
        assert!(cancelled.is_err());
        assert_eq!(
            coord.queue_depth("ws", "wf", "k1"),
            MAX_CONVERSATION_QUEUE_DEPTH - 1
        );

        // Verify strict FIFO wakeup order for remaining waiters.
        let order = Arc::new(StdMutex::new(Vec::new()));
        let mut handles = Vec::new();
        for (idx, ticket) in waiters.into_iter().enumerate() {
            let order_c = order.clone();
            handles.push(tokio::spawn(async move {
                let _g = ticket.acquire(None).await.unwrap();
                order_c.lock().unwrap().push(idx);
            }));
        }
        tokio::task::yield_now().await;
        drop(first_guard);
        for h in handles {
            h.await.unwrap();
        }
        assert_eq!(
            *order.lock().unwrap(),
            (0..(MAX_CONVERSATION_QUEUE_DEPTH - 2)).collect::<Vec<_>>()
        );
        assert_eq!(coord.queue_depth("ws", "wf", "k1"), 0);
    }

    #[test]
    fn markdown_formatter_drops_oldest_turns_to_fit_max_chars() {
        let turns: Vec<ConversationTurnView> = (1..=4)
            .map(|i| ConversationTurnView {
                turn_index: i,
                run_id: format!("trc_{i}"),
                actor: "alice".to_string(),
                input: json!({ "q": format!("question_{i}_payload_padding") }),
                output: json!({ "a": format!("answer_{i}_payload_padding") }),
                at: "2026-12-03T00:00:00Z".to_string(),
            })
            .collect();

        let full = format_conversation_markdown(&turns, 10_000);
        assert!(full.contains("Turn 1 (alice):"));
        assert!(full.contains("Turn 4 (alice):"));

        // Limit tightly so oldest turns are dropped while keeping the newest turn intact.
        let single_len = format_conversation_markdown(&turns[3..4], 10_000)
            .chars()
            .count();
        let trimmed = format_conversation_markdown(&turns, single_len + 10);
        assert!(trimmed.chars().count() <= single_len + 10);
        assert!(!trimmed.contains("question_1_payload_padding"));
        assert!(trimmed.contains("Turn 4 (alice):"));
        assert!(trimmed.contains("answer_4_payload_padding"));
    }
}
