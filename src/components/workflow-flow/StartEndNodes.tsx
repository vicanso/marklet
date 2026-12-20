import { reduceMotion, Text, View } from "nsh";
import { L } from "../../lib/i18n";
import {
  localizeOriginKind,
  runStatusBadgeVariant,
  runStatusIndicator,
  runStatusLabel,
} from "../../lib/statusFormat";
import { formatDuration } from "../../lib/time";
import { formatScheduleBadgeLabel } from "../../lib/workflowI18n";
import {
  type EditableWorkflowDoc,
  inputSchemaToRows,
  scanInputVariables,
} from "../../lib/workflowSerializer";
import type { RunDetail } from "../../store/types";
import {
  alpha,
  Badge,
  Button,
  cardEdge,
  CodeEditor,
  colors,
  corner,
  duration,
  fill,
  focusRing,
  Icon,
  Indicator,
  mono,
  press,
  spring,
  springTiming,
  tints,
} from "../../ui";

export interface StartNodeProps {
  doc: EditableWorkflowDoc;
  selected: boolean;
  readOnly?: boolean;
  compact?: boolean;
  liveRunDetail?: RunDetail | null;
  onSelect?: () => void;
}

/**
 * Flow Start node (`"开始"`): summarizes declared/detected `input_schema` fields,
 * Auto-run (Schedule + Triggers), and `allowed_actors`.
 */
