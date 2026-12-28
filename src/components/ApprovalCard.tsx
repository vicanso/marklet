import { cleanup, effect, type JSX, signal, Text, View } from "nsh";
import { L } from "../lib/i18n";
import { formatJsonPretty, hasEditedArgsDiff } from "../lib/statusFormat";
import { formatDeadlineCountdown } from "../lib/time";
import { useWorkbenchStore } from "../store/workbenchStore";
import type { ApprovalRequestRecord } from "../store/types";
import {
  alpha,
  Appear,
  Badge,
  Button,
  cardEdge,
  CodeBlock,
  Collapsible,
  colors,
  corner,
  DisclosureButton,
  Icon,
  Input,
  JsonDiffBlock,
  pushToast,
  Textarea,
} from "../ui";
import {
  CandidatePromoteReviewBlock,
  EscalationReviewBlock,
} from "./CandidateReviewSection";
import {
  buildPayloadFromSchemaValues,
  inferFieldsFromJsonSchema,
  initSchemaFormValues,
  SchemaInputForm,
} from "./SchemaInputForm";

export interface ApprovalCardProps {
  approval: ApprovalRequestRecord;
  /** Embedded inside an Overview Needs me Accordion panel (no outer card frame or entrance motion). */
  embedded?: boolean;
  /** Optional secondary action rendered alongside Reject / Approve (e.g. "Open run"). */
  secondaryAction?: JSX.Element;
  /** Optional callback fired after a decision succeeds. */
  onResolved?: (result: { approved: boolean; toolName: string }) => void;
}

