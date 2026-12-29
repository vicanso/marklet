import { Clipboard, computed, linkedSignal, Text, View } from "nsh";
import { L } from "../../lib/i18n";
import { formatScheduleBadgeLabel } from "../../lib/workflowI18n";
import type { EditableWorkflowDoc } from "../../lib/workflowDocument";
import { useWorkbenchStore } from "../../store/workbenchStore";
import type { TriggerConfig } from "../../store/types";
import {
  alpha,
  Badge,
  Button,
  cardEdge,
  colors,
  corner,
  Field,
  Icon,
  Input,
  mono,
  SelectField,
  Separator,
  Switch,
  Textarea,
  ToggleChip,
  ToggleChipGroup,
} from "../../ui";
import { ScheduleEditor } from "../ScheduleEditor";
import type { DiagnosticQuickFix, FieldDiagnosticSummary } from "../../lib/workflowDocument";
import { InlineFieldDiagnosticCallout } from "./inspector/InlineFieldDiagnosticCallout";

export interface WorkflowTriggersSectionProps {
  doc: EditableWorkflowDoc;
  scheduleDiagnostic?: FieldDiagnosticSummary;
  triggersDiagnostic?: FieldDiagnosticSummary;
  onApplyQuickFix?: (fix: DiagnosticQuickFix) => void;
  onUpdateDoc: (updater: (prev: EditableWorkflowDoc) => EditableWorkflowDoc) => void;
}

const FILE_WATCH_EVENTS = ["create", "modify", "delete"] as const;