export function StartNode(props: StartNodeProps) {
  const inputRows = () => inputSchemaToRows(props.doc.input_schema);
  const inferredInputs = () => scanInputVariables(props.doc);
  const triggers = () => props.doc.triggers ?? [];
  const webhookCount = () => triggers().filter((t) => t.type === "webhook").length;
  const watchCount = () => triggers().filter((t) => t.type === "file_watch").length;
  const actors = () => (props.doc.allowed_actors ?? []).map((a) => a.trim()).filter(Boolean);

  const inputSummary = () => {
    const rows = inputRows();
    if (rows.length > 0) {
      const shown = rows
        .slice(0, 3)
        .map((r) => `${r.name}${r.required ? "*" : ""}`)
        .join(", ");
      const extra = rows.length > 3 ? ` +${rows.length - 3}` : "";
      return `${L("Inputs", "输入")}: ${shown}${extra}`;
    }
    const scanned = inferredInputs();
    if (scanned.length > 0) {
      const shown = scanned.slice(0, 3).join(", ");
      const extra = scanned.length > 3 ? ` +${scanned.length - 3}` : "";
      return `${L("Detected inputs", "检测到入参")}: ${shown}${extra}`;
    }
    return L("No declared input fields", "未声明输入字段");
  };

  const actorsSummary = () => {
    const list = actors();
    if (list.length === 0) return null;
    const shown = list.slice(0, 3).join(", ");
    const extra = list.length > 3 ? ` +${list.length - 3}` : "";
    return `${L("Actors", "允许主体")}: ${shown}${extra}`;
  };

  const selectable = () => !props.readOnly;

  return (
    <View
      testID="wf-node-start"
      role={selectable() ? "button" : undefined}
      accessibilityLabel={L("Start node", "开始节点")}
      accessibilityState={selectable() ? { selected: props.selected } : undefined}
      onPress={selectable() ? () => props.onSelect?.() : undefined}
      hoverStyle={
        selectable() && !props.selected
          ? { backgroundColor: alpha(colors.text, fill.ghostHover / 2), borderColor: alpha(colors.text, 0.2) }
          : undefined
      }
      activeStyle={
        selectable()
          ? reduceMotion()
            ? {
                backgroundColor: props.selected
                  ? tints.info
                  : alpha(colors.text, fill.ghostPress / 2),
              }
            : {
                backgroundColor: props.selected
                  ? tints.info
                  : alpha(colors.text, fill.ghostPress / 2),
                transform: [{ scale: press.row }],
              }
          : undefined
      }
      focusStyle={selectable() ? focusRing() : undefined}
      style={{
        flex: 1,
        minWidth: 0,
        paddingHorizontal: props.compact ? 10 : 12,
        paddingVertical: props.compact ? 8 : 10,
        borderRadius: corner.field,
        borderCurve: "continuous",
        borderWidth: 1,
        borderColor: props.selected ? alpha(colors.info, 0.55) : cardEdge(),
        backgroundColor: props.selected ? tints.info : colors.surface,
        gap: 6,
        transitionProperty: reduceMotion()
          ? "background-color, border-color"
          : "background-color, border-color, transform",
        transitionDuration: duration.press,
        transitionTimingFunction: reduceMotion()
          ? "ease-out"
          : springTiming(spring.press),
      }}
    >
      <View style={{ flexDirection: "row", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
        <View
          style={{
            width: 22,
            height: 22,
            borderRadius: corner.icon,
            borderCurve: "continuous",
            backgroundColor: tints.up,
            alignItems: "center",
            justifyContent: "center",
          }}
        >
          <Icon name="play" size={12} tint={colors.up} />
        </View>
        <Text style={{ fontSize: 13.5, fontWeight: "600", color: colors.text }}>
          {L("Start", "开始")}
        </Text>

        <If when={Boolean(props.doc.schedule?.enabled)}>
          <Badge
            size="sm"
            variant="info"
            label={`${L("Schedule", "定时")} · ${formatScheduleBadgeLabel(props.doc.schedule!)}`}
          />
        </If>
        <If when={Boolean(props.doc.schedule && !props.doc.schedule.enabled)}>
          <Badge size="sm" variant="neutral" label={L("Schedule paused", "定时已暂停")} />
        </If>
        <If when={webhookCount() > 0}>
          <Badge
            size="sm"
            variant="info"
            label={webhookCount() > 1 ? `Webhook ×${webhookCount()}` : "Webhook"}
          />
        </If>
        <If when={watchCount() > 0}>
          <Badge
            size="sm"
            variant="info"
            label={
              watchCount() > 1
                ? L(`File watch ×${watchCount()}`, `文件监听 ×${watchCount()}`)
                : L("File watch", "文件监听")
            }
          />
        </If>
        <If when={!props.doc.schedule && triggers().length === 0}>
          <Badge size="sm" variant="neutral" label={L("Manual", "手动运行")} />
        </If>

        <View style={{ flex: 1 }} />

        <If when={Boolean(props.liveRunDetail)}>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
            <Badge
              size="sm"
              variant="neutral"
              label={localizeOriginKind(
                props.liveRunDetail!.run.source,
                props.liveRunDetail!.run.origin,
              )}
            />
            <Indicator status={runStatusIndicator(props.liveRunDetail!.run.status)} />
          </View>
        </If>
      </View>

      <View style={{ flexDirection: "row", alignItems: "center", gap: 10, flexWrap: "wrap" }}>
        <Text style={{ fontSize: 12, color: colors.muted, numberOfLines: 1 }}>
          {inputSummary()}
        </Text>
        <If when={Boolean(actorsSummary())}>
          <Text style={{ fontSize: 12, color: colors.faint, numberOfLines: 1 }}>
            {actorsSummary()!}
          </Text>
        </If>
      </View>
    </View>
  );
}

export interface OutputNodeProps {
  doc: EditableWorkflowDoc;
  selected: boolean;
  readOnly?: boolean;
  compact?: boolean;
  liveRunDetail?: RunDetail | null;
  onSelect?: () => void;
}

function summarizeOutputSchemaFields(
  schema: Record<string, unknown> | null | undefined,
): Array<{ name: string; required: boolean; type?: string }> {
  if (!schema || typeof schema !== "object" || Array.isArray(schema)) return [];
  const props = schema.properties;
  if (!props || typeof props !== "object" || Array.isArray(props)) return [];
  const requiredSet = new Set(
    Array.isArray(schema.required)
      ? schema.required.filter((x): x is string => typeof x === "string")
      : [],
  );
  return Object.entries(props as Record<string, { type?: unknown }>).map(([name, def]) => ({
    name,
    required: requiredSet.has(name),
    type: typeof def?.type === "string" ? def.type : undefined,
  }));
}

/**
 * Flow Output node (`"输出"`): summarizes declared `output_schema` fields and
 * live run completion metrics when `liveRunDetail` is present.
 */
export function OutputNode(props: OutputNodeProps) {
  const fields = () => summarizeOutputSchemaFields(props.doc.output_schema);
  const selectable = () => !props.readOnly;

  const contractSummary = () => {
    const list = fields();
    if (list.length === 0) {
      return L(
        "Free-form text or final step result",
        "自由文本或最后执行步骤的结果",
      );
    }
    const shown = list
      .slice(0, 4)
      .map((f) => `${f.name}${f.required ? "*" : ""}${f.type ? ` (${f.type})` : ""}`)
      .join(", ");
    const extra = list.length > 4 ? ` +${list.length - 4}` : "";
    return `${shown}${extra}`;
  };

  return (
    <View
      testID="wf-node-output"
      role={selectable() ? "button" : undefined}
      accessibilityLabel={L("Output node", "输出节点")}
      accessibilityState={selectable() ? { selected: props.selected } : undefined}
      onPress={selectable() ? () => props.onSelect?.() : undefined}
      hoverStyle={
        selectable() && !props.selected
          ? { backgroundColor: alpha(colors.text, fill.ghostHover / 2), borderColor: alpha(colors.text, 0.2) }
          : undefined
      }
      activeStyle={
        selectable()
          ? reduceMotion()
            ? {
                backgroundColor: props.selected
                  ? tints.info
                  : alpha(colors.text, fill.ghostPress / 2),
              }
            : {
                backgroundColor: props.selected
                  ? tints.info
                  : alpha(colors.text, fill.ghostPress / 2),
                transform: [{ scale: press.row }],
              }
          : undefined
      }
      focusStyle={selectable() ? focusRing() : undefined}
      style={{
        flex: 1,
        minWidth: 0,
        paddingHorizontal: props.compact ? 10 : 12,
        paddingVertical: props.compact ? 8 : 10,
        borderRadius: corner.field,
        borderCurve: "continuous",
        borderWidth: 1,
        borderColor: props.selected ? alpha(colors.info, 0.55) : cardEdge(),
        backgroundColor: props.selected ? tints.info : colors.surface,
        gap: 6,
        transitionProperty: reduceMotion()
          ? "background-color, border-color"
          : "background-color, border-color, transform",
        transitionDuration: duration.press,
        transitionTimingFunction: reduceMotion()
          ? "ease-out"
          : springTiming(spring.press),
      }}
    >
      <View style={{ flexDirection: "row", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
        <View
          style={{
            width: 22,
            height: 22,
            borderRadius: corner.icon,
            borderCurve: "continuous",
            backgroundColor: tints.accent,
            alignItems: "center",
            justifyContent: "center",
          }}
        >
          <Icon name="target" size={12} tint={colors.accent} />
        </View>
        <Text style={{ fontSize: 13.5, fontWeight: "600", color: colors.text }}>
          {L("Output", "输出")}
        </Text>

        <If
          when={fields().length > 0}
          else={<Badge size="sm" variant="neutral" label={L("Free-form", "自由文本")} />}
        >
          <Badge
            size="sm"
            variant="info"
            label={L(`${fields().length} fields`, `${fields().length} 个输出字段`)}
          />
        </If>

        <View style={{ flex: 1 }} />

        <If when={Boolean(props.liveRunDetail)}>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
            <Badge
              size="sm"
              variant={runStatusBadgeVariant(props.liveRunDetail!.run.status)}
              label={runStatusLabel(props.liveRunDetail!.run.status)}
            />
            <If when={props.liveRunDetail!.run.latency_ms > 0}>
              <Text
                style={{
                  fontFamily: mono,
                  fontSize: 11.5,
                  color: colors.faint,
                  fontVariant: ["tabular-nums"],
                }}
              >
                {formatDuration(props.liveRunDetail!.run.latency_ms)}
              </Text>
            </If>
          </View>
        </If>
      </View>

      <Text style={{ fontSize: 12, color: colors.muted, numberOfLines: 1 }}>
        {contractSummary()}
      </Text>
    </View>
  );
}

export interface SinglePromptCardProps {
  doc: EditableWorkflowDoc;
  onChangePrompt?: (markdown: string) => void;
  onConvertToMultiStep?: () => void;
}

/**
 * Editable Markdown prompt card for single-prompt workflows (`doc.is_single_prompt`)
 * with one-click conversion into a multi-step workflow.
 */
export function SinglePromptCard(props: SinglePromptCardProps) {
  return (
    <View
      testID="wf-single-prompt-card"
      style={{
        flex: 1,
        minWidth: 0,
        borderRadius: corner.field,
        borderCurve: "continuous",
        borderWidth: 1,
        borderColor: cardEdge(),
        backgroundColor: colors.surface,
        overflow: "hidden",
      }}
    >
      <View
        style={{
          flexDirection: "row",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 8,
          paddingHorizontal: 12,
          paddingVertical: 10,
          borderBottomWidth: 1,
          borderBottomColor: cardEdge(),
        }}
      >
        <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
          <Icon name="document" size={15} tint={colors.muted} />
          <Text style={{ fontSize: 13.5, fontWeight: "600", color: colors.text }}>
            {L("Prompt", "提示词正文")}
          </Text>
          <Badge size="sm" variant="info" label={L("Single prompt", "单步模式")} />
        </View>
        <Button
          size="sm"
          variant="outline"
          icon="layers"
          label={L("Convert to multi-step", "转为多步工作流")}
          testID="wf-convert-multistep-btn"
          onPress={() => props.onConvertToMultiStep?.()}
        />
      </View>
      <View style={{ padding: 12 }}>
        <CodeEditor
          testID="wf-single-prompt-editor"
          value={props.doc.prompts.main ?? Object.values(props.doc.prompts)[0] ?? ""}
          language="markdown"
          minHeight={220}
          onChange={(val) => props.onChangePrompt?.(val)}
        />
      </View>
    </View>
  );
}
