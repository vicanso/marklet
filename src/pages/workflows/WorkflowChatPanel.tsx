import { List, signal, Text, View } from "nsh";
import { L } from "../../lib/i18n";
import { useWorkbenchStore } from "../../store/workbenchStore";
import type { WorkflowDetail } from "../../store/types";
import { alpha, Button, cardEdge, Collapsible, colors, corner, Input } from "../../ui";
import { WorkflowChatTurnCell } from "./WorkflowChatTurnCell";

export interface WorkflowChatPanelProps {
  workflowName: string | null;
  detail: WorkflowDetail | null;
}

export function WorkflowChatPanel(props: WorkflowChatPanelProps) {
  const store = useWorkbenchStore();
  const chat = store.conversations.open(() => ({
    workspaceId: store.workspaces.activeWorkspaceId(),
    workflowName: props.workflowName,
    detail: props.detail,
  }));

  const actorId = signal("user:local");
  const draftMessage = signal("");
  const showSummary = signal(false);

  const handleSend = async () => {
    const msg = draftMessage().trim();
    if (!msg) return;
    if (await chat.send(msg, actorId())) {
      draftMessage.set("");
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
              value={chat.conversationKey()}
              placeholder={chat.workflowName() ? `studio:${chat.workflowName()}` : "studio:chat"}
              onChange={(val) => chat.setConversationKey(val)}
            />
          </View>
          <Button
            size="sm"
            variant="outline"
            icon="refresh"
            label={L("New conversation", "新对话")}
            testID="wf-chat-new-conversation"
            accessibilityLabel={L("Start a new conversation", "开启新对话")}
            onPress={() => chat.startNewConversation()}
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
            <Each of={chat.actorPresets()} key={(p) => p}>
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

      <If when={Boolean(chat.error())}>
        <View style={{ paddingHorizontal: 16, paddingTop: 8 }}>
          <Text style={{ fontSize: 12, color: colors.warn }}>
            {L(
              `Conversation load error: ${chat.error()}`,
              `读取对话历史失败：${chat.error()}`,
            )}
          </Text>
        </View>
      </If>

      <If when={Boolean(chat.summary())}>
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
                {chat.summary() ?? ""}
              </Text>
            }
          />
        </View>
      </If>

      {/* Virtualized Turn History List (strictly zero signals inside row cells) */}
      <List
        testID="wf-chat-turns-list"
        each={chat.turns()}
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
              {chat.loading()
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
            runDetail={chat.runDetailsById()[row().runId]}
            savingTest={chat.isSavingTest(row().runId)}
            savedTest={chat.isSavedTest(row().runId)}
            savingEval={chat.isSavingEval(row().runId)}
            savedEval={chat.isSavedEval(row().runId)}
            onSaveAsTest={(rid) => void chat.saveTurnAsTestCase(rid)}
            onAddToEval={(rid) => void chat.saveTurnAsEvalCase(rid)}
            onOpenEvals={() => store.workflows.setPaneTab("evals")}
            onOpenRun={(rid) => void store.shell.openRunDetail(rid)}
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
            loading={chat.sending()}
            disabled={!draftMessage().trim() || chat.sending()}
            onPress={() => void handleSend()}
          />
        </View>
      </View>
    </View>
  );
}
