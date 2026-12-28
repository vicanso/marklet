import { cleanup, effect, type JSX, signal, Text, View } from "nsh";
import { L } from "../lib/i18n";
import { formatDeadlineCountdown } from "../lib/time";
import { useWorkbenchStore } from "../store/workbenchStore";
import type { HumanInputRequestRecord } from "../store/types";
import {
  alpha,
  Appear,
  Badge,
  Button,
  cardEdge,
  colors,
  corner,
  Icon,
  MarkdownView,
  pushToast,
} from "../ui";
import {
  buildPayloadFromSchemaValues,
  inferFieldsFromJsonSchema,
  initSchemaFormValues,
  SchemaInputForm,
} from "./SchemaInputForm";

export interface HumanInputCardProps {
  request: HumanInputRequestRecord;
  /** Embedded inside an Overview Needs me Accordion panel (no outer card frame or entrance motion). */
  embedded?: boolean;
  /** Optional secondary action rendered alongside Submit (e.g. "Open run"). */
  secondaryAction?: JSX.Element;
  /** Optional callback fired after submission succeeds. */
  onResolved?: (result: { stepId: string }) => void;
}

export function HumanInputCard(props: HumanInputCardProps) {
  const store = useWorkbenchStore();
  const fields = () => inferFieldsFromJsonSchema(props.request.form_schema);
  const formValues = signal<Record<string, string>>(initSchemaFormValues(fields()));
  const rawJson = signal("{}");
  const busy = signal(false);
  const errorText = signal<string | null>(null);
  const nowMs = signal(Date.now());

  const tick = setInterval(() => {
    nowMs.set(Date.now());
  }, 60_000);
  cleanup(() => clearInterval(tick));

  let lastReqId = props.request.request_id;
  effect(() => {
    const rid = props.request.request_id;
    if (rid === lastReqId) return;
    lastReqId = rid;
    formValues.set(initSchemaFormValues(fields()));
    rawJson.set("{}");
    errorText.set(null);
  });

  const handleSubmit = async () => {
    if (busy()) return;
    errorText.set(null);
    let payload: Record<string, unknown>;
    if (fields().length > 0) {
      payload = buildPayloadFromSchemaValues(fields(), formValues());
    } else {
      try {
        const parsed = JSON.parse(rawJson());
        if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
          errorText.set(L("Input must be a JSON object", "输入必须是 JSON 对象"));
          return;
        }
        payload = parsed as Record<string, unknown>;
      } catch (err) {
        errorText.set(err instanceof Error ? err.message : String(err));
        return;
      }
    }

    busy.set(true);
    try {
      await store.runs.submitHumanInput(props.request.request_id, payload, props.request.step_id);
      props.onResolved?.({ stepId: props.request.step_id });
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      errorText.set(msg);
      pushToast({
        title: L("Failed to submit input", "提交输入失败"),
        description: msg,
        tone: "danger",
      });
    } finally {
      busy.set(false);
    }
  };

  const deadline = () => formatDeadlineCountdown(props.request.expires_at, nowMs());

  const content = (
    <View
      testID={`human-input-card-${props.request.request_id}`}
      style={
        props.embedded
          ? { gap: 12 }
          : {
              borderRadius: corner.field + 2,
              borderCurve: "continuous",
              borderWidth: 1,
              borderColor: alpha(colors.warn, 0.35),
              backgroundColor: colors.background,
              padding: 16,
              gap: 12,
            }
      }
    >
      <If when={!props.embedded}>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
          <Icon name="edit" size={16} tint={colors.warn} />
          <Text style={{ flex: 1, fontSize: 14, fontWeight: "600", color: colors.text }}>
            {L("Human Input Required", "需要人工输入")}
          </Text>
          <Badge label={L("Waiting input", "等待输入")} variant="warn" />
        </View>
      </If>

      <View style={{ flexDirection: "row", alignItems: "center", flexWrap: "wrap", gap: 8 }}>
        <Badge label={props.request.step_id} variant="neutral" />
        <Text style={{ fontSize: 13, color: colors.muted }}>
          {`${props.request.workflow_name} · ${L("input step", "人工输入步骤")}`}
        </Text>
        <If when={Boolean(deadline())}>
          <Text
            testID="human-input-deadline"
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

      <If when={Boolean(props.request.definition_changed)}>
        <View
          testID="human-input-definition-changed-notice"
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

      <If when={Boolean(props.request.prompt && props.request.prompt.trim())}>
        <MarkdownView markdown={props.request.prompt!} />
      </If>

      <SchemaInputForm
        fields={fields()}
        values={formValues()}
        onChange={(next) => formValues.set(next)}
        testIdPrefix={`human-input-${props.request.request_id}`}
        rawJsonFallback={rawJson()}
        onRawJsonFallbackChange={(next) => rawJson.set(next)}
        resetKey={props.request.request_id}
      />

      <If when={Boolean(errorText())}>
        <Text style={{ fontSize: 12.5, color: colors.danger }}>{errorText()!}</Text>
      </If>

      <View style={{ flexDirection: "row", justifyContent: "flex-end", alignItems: "center", gap: 8 }}>
        <Button
          variant="primary"
          size="sm"
          icon="check"
          label={L("Submit", "提交")}
          loading={busy()}
          testID="human-input-submit-btn"
          onPress={() => void handleSubmit()}
        />
        {props.secondaryAction}
      </View>
    </View>
  );

  return props.embedded ? content : <Appear>{content}</Appear>;
}
