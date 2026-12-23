import { computed, effect, List, signal, Text, untracked, View } from "nsh";
import { L } from "../../lib/i18n";
import {
  fetchRunDetail,
  fetchWorkflowConversation,
  getActiveWorkspaceId,
  getActorGroups,
  getConversationRevision,
  getLiveRunRecords,
  getRuns,
  getStreamingText,
  getWorkflowLiveDetail,
  openRunDetail,
  refreshWorkspaceTests,
  saveRunAsEvalCase,
  saveRunAsTestCase,
  setWorkflowPaneTab,
  startWorkflowRun,
} from "../../store/appStore";
import type { ConversationTurnView, RunDetail, WorkflowDetail } from "../../store/types";
import { alpha, Button, cardEdge, Collapsible, colors, corner, Input, pushToast } from "../../ui";
import {
  buildChatPayload,
  type ChatTurnRow,
  collectChatActorPresets,
  mergeChatTurnRows,
  type OptimisticChatTurn,
  parseActorRef,
} from "./workflowChatHelpers";
import { WorkflowChatTurnCell } from "./WorkflowChatTurnCell";

export interface WorkflowChatPanelProps {
  workflowName: string | null;
  detail: WorkflowDetail | null;
  /** Optional preloaded turns/details for standalone UI harnesses/tests. */
  prefetchedTurns?: ConversationTurnView[];
  prefetchedRunDetails?: Record<string, RunDetail>;
  prefetchedSummary?: string | null;
}

