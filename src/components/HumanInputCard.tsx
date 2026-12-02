import { effect, signal, Text, View } from "nsh";
import { L } from "../lib/i18n";
import { submitHumanInput } from "../store/appStore";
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
}

export function HumanInputCard(props: HumanInputCardProps) {
  const fields = () => inferFieldsFromJsonSchema(props.request.form_schema);
  const formValues = signal<Record<string, string>>(initSchemaFormValues(fields()));
  const rawJson = signal("{}");
  const busy = signal(false);
  const errorText = signal<string | null>(null);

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
      await submitHumanInput(props.request.request_id, payload);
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

  return (
    <Appear>
      <View
        testID={`human-input-card-${props.request.request_id}`}
        style={{
          borderRadius: corner.field + 2,
          borderCurve: "continuous",
          borderWidth: 1,
          borderColor: alpha(colors.warn, 0.35),
          backgroundColor: colors.background,
          padding: 16,
          gap: 12,
        }}
      >
        <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
          <Icon name="edit" size={16} tint={colors.warn} />
          <Text style={{ flex: 1, fontSize: 14, fontWeight: "600", color: colors.text }}>
            {L("Human Input Required", "需要人工输入")}
          </Text>
          <Badge label={L("waiting input", "等待输入")} variant="warn" />
        </View>

        <View style={{ flexDirection: "row", alignItems: "center", flexWrap: "wrap", gap: 8 }}>
          <Badge label={props.request.step_id} variant="neutral" />
          <Text style={{ fontSize: 13, color: colors.muted }}>
            {`${props.request.workflow_name} · ${L("input step", "人工输入步骤")}`}
          </Text>
        </View>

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

        <View
          testID="hitl-restart-notice"
          style={{
            flexDirection: "row",
            alignItems: "center",
            gap: 6,
            paddingHorizontal: 10,
            paddingVertical: 7,
            borderRadius: corner.control,
            borderCurve: "continuous",
            borderWidth: 1,
            borderColor: cardEdge(),
            backgroundColor: alpha(colors.warn, 0.06),
          }}
        >
          <Icon name="info" size={13} tint={colors.warn} />
          <Text style={{ flex: 1, fontSize: 12, color: colors.muted }}>
            {L(
              "Restarting the engine aborts runs waiting for input/approval",
              "重启引擎会中止正在等待输入或审批的运行",
            )}
          </Text>
        </View>

        <View style={{ flexDirection: "row", justifyContent: "flex-end" }}>
          <Button
            variant="primary"
            size="sm"
            icon="check"
            label={L("Submit", "提交")}
            loading={busy()}
            testID="human-input-submit-btn"
            onPress={() => void handleSubmit()}
          />
        </View>
      </View>
    </Appear>
  );
}
