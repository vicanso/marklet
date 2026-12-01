import { signal, Text, View } from "nsh";
import { L } from "../lib/i18n";
import { decideApproval } from "../store/appStore";
import type { ApprovalRequestRecord } from "../store/types";
import {
  alpha,
  Appear,
  Badge,
  Button,
  cardEdge,
  CodeBlock,
  colors,
  corner,
  Icon,
  Input,
  pushToast,
} from "../ui";

export interface ApprovalCardProps {
  approval: ApprovalRequestRecord;
}

export function ApprovalCard(props: ApprovalCardProps) {
  const reason = signal("");
  const busy = signal(false);

  const handleDecision = async (approved: boolean) => {
    if (busy()) return;
    busy.set(true);
    try {
      await decideApproval(props.approval.approval_id, approved, reason().trim() || undefined);
    } catch (err) {
      pushToast({
        title: L("Failed to submit approval decision", "提交审批决定失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      busy.set(false);
    }
  };

  const argsJson = () => {
    try {
      return JSON.stringify(props.approval.arguments, null, 2);
    } catch {
      return String(props.approval.arguments);
    }
  };

  const isPending = () => props.approval.status === "pending";

  const statusBadgeVariant = () => {
    switch (props.approval.status) {
      case "pending":
        return "warn" as const;
      case "approved":
        return "neutral" as const;
      default:
        return "danger" as const;
    }
  };

  const statusBadgeLabel = () => {
    switch (props.approval.status) {
      case "pending":
        return L("pending", "待审批");
      case "approved":
        return L("approved", "已批准");
      case "rejected":
        return L("rejected", "已拒绝");
      default:
        return props.approval.status;
    }
  };

  return (
    <Appear>
      <View
        testID={`approval-card-${props.approval.approval_id}`}
        style={{
          borderRadius: corner.field + 2,
          borderCurve: "continuous",
          borderWidth: 1,
          borderColor: isPending() ? alpha(colors.warn, 0.35) : cardEdge(),
          backgroundColor: colors.background,
          padding: 16,
          gap: 12,
        }}
      >
        <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
          <Icon name="shield" size={16} tint={isPending() ? colors.warn : colors.muted} />
          <Text style={{ flex: 1, fontSize: 14, fontWeight: "600", color: colors.text }}>
            {isPending() ? L("Human Approval Required", "需要人工审批") : L("Tool approval", "工具审批")}
          </Text>
          <Badge label={statusBadgeLabel()} variant={statusBadgeVariant()} />
        </View>

        <View style={{ flexDirection: "row", alignItems: "center", flexWrap: "wrap", gap: 8 }}>
          <Badge label={props.approval.tool_name} variant="neutral" />
          <Text style={{ fontSize: 13, color: colors.muted }}>
            {`${props.approval.workflow_name} · ${L(`step ${props.approval.step_id}`, `步骤 ${props.approval.step_id}`)}`}
          </Text>
        </View>

        <CodeBlock text={argsJson()} />

        <If
          when={isPending()}
          else={
            <Text style={{ fontSize: 13, color: colors.muted }}>
              {L(
                `Decided by ${props.approval.decided_by ?? "system"}${
                  props.approval.reason ? ` — ${props.approval.reason}` : ""
                }`,
                `由 ${props.approval.decided_by ?? "system"} 处理${
                  props.approval.reason ? ` — ${props.approval.reason}` : ""
                }`,
              )}
            </Text>
          }
        >
          <View style={{ gap: 10 }}>
            <Input
              value={reason()}
              placeholder={L("Optional note or rejection reason…", "可选备注或拒绝原因…")}
              onChange={(val) => reason.set(val)}
            />
            <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "flex-end", gap: 8 }}>
              <Button
                variant="outline"
                tone="danger"
                size="sm"
                label={L("Reject", "拒绝")}
                loading={busy()}
                testID="reject-btn"
                onPress={() => void handleDecision(false)}
              />
              <Button
                variant="primary"
                size="sm"
                icon="check"
                label={L("Approve", "批准")}
                loading={busy()}
                testID="approve-btn"
                onPress={() => void handleDecision(true)}
              />
            </View>
          </View>
        </If>
      </View>
    </Appear>
  );
}