export function ApprovalCard(props: ApprovalCardProps) {
  const store = useWorkbenchStore();
  const reason = signal("");
  const busy = signal(false);
  const editingArgs = signal(false);
  const rawPayloadOpen = signal(false);
  const editRawJson = signal("{}");
  const editError = signal<string | null>(null);
  const nowMs = signal(Date.now());

  const isEscalationGate = () => props.approval.tool_name === "candidate.approve_escalation";
  const isPromoteGate = () => props.approval.tool_name === "candidate.promote";
  const isCandidateGate = () => isEscalationGate() || isPromoteGate();

  const tick = setInterval(() => {
    nowMs.set(Date.now());
  }, 60_000);
  cleanup(() => clearInterval(tick));

  const schemaFields = () => {
    const tool = store.catalog.tools().find((t) => t.name === props.approval.tool_name);
    return inferFieldsFromJsonSchema(tool?.parameters);
  };

  const initialOverride = (): Record<string, unknown> => {
    const a = props.approval.edited_args ?? props.approval.arguments;
    return a && typeof a === "object" && !Array.isArray(a)
      ? (a as Record<string, unknown>)
      : {};
  };

  const editFormValues = signal<Record<string, string>>(
    initSchemaFormValues(schemaFields(), initialOverride()),
  );

  const resetEditDrafts = () => {
    editFormValues.set(initSchemaFormValues(schemaFields(), initialOverride()));
    try {
      editRawJson.set(JSON.stringify(initialOverride(), null, 2));
    } catch {
      editRawJson.set("{}");
    }
    editError.set(null);
  };

  let lastAprId = props.approval.approval_id;
  effect(() => {
    const aid = props.approval.approval_id;
    if (aid === lastAprId) return;
    lastAprId = aid;
    editingArgs.set(false);
    rawPayloadOpen.set(false);
    resetEditDrafts();
  });

  const handleDecision = async (approved: boolean) => {
    if (busy()) return;
    editError.set(null);
    let editedArgsPayload: Record<string, unknown> | undefined;
    if (approved && editingArgs()) {
      const fields = schemaFields();
      if (fields.length > 0) {
        editedArgsPayload = buildPayloadFromSchemaValues(fields, editFormValues());
      } else {
        try {
          const parsed = JSON.parse(editRawJson());
          if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
            editError.set(L("Edited arguments must be a JSON object", "编辑后的参数必须是 JSON 对象"));
            return;
          }
          editedArgsPayload = parsed as Record<string, unknown>;
        } catch (err) {
          editError.set(err instanceof Error ? err.message : String(err));
          return;
        }
      }
    }

    busy.set(true);
    try {
      await store.runs.decideApproval(
        props.approval.approval_id,
        approved,
        reason().trim() || undefined,
        editedArgsPayload,
        props.approval.tool_name,
      );
      props.onResolved?.({ approved, toolName: props.approval.tool_name });
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      if (editingArgs()) editError.set(msg);
      pushToast({
        title: L("Failed to submit approval decision", "提交审批决定失败"),
        description: msg,
        tone: "danger",
      });
    } finally {
      busy.set(false);
    }
  };

  const argsJson = () => formatJsonPretty(props.approval.arguments);

  const liveDraftJson = (): string | null => {
    const fields = schemaFields();
    if (fields.length > 0) {
      return formatJsonPretty(buildPayloadFromSchemaValues(fields, editFormValues()));
    }
    try {
      const parsed = JSON.parse(editRawJson());
      if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return null;
      return formatJsonPretty(parsed);
    } catch {
      return null;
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
        return L("Pending", "待审批");
      case "approved":
        return L("Approved", "已批准");
      case "rejected":
        return L("Rejected", "已拒绝");
      case "expired":
        return L("Expired", "已过期");
      default:
        return props.approval.status;
    }
  };

  const deadline = () =>
    isPending() ? formatDeadlineCountdown(props.approval.expires_at, nowMs()) : null;

  const headerTitle = () => {
    if (isEscalationGate()) {
      return isPending()
        ? L("Capability Escalation Approval", "权限升级审批")
        : L("Capability escalation", "权限升级记录");
    }
    if (isPromoteGate()) {
      return isPending()
        ? L("Candidate Promotion Approval", "候选变更切换审批")
        : L("Candidate promotion", "候选变更切换");
    }
    return isPending() ? L("Human Approval Required", "需要人工审批") : L("Tool approval", "工具审批");
  };

  const content = (
    <View
      testID={`approval-card-${props.approval.approval_id}`}
      style={
        props.embedded
          ? { gap: 12 }
          : {
              borderRadius: corner.field + 2,
              borderCurve: "continuous",
              borderWidth: 1,
              borderColor: isPending() ? alpha(colors.warn, 0.35) : cardEdge(),
              backgroundColor: colors.background,
              padding: 16,
              gap: 12,
            }
      }
    >
      <If when={!props.embedded}>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
          <Icon name="shield" size={16} tint={isPending() ? colors.warn : colors.muted} />
          <Text style={{ flex: 1, fontSize: 14, fontWeight: "600", color: colors.text }}>
            {headerTitle()}
          </Text>
          <Badge label={statusBadgeLabel()} variant={statusBadgeVariant()} />
        </View>
      </If>

      <View style={{ flexDirection: "row", alignItems: "center", flexWrap: "wrap", gap: 8 }}>
        <Badge label={props.approval.tool_name} variant="neutral" />
        <Text style={{ fontSize: 13, color: colors.muted }}>
          {`${props.approval.workflow_name} · ${L(`step ${props.approval.step_id}`, `步骤 ${props.approval.step_id}`)}`}
        </Text>
        <If when={Boolean(deadline())}>
          <Text
            testID="approval-deadline"
            style={{
              fontSize: 12.5,
              color: deadline()?.isFinalHour ? colors.danger : colors.muted,
              fontWeight: deadline()?.isFinalHour ? "500" : "400",
              fontVariant: ["tabular-nums"],
            }}
          >
            {deadline()!.text}
          </Text>
        </If>
      </View>

      <If when={isPending() && Boolean(props.approval.definition_changed)}>
        <View
          testID="approval-definition-changed-notice"
          style={{ flexDirection: "row", alignItems: "center", gap: 6 }}
        >
          <Icon name="info" size={13} tint={colors.warn} />
          <Text style={{ flex: 1, fontSize: 12.5, color: colors.warn }}>
            {L(
              "This workflow changed after it paused; later steps will run the current version.",
              "暂停后工作流已被修改，后续步骤将按当前版本执行。",
            )}
          </Text>
        </View>
      </If>

      <If
        when={isCandidateGate()}
        else={
          <If
            when={isPending() && editingArgs()}
            else={
              <If
                when={!isPending() && hasEditedArgsDiff(props.approval.arguments, props.approval.edited_args)}
                else={<CodeBlock text={argsJson()} />}
              >
                <JsonDiffBlock
                  testID="approval-edited-diff"
                  oldValue={argsJson()}
                  newValue={formatJsonPretty(props.approval.edited_args)}
                  language="json"
                />
              </If>
            }
          >
            <View style={{ gap: 8 }}>
              <If
                when={schemaFields().length > 0}
                else={
                  <Textarea
                    testID="approval-edit-args-json"
                    monospace
                    minHeight={96}
                    value={editRawJson()}
                    onChange={(val) => {
                      editRawJson.set(val);
                      editError.set(null);
                    }}
                  />
                }
              >
                <SchemaInputForm
                  fields={schemaFields()}
                  values={editFormValues()}
                  onChange={(next) => editFormValues.set(next)}
                  testIdPrefix={`approval-arg-${props.approval.approval_id}`}
                  resetKey={props.approval.approval_id}
                />
              </If>
              <If when={Boolean(liveDraftJson() && liveDraftJson() !== argsJson())}>
                <JsonDiffBlock
                  testID="approval-edit-preview-diff"
                  oldValue={argsJson()}
                  newValue={liveDraftJson()!}
                  maxHeight={150}
                />
              </If>
              <If when={Boolean(editError())}>
                <Text style={{ fontSize: 12.5, color: colors.danger }}>{editError()!}</Text>
              </If>
            </View>
          </If>
        }
      >
        <View style={{ gap: 8 }}>
          <If when={isEscalationGate()}>
            <EscalationReviewBlock args={props.approval.arguments} />
          </If>
          <If when={isPromoteGate()}>
            <CandidatePromoteReviewBlock args={props.approval.arguments} />
          </If>
          <DisclosureButton
            expanded={rawPayloadOpen()}
            testID="approval-raw-args-toggle"
            accessibilityLabel={L("Toggle raw JSON arguments", "展开或收起原始 JSON 参数")}
            onPress={() => rawPayloadOpen.update((v) => !v)}
            style={{
              alignSelf: "flex-start",
              flexDirection: "row",
              alignItems: "center",
              gap: 4,
              paddingVertical: 2,
            }}
          >
            <>
              <Icon name={rawPayloadOpen() ? "chevron-down" : "chevron"} size={12} tint={colors.faint} />
              <Text style={{ fontSize: 12, color: colors.faint }}>
                {rawPayloadOpen() ? L("Hide raw JSON", "收起原始 JSON") : L("Raw JSON", "查看原始 JSON")}
              </Text>
            </>
          </DisclosureButton>
          <Collapsible
            open={rawPayloadOpen()}
            content={<CodeBlock text={argsJson()} />}
          />
        </View>
      </If>

      <If
        when={isPending()}
        else={
          <If
            when={props.approval.status === "expired"}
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
            <Text testID="approval-expired-explanation" style={{ fontSize: 13, color: colors.muted }}>
              {L(
                "No one responded before the deadline and the run ended.",
                "超时未响应，本次运行已结束。",
              )}
            </Text>
          </If>
        }
      >
        <View style={{ gap: 10 }}>
          <Input
            value={reason()}
            placeholder={L("Optional note or rejection reason…", "可选备注或拒绝原因…")}
            onChange={(val) => reason.set(val)}
          />
          <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", flexWrap: "wrap", gap: 8 }}>
            <If when={!isCandidateGate()} else={<View />}>
              <Button
                variant="ghost"
                size="sm"
                icon="edit"
                label={editingArgs() ? L("Cancel edit", "取消修改") : L("Edit arguments", "编辑参数")}
                testID="approval-edit-args-toggle"
                onPress={() => {
                  const next = !editingArgs();
                  if (next) resetEditDrafts();
                  editingArgs.set(next);
                }}
              />
            </If>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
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
              {props.secondaryAction}
            </View>
          </View>
        </View>
      </If>
    </View>
  );

  return props.embedded ? content : <Appear>{content}</Appear>;
}