export function WorkflowTriggersSection(props: WorkflowTriggersSectionProps) {
  const store = useWorkbenchStore();
  const wfNameKey = computed(() => props.doc.name);
  const copiedTriggerIdx = linkedSignal<number | null>(() => {
    void wfNameKey();
    return null;
  });
  const triggerPathsDraft = linkedSignal<Record<number, string>>(() => {
    void wfNameKey();
    return {};
  });
  const triggerInputDraft = linkedSignal<Record<number, string>>(() => {
    void wfNameKey();
    return {};
  });
  const triggerInputErrors = linkedSignal<Record<number, string | null>>(() => {
    void wfNameKey();
    return {};
  });

  const triggersList = (): TriggerConfig[] => props.doc.triggers ?? [];

  const updateTriggerAt = (index: number, patch: Partial<TriggerConfig>) => {
    props.onUpdateDoc((prev) => {
      const next = [...(prev.triggers ?? [])];
      if (!next[index]) return prev;
      next[index] = { ...next[index], ...patch };
      return { ...prev, triggers: next };
    });
  };

  const addTrigger = (kind: "webhook" | "file_watch") => {
    props.onUpdateDoc((prev) => {
      const existing = prev.triggers ?? [];
      const baseId = kind === "webhook" ? "hook" : "watch";
      let suffix = existing.length + 1;
      let candidate = existing.length === 0 ? "default" : `${baseId}_${suffix}`;
      const used = new Set(existing.map((t) => (t.id ?? "default").trim() || "default"));
      while (used.has(candidate)) {
        suffix += 1;
        candidate = `${baseId}_${suffix}`;
      }
      const nextItem: TriggerConfig =
        kind === "webhook"
          ? { type: "webhook", id: candidate, enabled: true, secret: "env:HOOK_SECRET" }
          : {
              type: "file_watch",
              id: candidate,
              enabled: true,
              paths: ["inbox/*.md"],
              events: ["create", "modify"],
              debounce: "1s",
            };
      return { ...prev, triggers: [...existing, nextItem] };
    });
  };

  const removeTriggerAt = (index: number) => {
    props.onUpdateDoc((prev) => {
      const next = (prev.triggers ?? []).filter((_, i) => i !== index);
      return { ...prev, triggers: next };
    });
    triggerPathsDraft.set({});
    triggerInputDraft.set({});
    triggerInputErrors.set({});
  };

  const webhookUrlFor = (trigger: TriggerConfig) => {
    const rawBase = store.daemonUrl();
    const base =
      !rawBase || rawBase === "in-process"
        ? "http://127.0.0.1:41990"
        : rawBase.replace(/\/+$/, "");
    const ws = encodeURIComponent(store.workspaces.activeWorkspaceId() || "starter");
    const wf = encodeURIComponent(props.doc.name.trim() || "workflow");
    const tid = encodeURIComponent((trigger.id ?? "").trim() || "default");
    return `${base}/hooks/${ws}/${wf}/${tid}`;
  };

  return (
    <>
      {/* Visual Schedule Editor */}
      <View style={{ gap: 10 }}>
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 10,
          }}
        >
          <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
            <Icon name="clock" size={14} tint={colors.muted} />
            <Text style={{ fontSize: 13, fontWeight: "600", color: colors.text }}>
              {L("Scheduled trigger", "定时触发")}
            </Text>
            <If when={Boolean(props.doc.schedule)}>
              <Badge
                size="sm"
                variant={props.doc.schedule!.enabled ? "info" : "neutral"}
                label={
                  props.doc.schedule!.enabled
                    ? formatScheduleBadgeLabel(props.doc.schedule!)
                    : L("Paused", "已暂停")
                }
              />
            </If>
          </View>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
            <If when={Boolean(props.doc.schedule || props.doc.preserved_frontmatter_blocks?.schedule)}>
              <Button
                size="sm"
                variant="ghost"
                testID="wf-schedule-clear-btn"
                label={L("Clear", "移除")}
                onPress={() =>
                  props.onUpdateDoc((prev) => {
                    const nextBlocks = prev.preserved_frontmatter_blocks
                      ? { ...prev.preserved_frontmatter_blocks }
                      : undefined;
                    if (nextBlocks) delete nextBlocks.schedule;
                    return {
                      ...prev,
                      schedule: null,
                      preserved_frontmatter_blocks:
                        nextBlocks && Object.keys(nextBlocks).length > 0 ? nextBlocks : undefined,
                    };
                  })
                }
              />
            </If>
            <Switch
              testID="wf-schedule-toggle"
              label={L("Enable schedule", "启用定时触发")}
              checked={Boolean(props.doc.schedule?.enabled)}
              onChange={(checked) => {
                props.onUpdateDoc((prev) => {
                  if (checked) {
                    return {
                      ...prev,
                      schedule: prev.schedule
                        ? { ...prev.schedule, enabled: true }
                        : {
                            enabled: true,
                            mode: "interval",
                            expression: "every 5m",
                          },
                    };
                  }
                  return {
                    ...prev,
                    schedule: prev.schedule ? { ...prev.schedule, enabled: false } : null,
                  };
                });
              }}
            />
          </View>
        </View>

        <If when={Boolean(props.doc.schedule)}>
          <ScheduleEditor
            value={props.doc.schedule!}
            showInputOverride
            previewFetcher={(s, c) => store.catalog.previewSchedule(s, c)}
            expressionTestID="wf-schedule-expr-input"
            onChange={(nextSchedule) =>
              props.onUpdateDoc((prev) => ({
                ...prev,
                schedule: nextSchedule,
              }))
            }
          />
        </If>
        <InlineFieldDiagnosticCallout
          summary={props.scheduleDiagnostic}
          onApplyQuickFix={props.onApplyQuickFix}
          testIDPrefix="wf-diag-schedule"
        />
      </View>

      <Separator />

      {/* Triggers (webhook & file_watch) */}
      <View testID="wf-triggers-section" style={{ gap: 10 }}>
        <InlineFieldDiagnosticCallout
          summary={props.triggersDiagnostic}
          onApplyQuickFix={props.onApplyQuickFix}
          testIDPrefix="wf-diag-triggers"
        />
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 8,
          }}
        >
          <View style={{ flex: 1 }}>
            <Text style={{ fontSize: 13.5, fontWeight: "600", color: colors.text }}>
              {L("Triggers", "事件触发器")}
            </Text>
            <Text style={{ fontSize: 12.5, color: colors.faint }}>
              {L(
                "Start runs via authenticated HTTP webhooks or local file changes.",
                "通过带密钥的本地 Webhook 或文件变动自动触发工作流。",
              )}
            </Text>
          </View>
          <View style={{ flexDirection: "row", gap: 6 }}>
            <Button
              size="sm"
              variant="outline"
              icon="plus"
              label="Webhook"
              testID="wf-trigger-add-webhook"
              onPress={() => addTrigger("webhook")}
            />
            <Button
              size="sm"
              variant="outline"
              icon="plus"
              label={L("File watch", "文件监听")}
              testID="wf-trigger-add-file-watch"
              onPress={() => addTrigger("file_watch")}
            />
          </View>
        </View>

        <If when={triggersList().length > 0}>
          <View style={{ gap: 10 }}>
            <Each of={triggersList()} key={(_, i) => String(i)}>
              {(trig, idx) => {
                const eventsSet = () =>
                  new Set(
                    trig().events && trig().events!.length > 0
                      ? trig().events!
                      : ["create", "modify"],
                  );
                const inputErr = () => triggerInputErrors()[idx()] ?? null;
                const inputVal = () => {
                  const draft = triggerInputDraft()[idx()];
                  if (draft !== undefined) return draft;
                  const obj = trig().input;
                  return obj && Object.keys(obj).length > 0
                    ? JSON.stringify(obj, null, 2)
                    : "";
                };
                return (
                  <View
                    testID={`wf-trigger-item-${idx()}`}
                    style={{
                      gap: 10,
                      padding: 12,
                      borderRadius: corner.field,
                      borderCurve: "continuous",
                      borderWidth: 1,
                      borderColor: cardEdge(),
                      backgroundColor: colors.background,
                    }}
                  >
                    <View
                      style={{
                        flexDirection: "row",
                        alignItems: "center",
                        gap: 8,
                        flexWrap: "wrap",
                      }}
                    >
                      <View style={{ width: 140 }}>
                        <SelectField
                          value={trig().type || "webhook"}
                          items={[
                            { value: "webhook", title: "Webhook" },
                            { value: "file_watch", title: L("File watch", "文件监听") },
                          ]}
                          onChange={(nextType) => {
                            if (!nextType) return;
                            if (nextType === "webhook") {
                              updateTriggerAt(idx(), {
                                type: "webhook",
                                secret: trig().secret || "env:HOOK_SECRET",
                                paths: undefined,
                                events: undefined,
                                debounce: undefined,
                              });
                            } else {
                              updateTriggerAt(idx(), {
                                type: "file_watch",
                                paths:
                                  trig().paths && trig().paths!.length > 0
                                    ? trig().paths
                                    : ["inbox/*.md"],
                                events:
                                  trig().events && trig().events!.length > 0
                                    ? trig().events
                                    : ["create", "modify"],
                                debounce: trig().debounce || "1s",
                                secret: undefined,
                                actor: undefined,
                              });
                            }
                          }}
                        />
                      </View>
                      <View style={{ flex: 1, minWidth: 120 }}>
                        <Input
                          testID={`wf-trigger-id-${idx()}`}
                          value={trig().id ?? ""}
                          placeholder="default"
                          onChange={(val) => updateTriggerAt(idx(), { id: val })}
                        />
                      </View>
                      <Switch
                        testID={`wf-trigger-enabled-${idx()}`}
                        checked={trig().enabled !== false}
                        onChange={(checked) => updateTriggerAt(idx(), { enabled: checked })}
                      />
                      <Button
                        size="sm"
                        variant="ghost"
                        icon="trash"
                        label={L("Remove", "删除")}
                        testID={`wf-trigger-remove-${idx()}`}
                        onPress={() => removeTriggerAt(idx())}
                      />
                    </View>

                    <If when={trig().type === "webhook"}>
                      <View style={{ gap: 8 }}>
                        <Field
                          label={L("Secret reference", "密钥引用")}
                          description={L(
                            "Required. Use env:VAR or vault secret placeholder, verified via X-Marklet-Secret or Bearer.",
                            "必填。使用 env:VAR 或密钥占位符，请求通过 X-Marklet-Secret 或 Bearer 鉴权。",
                          )}
                        >
                          <Input
                            testID={`wf-trigger-secret-${idx()}`}
                            value={trig().secret ?? ""}
                            placeholder="env:HOOK_SECRET"
                            onChange={(val) => updateTriggerAt(idx(), { secret: val })}
                          />
                        </Field>
                        <View style={{ flexDirection: "row", gap: 10 }}>
                          <View style={{ flex: 1, minWidth: 0 }}>
                            <Field label={L("Mapped Actor ID", "映射执行主体 ID")}>
                              <Input
                                testID={`wf-trigger-actor-id-${idx()}`}
                                value={trig().actor?.id ?? ""}
                                placeholder="webhook:shopify"
                                onChange={(val) => {
                                  const prev = trig().actor;
                                  const nextDn = prev?.display_name ?? "";
                                  updateTriggerAt(idx(), {
                                    actor:
                                      val.trim() || nextDn.trim()
                                        ? {
                                            id: val,
                                            ...(nextDn ? { display_name: nextDn } : {}),
                                          }
                                        : undefined,
                                  });
                                }}
                              />
                            </Field>
                          </View>
                          <View style={{ flex: 1, minWidth: 0 }}>
                            <Field label={L("Actor display name", "主体显示名称")}>
                              <Input
                                testID={`wf-trigger-actor-dn-${idx()}`}
                                value={trig().actor?.display_name ?? ""}
                                placeholder={L("Shopify Bot", "外部系统机器人")}
                                onChange={(val) => {
                                  const prev = trig().actor;
                                  const nextId = prev?.id ?? "";
                                  updateTriggerAt(idx(), {
                                    actor:
                                      nextId.trim() || val.trim()
                                        ? {
                                            id: nextId,
                                            ...(val ? { display_name: val } : {}),
                                          }
                                        : undefined,
                                  });
                                }}
                              />
                            </Field>
                          </View>
                        </View>
                        <Field
                          label={L("Conversation key template", "对话键模板")}
                          description={L(
                            "Optional key (e.g. {{body.sender_id}}) to continue a workflow Conversation on webhook delivery.",
                            "可选键模板（如 {{body.sender_id}}），用于在 Webhook 触发时续接多轮对话历史。",
                          )}
                        >
                          <Input
                            testID={`wf-trigger-conversation-key-${idx()}`}
                            accessibilityLabel={L("Webhook conversation key", "Webhook 对话键模板")}
                            value={trig().conversation?.key ?? ""}
                            placeholder="{{body.sender_id}}"
                            onChange={(val) =>
                              updateTriggerAt(idx(), {
                                conversation: val.trim() ? { key: val } : undefined,
                              })
                            }
                          />
                        </Field>
                        <View
                          style={{
                            flexDirection: "row",
                            alignItems: "center",
                            gap: 8,
                            paddingHorizontal: 10,
                            paddingVertical: 7,
                            borderRadius: corner.control,
                            borderWidth: 1,
                            borderColor: cardEdge(),
                            backgroundColor: alpha(colors.text, 0.03),
                          }}
                        >
                          <Text
                            testID={`wf-trigger-webhook-url-${idx()}`}
                            style={{
                              flex: 1,
                              fontFamily: mono,
                              fontSize: 12,
                              color: colors.muted,
                              numberOfLines: 1,
                            }}
                          >
                            {webhookUrlFor(trig())}
                          </Text>
                          <Button
                            size="sm"
                            variant="outline"
                            icon="copy"
                            label={
                              copiedTriggerIdx() === idx()
                                ? L("Copied", "已复制")
                                : L("Copy URL", "复制 URL")
                            }
                            testID={`wf-trigger-copy-url-${idx()}`}
                            onPress={() => {
                              const url = webhookUrlFor(trig());
                              void Clipboard.write({ text: url });
                              copiedTriggerIdx.set(idx());
                            }}
                          />
                        </View>
                      </View>
                    </If>

                    <If when={trig().type === "file_watch"}>
                      <View style={{ gap: 8 }}>
                        <View style={{ flexDirection: "row", gap: 10, flexWrap: "wrap" }}>
                          <View style={{ flex: 2, minWidth: 180 }}>
                            <Field
                              label={L("Watch paths (comma separated)", "监听路径（逗号分隔）")}
                            >
                              <Input
                                testID={`wf-trigger-paths-${idx()}`}
                                value={
                                  triggerPathsDraft()[idx()] ??
                                  (trig().paths ?? []).join(", ")
                                }
                                placeholder="inbox/*.md, exports/*.csv"
                                onChange={(val) => {
                                  triggerPathsDraft.update((prev) => ({
                                    ...prev,
                                    [idx()]: val,
                                  }));
                                  const parsedPaths = val
                                    .split(",")
                                    .map((s) => s.trim())
                                    .filter(Boolean);
                                  updateTriggerAt(idx(), { paths: parsedPaths });
                                }}
                              />
                            </Field>
                          </View>
                          <View style={{ flex: 1, minWidth: 110 }}>
                            <Field label={L("Debounce (min 100ms)", "防抖（最小 100ms）")}>
                              <Input
                                testID={`wf-trigger-debounce-${idx()}`}
                                value={trig().debounce ?? "1s"}
                                placeholder="1s"
                                onChange={(val) =>
                                  updateTriggerAt(idx(), { debounce: val })
                                }
                              />
                            </Field>
                          </View>
                        </View>
                        <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                          <Text style={{ fontSize: 12.5, color: colors.faint }}>
                            {L("Events:", "监听事件：")}
                          </Text>
                          <ToggleChipGroup>
                            <Each of={[...FILE_WATCH_EVENTS]} key={(e) => e}>
                              {(ev) => (
                                <ToggleChip
                                  label={ev()}
                                  pressed={eventsSet().has(ev())}
                                  onChange={() => {
                                    const nextSet = new Set(eventsSet());
                                    if (nextSet.has(ev())) {
                                      if (nextSet.size > 1) nextSet.delete(ev());
                                    } else {
                                      nextSet.add(ev());
                                    }
                                    updateTriggerAt(idx(), {
                                      events: FILE_WATCH_EVENTS.filter((k) => nextSet.has(k)),
                                    });
                                  }}
                                />
                              )}
                            </Each>
                          </ToggleChipGroup>
                        </View>
                      </View>
                    </If>

                    <Field
                      label={L("Input mapping JSON (optional)", "输入映射 JSON（可选）")}
                      error={inputErr() ?? undefined}
                    >
                      <Textarea
                        value={inputVal()}
                        monospace
                        minHeight={58}
                        placeholder={
                          trig().type === "webhook"
                            ? '{"question": "{{body.issue.summary}}"}'
                            : '{"path": "{{event.path}}"}'
                        }
                        onChange={(raw) => {
                          triggerInputDraft.update((prev) => ({
                            ...prev,
                            [idx()]: raw,
                          }));
                          if (!raw.trim()) {
                            triggerInputErrors.update((prev) => ({
                              ...prev,
                              [idx()]: null,
                            }));
                            updateTriggerAt(idx(), { input: undefined });
                            return;
                          }
                          try {
                            const parsed = JSON.parse(raw);
                            if (
                              !parsed ||
                              typeof parsed !== "object" ||
                              Array.isArray(parsed)
                            ) {
                              throw new Error("Input mapping must be a JSON object");
                            }
                            triggerInputErrors.update((prev) => ({
                              ...prev,
                              [idx()]: null,
                            }));
                            updateTriggerAt(idx(), {
                              input: parsed as Record<string, unknown>,
                            });
                          } catch (err) {
                            triggerInputErrors.update((prev) => ({
                              ...prev,
                              [idx()]: err instanceof Error ? err.message : String(err),
                            }));
                          }
                        }}
                      />
                    </Field>
                  </View>
                );
              }}
            </Each>
          </View>
        </If>
      </View>
    </>
  );
}
