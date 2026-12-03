import { Text, View } from "nsh";
import { RunCitationChips } from "../../components/CitationChips";
import { L } from "../../lib/i18n";
import {
  isTerminalRunStatus,
  runStatusBadgeVariant,
  runStatusLabel,
} from "../../lib/statusFormat";
import { formatLocalClock } from "../../lib/time";
import type { RunDetail } from "../../store/types";
import {
  alpha,
  Badge,
  Button,
  cardEdge,
  colors,
  corner,
  MarkdownView,
  mono,
} from "../../ui";
import type { ChatTurnRow } from "./workflowChatHelpers";

export interface WorkflowChatTurnCellProps {
  row: ChatTurnRow;
  index: number;
  runDetail?: RunDetail;
  savingTest: boolean;
  savedTest: boolean;
  savingEval: boolean;
  savedEval: boolean;
  onSaveAsTest: (runId: string) => void;
  onAddToEval: (runId: string) => void;
  onOpenEvals: () => void;
  onOpenRun: (runId: string) => void;
}

/** Recycled `<List>` row cell for a single multi-turn Conversation exchange (zero local signals). */
export function WorkflowChatTurnCell(props: WorkflowChatTurnCellProps) {
  return (
    <View testID={`wf-chat-turn-${props.index}`} style={{ gap: 8 }}>
      {/* User turn bubble */}
      <View
        style={{
          alignSelf: "flex-end",
          maxWidth: "88%",
          borderRadius: corner.field + 2,
          borderCurve: "continuous",
          backgroundColor: alpha(colors.accent, 0.12),
          borderWidth: 1,
          borderColor: alpha(colors.accent, 0.24),
          paddingHorizontal: 12,
          paddingVertical: 8,
          gap: 4,
        }}
      >
        <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
          <Badge size="sm" variant="neutral" label={props.row.actor} />
          <Text style={{ fontSize: 11, color: colors.faint }}>
            {L(`Turn ${props.row.turnNumber}`, `第 ${props.row.turnNumber} 轮`)}
          </Text>
        </View>
        <View selectable>
          <Text style={{ fontSize: 13, lineHeight: 19, color: colors.text }}>
            {props.row.userText || L("(empty message)", "(空消息)")}
          </Text>
        </View>
      </View>

      {/* Assistant turn bubble */}
      <View
        style={{
          borderRadius: corner.field + 2,
          borderCurve: "continuous",
          borderWidth: 1,
          borderColor: cardEdge(),
          backgroundColor: colors.surface,
          paddingHorizontal: 12,
          paddingVertical: 10,
          gap: 8,
        }}
      >
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 8,
            flexWrap: "wrap",
          }}
        >
          <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
            <Text style={{ fontSize: 11.5, fontWeight: "600", color: colors.muted }}>
              {L("Assistant", "助手")}
            </Text>
            <If when={props.row.status !== "completed"}>
              <Badge
                size="sm"
                variant={runStatusBadgeVariant(props.row.status)}
                label={runStatusLabel(props.row.status)}
              />
            </If>
          </View>
          <Text style={{ fontFamily: mono, fontSize: 11, color: colors.faint }}>
            {formatLocalClock(props.row.at, true)}
          </Text>
        </View>

        <If when={props.row.status === "queued"}>
          <Text style={{ fontSize: 12.5, color: colors.muted }}>
            {L(
              "Queued behind an active run on this conversation key…",
              "正在同会话键队列中排队，等待上一轮完成…",
            )}
          </Text>
        </If>
        <If when={props.row.status !== "queued"}>
          <>
            <MarkdownView
              markdown={
                props.row.assistantText ||
                (props.row.error
                  ? `> **${L("Error", "错误")}:** ${props.row.error}`
                  : props.row.status === "running"
                    ? L("_Generating reply…_", "_正在生成回复…_")
                    : L("_(no output)_", "_(无输出)_"))
              }
              streaming={props.row.status === "running"}
            />
            <RunCitationChips
              markdown={props.row.assistantText}
              steps={props.runDetail?.steps ?? []}
              testIdPrefix={`wf-chat-citation-${props.index}`}
              resetKey={props.row.runId}
            />
          </>
        </If>

        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            flexWrap: "wrap",
            gap: 6,
            paddingTop: 2,
          }}
        >
          <Button
            size="sm"
            variant="ghost"
            icon="check"
            checked={props.savedTest}
            loading={props.savingTest}
            disabled={!isTerminalRunStatus(props.row.status)}
            label={L("Save as test case", "保存为测试用例")}
            testID={`wf-chat-save-test-${props.index}`}
            onPress={() => props.onSaveAsTest(props.row.runId)}
          />
          <Button
            size="sm"
            variant="outline"
            icon={props.savedEval ? "check" : "layers"}
            checked={props.savedEval}
            loading={props.savingEval}
            disabled={!isTerminalRunStatus(props.row.status)}
            label={L("Add to Eval Suite", "加入评测集")}
            testID={`wf-chat-add-eval-${props.index}`}
            onPress={() => props.onAddToEval(props.row.runId)}
          />
          <If when={props.savedEval}>
            <Button
              size="sm"
              variant="ghost"
              icon="scale"
              label={L("Open Evals", "查看评测")}
              testID={`wf-chat-open-evals-${props.index}`}
              onPress={() => props.onOpenEvals()}
            />
          </If>
          <Button
            size="sm"
            variant="ghost"
            icon="activity"
            label={L("Trace", "详情")}
            testID={`wf-chat-open-run-${props.index}`}
            onPress={() => props.onOpenRun(props.row.runId)}
          />
        </View>
      </View>
    </View>
  );
}
