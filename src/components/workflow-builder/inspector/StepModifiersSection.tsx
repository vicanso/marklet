import { computed, linkedSignal, Text, View } from "nsh";
import { L } from "../../../lib/i18n";
import {
  type DiagnosticQuickFix,
  type EditableWorkflowDoc,
  type FieldDiagnosticSummary,
  mergeFieldDiagnosticSummaries,
} from "../../../lib/workflowDocument";
import type { StepDefinition } from "../../../store/types";
import {
  Button,
  colors,
  Field,
  IconButton,
  Input,
  NumberField,
  SelectField,
  Switch,
} from "../../../ui";
import { buildNextStepOptions, buildOnLimitOptions } from "../helpers";
import { InlineFieldDiagnosticCallout } from "./InlineFieldDiagnosticCallout";

export interface StepModifiersSectionProps {
  doc: EditableWorkflowDoc;
  step: StepDefinition;
  hydrateVersion: number;
  fieldDiagnostics?: Record<string, FieldDiagnosticSummary>;
  onApplyQuickFix?: (fix: DiagnosticQuickFix) => void;
  onUpdateStep: (updater: (step: StepDefinition) => StepDefinition) => void;
}

export function StepModifiersSection(props: StepModifiersSectionProps) {
  const syncKey = computed(() => `${props.step.id}:${props.hydrateVersion}`);
  const newSetStateKey = linkedSignal(() => {
    void syncKey();
    return "";
  });

  const nextStepOptions = () => buildNextStepOptions(props.doc, props.step.id);
  const onLimitOptions = () => buildOnLimitOptions(props.doc, props.step.id);

  const retryAttempts = (): number | null => {
    if (typeof props.step.retry === "number") return props.step.retry;
    if (props.step.retry && typeof props.step.retry === "object") {
      return typeof props.step.retry.max_attempts === "number"
        ? props.step.retry.max_attempts
        : null;
    }
    return null;
  };

  const retryBackoff = (): string => {
    if (props.step.retry && typeof props.step.retry === "object") {
      return props.step.retry.backoff ?? "1s";
    }
    return typeof props.step.retry === "number" ? "1s" : "";
  };

  const addStateKey = () => {
    const k = newSetStateKey().trim();
    if (!k) return;
    const sid = props.step.id;
    props.onUpdateStep((s) => ({
      ...s,
      set_state: { ...(s.set_state ?? {}), [k]: `{{steps.${sid}.output}}` },
    }));
    newSetStateKey.set("");
  };

  return (
    <View style={{ gap: 14 }}>
      {/* Action Modifiers: Fan-out, item_var, Checkpoint, Concurrency & Parallel group (not valid on `input`) */}
      <If when={props.step.type !== "input"}>
        <View style={{ gap: 14 }}>
          <View style={{ flexDirection: "row", gap: 12, flexWrap: "wrap" }}>
            <View style={{ flex: 1, minWidth: 160 }}>
              <Field label={L("Fan-out array (foreach)", "批量遍历列表 (foreach)")}>
                <Input
                  testID="wf-step-foreach-input"
                  value={props.step.foreach ?? ""}
                  placeholder="{{steps.extract.output.items}}"
                  onChange={(val) =>
                    props.onUpdateStep((s) => ({
                      ...s,
                      foreach: val.trim() ? val : undefined,
                    }))
                  }
                />
              </Field>
              <InlineFieldDiagnosticCallout
                summary={props.fieldDiagnostics?.foreach}
                onApplyQuickFix={props.onApplyQuickFix}
                testIDPrefix="wf-diag-step-foreach"
              />
            </View>
            <View style={{ flex: 1, minWidth: 110 }}>
              <Field label={L("Item variable (item_var)", "迭代变量名")}>
                <Input
                  testID="wf-step-item-var-input"
                  value={props.step.item_var ?? ""}
                  placeholder="item"
                  onChange={(val) =>
                    props.onUpdateStep((s) => ({
                      ...s,
                      item_var: val.trim() && val.trim() !== "item" ? val.trim() : undefined,
                    }))
                  }
                />
              </Field>
            </View>
            <View style={{ flex: 1, minWidth: 160 }}>
              <Field label={L("Checkpoint key (dedup)", "去重键 (checkpoint_key)")}>
                <Input
                  testID="wf-step-checkpoint-input"
                  value={props.step.checkpoint_key ?? ""}
                  placeholder="{{item.dedup_key}}"
                  onChange={(val) =>
                    props.onUpdateStep((s) => ({
                      ...s,
                      checkpoint_key: val.trim() ? val : undefined,
                    }))
                  }
                />
              </Field>
            </View>
          </View>

          <View style={{ flexDirection: "row", gap: 12, flexWrap: "wrap" }}>
            <View style={{ flex: 1, minWidth: 130 }}>
              <Field label={L("Fan-out concurrency (1..16)", "并发数 concurrency (1..16)")}>
                <NumberField
                  allowEmpty
                  testID="wf-step-concurrency-input"
                  value={typeof props.step.concurrency === "number" ? props.step.concurrency : null}
                  min={1}
                  max={16}
                  step={1}
                  width={110}
                  placeholder="1"
                  onChange={(val) =>
                    props.onUpdateStep((s) => ({
                      ...s,
                      concurrency: val !== null && val >= 1 ? Math.round(val) : undefined,
                    }))
                  }
                />
              </Field>
              <InlineFieldDiagnosticCallout
                summary={props.fieldDiagnostics?.concurrency}
                onApplyQuickFix={props.onApplyQuickFix}
                testIDPrefix="wf-diag-step-concurrency"
              />
            </View>
            <View style={{ flex: 1, minWidth: 160 }}>
              <Field label={L("Parallel group (parallel)", "并行组名 (parallel)")}>
                <Input
                  testID="wf-step-parallel-input"
                  value={props.step.parallel ?? ""}
                  placeholder="e.g. gather"
                  onChange={(val) =>
                    props.onUpdateStep((s) => ({
                      ...s,
                      parallel: val.trim() ? val : undefined,
                    }))
                  }
                />
              </Field>
              <InlineFieldDiagnosticCallout
                summary={props.fieldDiagnostics?.parallel}
                onApplyQuickFix={props.onApplyQuickFix}
                testIDPrefix="wf-diag-step-parallel"
              />
            </View>
          </View>
        </View>
      </If>

      {/* Resilience: timeout, retry, on_error */}
      <View style={{ flexDirection: "row", gap: 12, flexWrap: "wrap" }}>
        <View style={{ flex: 1, minWidth: 130 }}>
          <Field
            label={
              props.step.type === "input"
                ? L("Wait timeout (default 24h, max 7d)", "等待超时（默认 24h，最长 7d）")
                : L("Attempt timeout", "单次超时 (timeout)")
            }
          >
            <Input
              testID="wf-step-timeout-input"
              value={props.step.timeout ?? ""}
              placeholder={props.step.type === "input" ? "24h (e.g. 48h, 3d)" : "e.g. 500ms, 15s"}
              onChange={(val) =>
                props.onUpdateStep((s) => ({
                  ...s,
                  timeout: val.trim() ? val : undefined,
                }))
              }
            />
          </Field>
          <InlineFieldDiagnosticCallout
            summary={props.fieldDiagnostics?.timeout}
            onApplyQuickFix={props.onApplyQuickFix}
            testIDPrefix="wf-diag-step-timeout"
          />
        </View>
        <If when={props.step.type !== "input"}>
          <View style={{ flex: 1, minWidth: 110 }}>
            <Field label={L("Retry attempts", "重试总次数 (1..10)")}>
              <NumberField
                allowEmpty
                testID="wf-step-retry-attempts-input"
                value={retryAttempts()}
                min={1}
                max={10}
                step={1}
                width={110}
                placeholder="1 (none)"
                onChange={(n) => {
                  if (n === null) {
                    props.onUpdateStep((s) => ({ ...s, retry: undefined }));
                    return;
                  }
                  const clamped = Math.max(1, Math.min(10, Math.round(n)));
                  const backoff = retryBackoff().trim() || "1s";
                  props.onUpdateStep((s) => ({
                    ...s,
                    retry: backoff === "1s" ? clamped : { max_attempts: clamped, backoff },
                  }));
                }}
              />
            </Field>
          </View>
          <If when={retryAttempts() !== null}>
            <View style={{ flex: 1, minWidth: 110 }}>
              <Field label={L("Retry backoff", "重试退避 (backoff)")}>
                <Input
                  testID="wf-step-retry-backoff-input"
                  value={retryBackoff()}
                  placeholder="1s"
                  onChange={(val) => {
                    const n = retryAttempts();
                    if (n === null || n < 1 || n > 10) return;
                    const backoff = val.trim() || "1s";
                    props.onUpdateStep((s) => ({
                      ...s,
                      retry: backoff === "1s" ? n : { max_attempts: n, backoff },
                    }));
                  }}
                />
              </Field>
            </View>
          </If>
        </If>
        <View style={{ flex: 1, minWidth: 160 }}>
          <Field label={L("On error fallback (on_error)", "异常跳转 (on_error)")}>
            <SelectField
              testID="wf-step-on-error-select"
              value={props.step.on_error ?? "__none__"}
              items={onLimitOptions()}
              searchable={onLimitOptions().length > 5}
              onChange={(val) =>
                props.onUpdateStep((s) => ({
                  ...s,
                  on_error: !val || val === "__none__" ? undefined : val,
                }))
              }
            />
          </Field>
          <InlineFieldDiagnosticCallout
            summary={
              mergeFieldDiagnosticSummaries(
                props.fieldDiagnostics?.on_error,
                props.fieldDiagnostics?.retry,
              ) ?? undefined
            }
            onApplyQuickFix={props.onApplyQuickFix}
            testIDPrefix="wf-diag-step-on-error"
          />
        </View>
      </View>

      {/* Shared Flow Controls: next, append_context, terminal, max_visits */}
      <Field label={L("Next step", "下一步跳转 (next)")}>
        <SelectField
          value={props.step.next ?? "__auto__"}
          items={nextStepOptions()}
          searchable={nextStepOptions().length > 5}
          onChange={(val) =>
            props.onUpdateStep((s) => ({
              ...s,
              next: !val || val === "__auto__" ? undefined : val,
            }))
          }
        />
      </Field>
      <InlineFieldDiagnosticCallout
        summary={
          mergeFieldDiagnosticSummaries(
            props.fieldDiagnostics?.next,
            props.fieldDiagnostics?.terminal,
          ) ?? undefined
        }
        onApplyQuickFix={props.onApplyQuickFix}
        testIDPrefix="wf-diag-step-next"
      />

      <View style={{ flexDirection: "row", alignItems: "center", gap: 20, flexWrap: "wrap" }}>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
          <Switch
            testID="wf-step-append-context-switch"
            checked={Boolean(props.step.append_context)}
            label={L("Append to {{context}}", "追加到 {{context}}")}
            onChange={(checked) => props.onUpdateStep((s) => ({ ...s, append_context: checked }))}
          />
          <Text style={{ fontSize: 13, color: colors.text }}>
            {L("Append output to Evidence Log", "输出追加到 {{context}}")}
          </Text>
        </View>

        <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
          <Switch
            testID="wf-step-terminal-switch"
            checked={Boolean(props.step.terminal)}
            label={L("Terminal step", "终止步骤")}
            onChange={(checked) => props.onUpdateStep((s) => ({ ...s, terminal: checked }))}
          />
          <Text style={{ fontSize: 13, color: colors.text }}>
            {L("Terminal step (end workflow)", "终止步骤（结束工作流）")}
          </Text>
        </View>
      </View>

      <View style={{ flexDirection: "row", gap: 12, flexWrap: "wrap" }}>
        <View style={{ flex: 1, minWidth: 160 }}>
          <Field
            label={L("Loop Budget (max_visits)", "循环上限 (max_visits)")}
            description={L("Leave blank for unlimited", "留空则受全局 max_workflow_steps 限制")}
          >
            <NumberField
              allowEmpty
              testID="wf-step-max-visits-input"
              value={typeof props.step.max_visits === "number" ? props.step.max_visits : null}
              min={1}
              step={1}
              width={110}
              placeholder={L("e.g. 3", "例如 3")}
              onChange={(n) => {
                if (n === null) {
                  props.onUpdateStep((s) => ({
                    ...s,
                    max_visits: undefined,
                    on_limit: undefined,
                  }));
                  return;
                }
                if (n >= 1) {
                  props.onUpdateStep((s) => ({ ...s, max_visits: Math.round(n) }));
                }
              }}
            />
          </Field>
          <InlineFieldDiagnosticCallout
            summary={
              mergeFieldDiagnosticSummaries(
                props.fieldDiagnostics?.max_visits,
                props.fieldDiagnostics?.on_limit,
              ) ?? undefined
            }
            onApplyQuickFix={props.onApplyQuickFix}
            testIDPrefix="wf-diag-step-max-visits"
          />
        </View>
        <If when={typeof props.step.max_visits === "number"}>
          <View style={{ flex: 1, minWidth: 180 }}>
            <Field
              label={L("On limit fallback (on_limit)", "超限兜底跳转 (on_limit)")}
              description={L("Step jumped to when budget exhausted", "达到轮次上限后优雅跳转的目标步骤")}
            >
              <SelectField
                testID="wf-step-on-limit-select"
                value={props.step.on_limit ?? "__none__"}
                items={onLimitOptions()}
                searchable={onLimitOptions().length > 5}
                onChange={(val) =>
                  props.onUpdateStep((s) => ({
                    ...s,
                    on_limit: !val || val === "__none__" ? undefined : val,
                  }))
                }
              />
            </Field>
          </View>
        </If>
      </View>

      {/* Shared State Writes (set_state) */}
      <View style={{ gap: 8 }}>
        <Text style={{ fontSize: 13, fontWeight: "500", color: colors.text }}>
          {L("State updates (set_state)", "写入共享状态 (set_state)")}
        </Text>
        <Each of={Object.entries(props.step.set_state ?? {})} key={([k]) => k}>
          {(pair) => (
            <Field label={pair()[0]}>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                <View style={{ flex: 1, minWidth: 0 }}>
                  <Input
                    value={(() => {
                      const raw = pair()[1];
                      return typeof raw === "string" ? raw : JSON.stringify(raw ?? "");
                    })()}
                    onChange={(val) =>
                      props.onUpdateStep((s) => ({
                        ...s,
                        set_state: { ...(s.set_state ?? {}), [pair()[0]]: val },
                      }))
                    }
                  />
                </View>
                <IconButton
                  icon="trash"
                  size="sm"
                  label={L("Remove state key", "删除状态字段")}
                  onPress={() =>
                    props.onUpdateStep((s) => {
                      const nextState = { ...(s.set_state ?? {}) };
                      delete nextState[pair()[0]];
                      return {
                        ...s,
                        set_state: Object.keys(nextState).length > 0 ? nextState : undefined,
                      };
                    })
                  }
                />
              </View>
            </Field>
          )}
        </Each>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
          <View style={{ flex: 1, minWidth: 0 }}>
            <Input
              value={newSetStateKey()}
              placeholder={L("Add state key (e.g. summary)…", "添加状态键名（如 summary）…")}
              onChange={(val) => newSetStateKey.set(val)}
              onSubmit={addStateKey}
            />
          </View>
          <Button
            size="sm"
            variant="outline"
            icon="plus"
            label={L("Add state", "添加")}
            onPress={addStateKey}
          />
        </View>
      </View>
    </View>
  );
}