export function WorkflowChatPanel(props: WorkflowChatPanelProps) {
  const actorId = signal("user:local");
  const keyByWorkflow = signal<Record<string, string>>({});
  const keyCounter = signal(1);
  const draftMessage = signal("");
  const sending = signal(false);
  const fetchedTurns = signal<ConversationTurnView[]>([]);
  const fetchedSummary = signal<string | null>(null);
  const showSummary = signal(false);
  const loadingTurns = signal(false);
  const loadError = signal<string | null>(null);
  const optimisticTurns = signal<OptimisticChatTurn[]>([]);
  const runDetailsById = signal<Record<string, RunDetail>>({});
  const savingTestByRunId = signal<Record<string, boolean>>({});
  const savedTestByRunId = signal<Record<string, boolean>>({});
  const savingEvalByRunId = signal<Record<string, boolean>>({});
  const savedEvalByRunId = signal<Record<string, boolean>>({});
  let turnsFetchSeq = 0;
  const inflightDetailIds = new Set<string>();

  const canonicalWorkflow = () =>
    props.detail?.parsed?.name || props.workflowName || "";

  const defaultKeyFor = (wf: string) => (wf ? `studio:${wf}` : "studio:chat");

  const conversationKey = () => {
    const wf = canonicalWorkflow();
    const map = keyByWorkflow();
    return wf && wf in map ? map[wf] : defaultKeyFor(wf);
  };

  const setConversationKey = (nextKey: string) => {
    const wf = canonicalWorkflow();
    if (!wf) return;
    keyByWorkflow.update((prev) => ({ ...prev, [wf]: nextKey }));
  };

  const actorPresets = computed(() =>
    collectChatActorPresets(getActorGroups(), props.detail?.parsed?.allowed_actors),
  );

  // Load persisted Conversation turns whenever workflow/key/revision updates.
  effect(() => {
    if (props.prefetchedTurns !== undefined) {
      fetchedTurns.set(props.prefetchedTurns);
      fetchedSummary.set(props.prefetchedSummary ?? null);
      loadingTurns.set(false);
      loadError.set(null);
      return;
    }
    const wsId = getActiveWorkspaceId();
    const wf = canonicalWorkflow();
    const key = conversationKey().trim();
    void getConversationRevision();
    if (!wsId || !wf || !key || !props.detail?.parsed?.conversation) {
      fetchedTurns.set([]);
      fetchedSummary.set(null);
      showSummary.set(false);
      loadingTurns.set(false);
      loadError.set(null);
      return;
    }
    const seq = ++turnsFetchSeq;
    loadingTurns.set(true);
    loadError.set(null);
    void fetchWorkflowConversation(wf, key, wsId)
      .then((res) => {
        if (seq !== turnsFetchSeq) return;
        fetchedTurns.set(Array.isArray(res.turns) ? res.turns : []);
        fetchedSummary.set(
          typeof res.summary === "string" && res.summary.trim() ? res.summary.trim() : null,
        );
        loadingTurns.set(false);
      })
      .catch((err) => {
        if (seq !== turnsFetchSeq) return;
        fetchedSummary.set(null);
        loadError.set(String(err));
        loadingTurns.set(false);
      });
  });

  // Lazily hydrate RunDetail per turn so `[S<n>]` citation Popover chips resolve source chunks.
  effect(() => {
    const prefetched = props.prefetchedRunDetails;
    if (prefetched) {
      runDetailsById.update((prev) => {
        if (Object.keys(prefetched).every((k) => k in prev)) return prev;
        return { ...prefetched, ...prev };
      });
    }
    if (props.prefetchedTurns !== undefined) return;
    const turns = fetchedTurns();
    const cached = untracked(runDetailsById);
    const live = getWorkflowLiveDetail();
    if (live?.run?.trace_id && !cached[live.run.trace_id]) {
      runDetailsById.update((prev) => ({ ...prev, [live.run.trace_id]: live }));
    }
    for (const t of turns) {
      if (!t.run_id || cached[t.run_id] || inflightDetailIds.has(t.run_id)) continue;
      inflightDetailIds.add(t.run_id);
      void fetchRunDetail(t.run_id)
        .then((det) => {
          if (det?.run?.trace_id) {
            runDetailsById.update((prev) => ({ ...prev, [t.run_id]: det }));
          }
        })
        .catch(() => {})
        .finally(() => {
          inflightDetailIds.delete(t.run_id);
        });
    }
  });

  const turnRows = computed<ChatTurnRow[]>(() =>
    mergeChatTurnRows({
      workflowName: canonicalWorkflow(),
      conversationKey: conversationKey().trim(),
      persisted: fetchedTurns(),
      optimistic: optimisticTurns(),
      runs: [...getRuns(), ...Object.values(getLiveRunRecords())],
      liveDetail: getWorkflowLiveDetail(),
      detailsById: runDetailsById(),
      getStream: getStreamingText,
    }),
  );

  const handleSend = async () => {
    const wf = canonicalWorkflow();
    const message = draftMessage().trim();
    const key = conversationKey().trim() || defaultKeyFor(wf);
    if (!wf || !message || sending()) return;
    const actor = actorId().trim() || "user:local";
    const payload = buildChatPayload(props.detail?.inputs ?? [], message);
    sending.set(true);
    try {
      const run = await startWorkflowRun({
        workflowName: wf,
        input: payload,
        actor: parseActorRef(actor),
        conversation: { key },
        origin: "debug",
        switchToSessions: false,
      });
      draftMessage.set("");
      optimisticTurns.update((prev) => [
        ...prev,
        {
          run,
          userText: message,
          actorId: actor,
          conversationKey: key,
          at: run.started_at || new Date().toISOString(),
        },
      ]);
      if (run.status === "completed" || run.status === "failed") {
        void fetchWorkflowConversation(wf, key, getActiveWorkspaceId())
          .then((res) => fetchedTurns.set(Array.isArray(res.turns) ? res.turns : []))
          .catch(() => {});
      }
    } catch (err) {
      pushToast({
        title: L("Failed to send chat turn", "发送对话失败"),
        description: String(err),
        tone: "danger",
      });
    } finally {
      sending.set(false);
    }
  };

  const handleNewConversation = () => {
    const wf = canonicalWorkflow();
    const currentKey = conversationKey().trim();
    if (!wf) return;
    const nextSeq = keyCounter() + 1;
    keyCounter.set(nextSeq);
    optimisticTurns.update((prev) => prev.filter((t) => t.conversationKey !== currentKey));
    fetchedTurns.set([]);
    loadError.set(null);
    setConversationKey(`${defaultKeyFor(wf)}:${nextSeq}`);
    pushToast({
      title: L("Started new conversation", "已开启新对话"),
      tone: "info",
    });
  };

  const handleSaveTurnAsTest = async (runId: string) => {
    if (!runId || savingTestByRunId()[runId]) return;
    savingTestByRunId.update((prev) => ({ ...prev, [runId]: true }));
    try {
      const saved = await saveRunAsTestCase(runId);
      savedTestByRunId.update((prev) => ({ ...prev, [runId]: true }));
      void refreshWorkspaceTests(getActiveWorkspaceId());
      pushToast({
        title: L("Saved as test case", "已保存为测试用例"),
        description: saved.case_name,
        tone: "success",
      });
    } catch (err) {
      pushToast({
        title: L("Failed to save test case", "保存测试用例失败"),
        description: String(err),
        tone: "danger",
      });
    } finally {
      savingTestByRunId.update((prev) => ({ ...prev, [runId]: false }));
    }
  };

  const handleAddTurnToEval = async (runId: string) => {
    const wf = canonicalWorkflow();
    if (!wf || !runId || savingEvalByRunId()[runId]) return;
    savingEvalByRunId.update((prev) => ({ ...prev, [runId]: true }));
    try {
      await saveRunAsEvalCase(wf, runId);
      savedEvalByRunId.update((prev) => ({ ...prev, [runId]: true }));
    } catch (err) {
      pushToast({
        title: L("Failed to add to eval suite", "加入评测集失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      savingEvalByRunId.update((prev) => ({ ...prev, [runId]: false }));
    }
  };

  return (
    <View testID="wf-chat-panel" style={{ flex: 1 }}>
      {/* Top conversation controls: key + new conversation + simulated Actor picker */}
      <View
        style={{
          paddingHorizontal: 16,
          paddingBottom: 10,
          gap: 8,
          borderBottomWidth: 1,
          borderColor: cardEdge(),
        }}
      >
        <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
          <Text style={{ fontSize: 11.5, fontWeight: "600", color: colors.faint }}>
            {L("Key", "对话键")}
          </Text>
          <View style={{ flex: 1, minWidth: 0 }}>
            <Input
              testID="wf-chat-conversation-key"
              accessibilityLabel={L("Conversation key", "对话键")}
              value={conversationKey()}
              placeholder={defaultKeyFor(canonicalWorkflow())}
              onChange={(val) => setConversationKey(val)}
            />
          </View>
          <Button
            size="sm"
            variant="outline"
            icon="refresh"
            label={L("New conversation", "新对话")}
            testID="wf-chat-new-conversation"
            accessibilityLabel={L("Start a new conversation", "开启新对话")}
            onPress={handleNewConversation}
          />
        </View>

        <View style={{ gap: 6 }}>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
            <Text style={{ fontSize: 11.5, fontWeight: "600", color: colors.faint }}>
              {L("Actor", "模拟主体")}
            </Text>
            <View style={{ flex: 1, minWidth: 0 }}>
              <Input
                testID="wf-chat-actor-id"
                accessibilityLabel={L("Simulated Actor ID", "模拟主体 Actor ID")}
                value={actorId()}
                placeholder="user:local"
                onChange={(val) => actorId.set(val)}
              />
            </View>
          </View>
          <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 4 }}>
            <Each of={actorPresets()} key={(p) => p}>
              {(preset) => (
                <Button
                  size="sm"
                  variant="ghost"
                  checked={actorId() === preset()}
                  testID={`wf-chat-actor-preset-${preset()}`}
                  label={preset()}
                  onPress={() => actorId.set(preset())}
                />
              )}
            </Each>
          </View>
        </View>
      </View>

      <If when={Boolean(loadError())}>
        <View style={{ paddingHorizontal: 16, paddingTop: 8 }}>
          <Text style={{ fontSize: 12, color: colors.warn }}>
            {L(
              `Conversation load error: ${loadError()}`,
              `读取对话历史失败：${loadError()}`,
            )}
          </Text>
        </View>
      </If>

      <If when={Boolean(fetchedSummary())}>
        <View
          testID="wf-chat-compacted-summary"
          style={{
            marginHorizontal: 16,
            marginTop: 8,
            borderRadius: corner.field,
            borderCurve: "continuous",
            borderWidth: 1,
            borderColor: cardEdge(),
            backgroundColor: alpha(colors.text, 0.025),
            paddingHorizontal: 10,
            paddingVertical: 6,
            gap: 6,
          }}
        >
          <View
            style={{
              flexDirection: "row",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 8,
            }}
          >
            <Text style={{ fontSize: 12, fontWeight: "600", color: colors.muted }}>
              {L("Compacted earlier context", "已自动压缩早期对话摘要")}
            </Text>
            <Button
              size="sm"
              variant="ghost"
              icon={showSummary() ? "chevron-down" : "chevron"}
              expanded={showSummary()}
              testID="wf-chat-summary-toggle"
              label={showSummary() ? L("Hide", "收起") : L("Show", "查看")}
              onPress={() => showSummary.set(!showSummary())}
            />
          </View>
          <Collapsible
            open={showSummary()}
            content={
              <Text
                testID="wf-chat-summary-text"
                style={{ fontSize: 12, color: colors.text, lineHeight: 18 }}
              >
                {fetchedSummary() ?? ""}
              </Text>
            }
          />
        </View>
      </If>

      {/* Virtualized Turn History List (strictly zero signals inside row cells) */}
      <List
        testID="wf-chat-turns-list"
        each={turnRows()}
        keyExtractor={(row) => row.id}
        initialScrollAtEnd
        style={{ flex: 1 }}
        contentStyle={{ paddingHorizontal: 16, paddingVertical: 12, gap: 12 }}
        empty={
          <View
            testID="wf-chat-empty"
            style={{ paddingVertical: 28, paddingHorizontal: 12, alignItems: "center", gap: 6 }}
          >
            <Text style={{ fontSize: 13, fontWeight: "600", color: colors.text }}>
              {loadingTurns()
                ? L("Loading conversation…", "正在加载对话历史…")
                : L("Start a multi-turn test conversation", "开始多轮对话调试")}
            </Text>
            <Text style={{ fontSize: 12, color: colors.muted, textAlign: "center" }}>
              {L(
                "Messages persist per conversation key and preserve prior context, citations, and test export.",
                "对话消息按对话键持久化上下文，支持引用核验与保存为测试用例。",
              )}
            </Text>
          </View>
        }
      >
        {(row, idx) => (
          <WorkflowChatTurnCell
            row={row()}
            index={idx()}
            runDetail={runDetailsById()[row().runId]}
            savingTest={Boolean(savingTestByRunId()[row().runId])}
            savedTest={Boolean(savedTestByRunId()[row().runId])}
            savingEval={Boolean(savingEvalByRunId()[row().runId])}
            savedEval={Boolean(savedEvalByRunId()[row().runId])}
            onSaveAsTest={(rid) => void handleSaveTurnAsTest(rid)}
            onAddToEval={(rid) => void handleAddTurnToEval(rid)}
            onOpenEvals={() => setWorkflowPaneTab("evals")}
            onOpenRun={(rid) => void openRunDetail(rid)}
          />
        )}
      </List>

      {/* Bottom Chat Composer */}
      <View
        style={{
          paddingHorizontal: 16,
          paddingVertical: 12,
          borderTopWidth: 1,
          borderColor: cardEdge(),
          backgroundColor: colors.background,
          gap: 8,
        }}
      >
        <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
          <View style={{ flex: 1, minWidth: 0 }}>
            <Input
              testID="wf-chat-input"
              accessibilityLabel={L("Chat message input", "对话消息输入框")}
              value={draftMessage()}
              placeholder={L("Send a message to test multi-turn…", "输入消息测试多轮对话…")}
              onChange={(val) => draftMessage.set(val)}
              onSubmit={() => void handleSend()}
            />
          </View>
          <Button
            size="sm"
            variant="primary"
            icon="play"
            label={L("Send", "发送")}
            testID="wf-chat-send-btn"
            accessibilityLabel={L("Send chat turn", "发送消息")}
            loading={sending()}
            disabled={!draftMessage().trim() || sending()}
            onPress={() => void handleSend()}
          />
        </View>
      </View>
    </View>
  );
}
