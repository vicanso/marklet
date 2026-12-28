import { cleanup, effect, signal, Text, untracked, View } from "nsh";
import { L } from "../lib/i18n";
import { schedulePresetLabel } from "../lib/workflowI18n";
import {
  isIntervalExpression,
  isMultiRuleSchedule,
  normalizeScheduleNetworkList,
  type ScheduleApiSpec,
  scheduleApiToModel,
  scheduleModelToApiSpec,
  type ScheduleRuleModel,
  type WorkflowScheduleModel,
} from "../lib/workflowSerializer";
import { useWorkbenchStore } from "../store/workbenchStore";
import type { SchedulePreviewResult } from "../store/types";
import {
  Button,
  colors,
  corner,
  Field,
  Input,
  Segmented,
  Switch,
  Textarea,
  ToggleChip,
  ToggleChipGroup,
} from "../ui";
import { ScheduleMultiRuleList } from "./schedule-editor/ScheduleMultiRuleList";
import { SchedulePreviewPanel } from "./schedule-editor/SchedulePreviewPanel";

export {
  isMultiRuleSchedule,
  scheduleApiToModel,
  scheduleModelToApiSpec,
  type ScheduleApiSpec,
  type ScheduleRuleModel,
  type WorkflowScheduleModel,
};

export interface ScheduleEditorProps {
  value: WorkflowScheduleModel;
  onChange: (next: WorkflowScheduleModel) => void;
  /** Show base scheduled input JSON & per-rule input override JSON (true for Workflows, false for Scheduled Jobs). */
  showInputOverride?: boolean;
  /** Optional preview API caller (`previewSchedule`) displaying active rule & next 5 trigger times. */
  previewFetcher?: (
    schedule: unknown,
    count?: number,
  ) => Promise<SchedulePreviewResult | null>;
  /** Optional testID for the single-mode expression input (default: "wf-schedule-expr-input"). */
  expressionTestID?: string;
}

const SINGLE_INTERVAL_PRESETS = [
  { expr: "every 5s", testID: "sched-preset-5s" },
  { expr: "every 10s", testID: "sched-preset-10s" },
  { expr: "every 1m", testID: "sched-preset-1m" },
  { expr: "every 5m", testID: "sched-preset-5m" },
  { expr: "every 15m", testID: "sched-preset-15m" },
  { expr: "every 1h", testID: "sched-preset-1h" },
] as const;

const CRON_PRESETS = [
  { expr: "0 9 * * *", labelEn: "Daily 09:00", labelZh: "每天 09:00", testID: "sched-preset-daily" },
  { expr: "0 9 * * 1-5", labelEn: "Weekdays 09:00", labelZh: "工作日 09:00", testID: "sched-preset-weekday" },
] as const;

export function ScheduleEditor(props: ScheduleEditorProps) {
  const store = useWorkbenchStore();
  const editorMode = signal<"single" | "multi">(
    isMultiRuleSchedule(untracked(() => props.value)) ? "multi" : "single",
  );

  // Local text drafts so typing JSON / commas never clobbers cursor position
  const baseInputDraft = signal("");
  const baseInputError = signal<string | null>(null);
  const daysDrafts = signal<Record<number, string>>({});
  const ruleInputOpen = signal<Record<number, boolean>>({});
  const ruleInputDrafts = signal<Record<number, string>>({});
  const ruleInputErrors = signal<Record<number, string | null>>({});

  // Live preview state
  const previewResult = signal<SchedulePreviewResult | null>(null);
  const previewLoading = signal(false);
  let previewTimer: ReturnType<typeof setTimeout> | null = null;
  let previewSeq = 0;
  let lastPreviewKey = "";
  let lastBaseInputJson = "";
  let lastRulesSignature = "";

  // Keep local mode & text drafts synced when `props.value` changes externally (e.g. switching workflows / dialogs)
  effect(() => {
    const val = props.value;
    const multi = isMultiRuleSchedule(val);
    if (multi && untracked(() => editorMode()) !== "multi") {
      editorMode.set("multi");
    }

    const baseJson =
      val.input && Object.keys(val.input).length > 0
        ? JSON.stringify(val.input, null, 2)
        : "";
    if (baseJson !== lastBaseInputJson) {
      lastBaseInputJson = baseJson;
      baseInputDraft.set(baseJson);
      baseInputError.set(null);
    }

    const rulesList = val.rules ?? [];
    const sig = JSON.stringify(
      rulesList.map((r) => ({ d: r.days, i: r.input ?? null })),
    );
    if (sig !== lastRulesSignature) {
      lastRulesSignature = sig;
      const nextDays: Record<number, string> = {};
      const nextInputs: Record<number, string> = {};
      const nextOpen: Record<number, boolean> = { ...untracked(() => ruleInputOpen()) };
      rulesList.forEach((r, idx) => {
        nextDays[idx] = r.days.join(", ");
        const json =
          r.input && Object.keys(r.input).length > 0
            ? JSON.stringify(r.input, null, 2)
            : "";
        nextInputs[idx] = json;
        if (json && nextOpen[idx] === undefined) {
          nextOpen[idx] = true;
        }
      });
      daysDrafts.set(nextDays);
      ruleInputDrafts.set(nextInputs);
      ruleInputOpen.set(nextOpen);
      ruleInputErrors.set({});
    }
  });

  // Debounced live schedule preview via `props.previewFetcher`
  effect(() => {
    const fetcher = props.previewFetcher;
    if (!fetcher) return;
    const val = props.value;
    const apiSpec = scheduleModelToApiSpec(
      { ...val, enabled: true },
      { includeEnabled: true, includeInput: Boolean(props.showInputOverride) },
    );
    const key = JSON.stringify(apiSpec);
    if (key === lastPreviewKey) return;
    lastPreviewKey = key;

    if (previewTimer) clearTimeout(previewTimer);
    const seq = ++previewSeq;
    previewLoading.set(true);
    previewTimer = setTimeout(() => {
      void fetcher(apiSpec, 5)
        .then((res) => {
          if (seq !== previewSeq) return;
          previewResult.set(res);
        })
        .catch((err) => {
          if (seq !== previewSeq) return;
          previewResult.set({
            ok: false,
            in_silent_window: false,
            upcoming_runs: [],
            error: err instanceof Error ? err.message : String(err),
          });
        })
        .finally(() => {
          if (seq === previewSeq) {
            previewLoading.set(false);
          }
        });
    }, 240);
  });

  cleanup(() => {
    if (previewTimer) clearTimeout(previewTimer);
  });

  const activeRules = (): ScheduleRuleModel[] => {
    const cur = props.value;
    if (cur.rules && cur.rules.length > 0) return cur.rules;
    return [
      {
        mode: cur.mode,
        expression: cur.expression || "every 5m",
        days: [],
        window: "",
      },
    ];
  };

  const commitRules = (nextRules: ScheduleRuleModel[]) => {
    const primary = nextRules[0] ?? {
      mode: "interval" as const,
      expression: "every 5m",
      days: [],
      window: "",
    };
    props.onChange({
      ...props.value,
      mode: primary.mode,
      expression: primary.expression,
      rules: nextRules,
    });
  };

  const handleModeSwitch = (nextMode: "single" | "multi") => {
    if (nextMode === editorMode()) return;
    editorMode.set(nextMode);
    const cur = props.value;
    if (nextMode === "multi") {
      if (isMultiRuleSchedule(cur) && cur.rules && cur.rules.length > 0) {
        return;
      }
      const primaryExpr = cur.expression.trim() || "every 10s";
      const primaryMode = cur.mode;
      const seeded: ScheduleRuleModel[] = [
        {
          mode: primaryMode,
          expression: primaryExpr,
          days: [],
          window: "08:00-18:00",
        },
        {
          mode: "interval",
          expression: primaryExpr === "every 5m" ? "every 30m" : "every 5m",
          days: [],
          window: "",
        },
      ];
      commitRules(seeded);
    } else {
      const first = activeRules()[0];
      props.onChange({
        enabled: cur.enabled,
        catchUp: cur.catchUp,
        mode: first?.mode ?? cur.mode,
        expression: first?.expression || cur.expression || "every 5m",
        input: cur.input,
        network: cur.network,
        rules: undefined,
      });
    }
  };

  const updateRuleAt = (idx: number, updater: (r: ScheduleRuleModel) => ScheduleRuleModel) => {
    const next = activeRules().map((r, i) => (i === idx ? updater(r) : r));
    commitRules(next);
  };

  const handleAddRule = () => {
    commitRules([
      ...activeRules(),
      {
        mode: "interval",
        expression: "every 5m",
        days: [],
        window: "",
      },
    ]);
  };

  const handleMoveRule = (idx: number, delta: -1 | 1) => {
    const list = activeRules();
    const target = idx + delta;
    if (target < 0 || target >= list.length) return;
    const next = [...list];
    const [moved] = next.splice(idx, 1);
    next.splice(target, 0, moved);
    lastRulesSignature = "";
    commitRules(next);
  };

  const handleDeleteRule = (idx: number) => {
    const list = activeRules();
    if (list.length <= 1) return;
    const next = list.filter((_, i) => i !== idx);
    lastRulesSignature = "";
    commitRules(next);
  };

  const hasCronRule = () => {
    const cur = props.value;
    if (editorMode() === "multi") {
      return activeRules().some(
        (r) =>
          r.mode === "cron" ||
          (!isIntervalExpression(r.expression) && r.expression.trim().split(/\s+/).length === 5),
      );
    }
    return (
      cur.mode === "cron" ||
      (!isIntervalExpression(cur.expression) && cur.expression.trim().split(/\s+/).length === 5)
    );
  };

  return (
    <View
      style={{
        padding: 12,
        borderRadius: corner.item,
        borderCurve: "continuous",
        backgroundColor: colors.inset,
        gap: 12,
      }}
    >
      {/* Top Mode Switcher: Single vs Multi-rule */}
      <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 8, flexWrap: "wrap" }}>
        <Segmented
          size="small"
          value={editorMode()}
          options={[
            { value: "single", label: L("Single cadence", "单条频率"), testID: "schedule-mode-single" },
            { value: "multi", label: L("Multi-rule windows", "分时段多规则"), testID: "schedule-mode-multi" },
          ]}
          onChange={handleModeSwitch}
        />
        <If when={editorMode() === "multi"}>
          <Button
            size="sm"
            variant="outline"
            icon="plus"
            label={L("Add rule", "添加规则")}
            testID="sched-add-rule-btn"
            onPress={handleAddRule}
          />
        </If>
      </View>

      {/* SINGLE CADENCE MODE */}
      <If when={editorMode() === "single"}>
        <View style={{ gap: 10 }}>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
            <Segmented
              size="small"
              value={props.value.mode}
              options={[
                { value: "interval", label: L("Interval", "固定间隔"), testID: "sched-single-mode-interval" },
                { value: "cron", label: "Cron", testID: "sched-single-mode-cron" },
              ]}
              onChange={(mode) => {
                const curExpr = props.value.expression;
                const nextExpr =
                  mode === "interval"
                    ? isIntervalExpression(curExpr)
                      ? curExpr
                      : "every 5m"
                    : isIntervalExpression(curExpr)
                      ? "0 9 * * 1-5"
                      : curExpr;
                props.onChange({
                  ...props.value,
                  mode,
                  expression: nextExpr,
                  rules: undefined,
                });
              }}
            />

            <If
              when={props.value.mode === "interval"}
              else={
                <ToggleChipGroup>
                  <Each of={[...CRON_PRESETS]} key={(p) => p.testID}>
                    {(preset) => (
                      <ToggleChip
                        showCheck
                        tone="neutral"
                        pressed={props.value.expression.trim() === preset().expr}
                        testID={preset().testID}
                        label={L(preset().labelEn, preset().labelZh)}
                        onChange={() =>
                          props.onChange({
                            ...props.value,
                            mode: "cron",
                            expression: preset().expr,
                            rules: undefined,
                          })
                        }
                      />
                    )}
                  </Each>
                </ToggleChipGroup>
              }
            >
              <ToggleChipGroup>
                <Each of={[...SINGLE_INTERVAL_PRESETS]} key={(p) => p.testID}>
                  {(preset) => (
                    <ToggleChip
                      showCheck
                      tone="neutral"
                      pressed={props.value.expression.trim() === preset().expr}
                      testID={preset().testID}
                      label={schedulePresetLabel(preset().expr)}
                      onChange={() =>
                        props.onChange({
                          ...props.value,
                          mode: "interval",
                          expression: preset().expr,
                          rules: undefined,
                        })
                      }
                    />
                  )}
                </Each>
              </ToggleChipGroup>
            </If>
          </View>

          <Field
            label={
              props.value.mode === "interval"
                ? L("Interval expression", "间隔表达式")
                : L("Cron expression (5 fields)", "Cron 表达式（5 段）")
            }
            description={
              props.value.mode === "interval"
                ? L(
                    "e.g. every 5s, every 5m, every 1h (minimum 5s)",
                    "例如 every 5s、every 5m、every 1h（最小 5s）",
                  )
                : L(
                    "min hour dom mon dow in local time (e.g. 0 9 * * 1-5)",
                    "本地时间 分 时 日 月 周（例如 0 9 * * 1-5）",
                  )
            }
          >
            <Input
              testID={props.expressionTestID ?? "wf-schedule-expr-input"}
              value={props.value.expression}
              placeholder={props.value.mode === "interval" ? "every 5m" : "0 9 * * 1-5"}
              onChange={(val) =>
                props.onChange({
                  ...props.value,
                  mode: isIntervalExpression(val)
                    ? "interval"
                    : val.trim().split(/\s+/).length === 5
                      ? "cron"
                      : props.value.mode,
                  expression: val,
                  rules: undefined,
                })
              }
            />
          </Field>
        </View>
      </If>

      {/* MULTI-RULE ORDERED MODE */}
      <If when={editorMode() === "multi"}>
        <ScheduleMultiRuleList
          rules={activeRules()}
          showInputOverride={props.showInputOverride}
          daysDrafts={daysDrafts()}
          ruleInputOpen={ruleInputOpen()}
          ruleInputDrafts={ruleInputDrafts()}
          ruleInputErrors={ruleInputErrors()}
          onDaysDraftChange={(idx, val) =>
            daysDrafts.update((prev) => ({ ...prev, [idx]: val }))
          }
          onRuleInputToggle={(idx) =>
            ruleInputOpen.update((prev) => ({ ...prev, [idx]: !prev[idx] }))
          }
          onRuleInputDraftChange={(idx, val) =>
            ruleInputDrafts.update((prev) => ({ ...prev, [idx]: val }))
          }
          onRuleInputErrorChange={(idx, err) =>
            ruleInputErrors.update((prev) => ({ ...prev, [idx]: err }))
          }
          onUpdateRuleAt={updateRuleAt}
          onMoveRule={handleMoveRule}
          onDeleteRule={handleDeleteRule}
        />
      </If>

      {/* Catch-up policy (ADR-0017) */}
      <If
        when={hasCronRule()}
        else={
          <Text
            testID="sched-interval-catch-up-note"
            style={{ fontSize: 12, color: colors.muted }}
          >
            {L(
              "Interval schedules automatically catch up once after sleep or restart.",
              "固定间隔定时会在休眠或重启后自动补跑一次。",
            )}
          </Text>
        }
      >
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 12,
          }}
        >
          <View style={{ flex: 1, gap: 2 }}>
            <Text style={{ fontSize: 13, fontWeight: "500", color: colors.text }}>
              {L("Catch up missed runs", "补跑错过的定时")}
            </Text>
            <Text style={{ fontSize: 12, color: colors.muted }}>
              {L(
                "Run once after sleep, restart, or network absence if a cron time was missed.",
                "休眠、重启或离线错过 Cron 触发时间后，恢复时自动补跑一次。",
              )}
            </Text>
          </View>
          <Switch
            testID="sched-catch-up-switch"
            checked={Boolean(props.value.catchUp)}
            onChange={(val) =>
              props.onChange({
                ...props.value,
                catchUp: val ? true : undefined,
              })
            }
          />
        </View>
      </If>

      {/* Base Scheduled Input JSON (Workflows only) */}
      <If when={Boolean(props.showInputOverride)}>
        <Field
          label={L("Base scheduled input JSON (optional)", "定时默认入参 JSON（可选）")}
          error={baseInputError() ?? undefined}
        >
          <Textarea
            testID="wf-schedule-base-input"
            monospace
            minHeight={56}
            value={baseInputDraft()}
            placeholder='{"question": "Daily status digest"}'
            onChange={(val) => {
              baseInputDraft.set(val);
              const trimmed = val.trim();
              if (!trimmed) {
                lastBaseInputJson = "";
                baseInputError.set(null);
                props.onChange({ ...props.value, input: undefined });
                return;
              }
              try {
                const parsed = JSON.parse(trimmed);
                if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
                  baseInputError.set(L("Must be a JSON object", "必须是 JSON 对象"));
                  return;
                }
                lastBaseInputJson = JSON.stringify(parsed, null, 2);
                baseInputError.set(null);
                props.onChange({
                  ...props.value,
                  input: parsed as Record<string, unknown>,
                });
              } catch (err) {
                baseInputError.set(
                  err instanceof Error ? err.message : L("Invalid JSON", "JSON 格式无效"),
                );
              }
            }}
          />
        </Field>
      </If>

      {/* Execution Network Gate (optional, configured globally in Settings -> Networks) */}
      <Field
        label={L("Execution network (optional)", "执行网络限制（可选）")}
        description={L(
          "Only trigger when matched by a global network profile (Settings → Networks). Manual runs are unaffected.",
          "仅当本机命中指定全局网络档案（设置 → 网络）时自动执行；手动或调试运行不受限制。",
        )}
      >
        <View style={{ flexDirection: "row", alignItems: "center", flexWrap: "wrap", gap: 6 }}>
          <ToggleChipGroup>
            <ToggleChip
              showCheck
              tone="neutral"
              testID="sched-network-any"
              label={L("Any network", "不限网络")}
              pressed={(normalizeScheduleNetworkList(props.value.network) ?? []).length === 0}
              onChange={() => props.onChange({ ...props.value, network: undefined })}
            />
            <Each
              of={(() => {
                const configured = store.catalog.networksOverview()?.networks ?? [];
                const configuredNames = new Set(configured.map((n) => n.name));
                const selected = normalizeScheduleNetworkList(props.value.network) ?? [];
                const extras = selected
                  .filter((name) => !configuredNames.has(name))
                  .map((name) => ({
                    name,
                    label: null as string | null,
                    configured: false,
                  }));
                return [
                  ...configured.map((n) => ({
                    name: n.name,
                    label: n.label ?? null,
                    configured: true,
                  })),
                  ...extras,
                ];
              })()}
              key={(opt) => opt.name}
            >
              {(opt) => {
                const isSelected = () =>
                  (normalizeScheduleNetworkList(props.value.network) ?? []).includes(opt().name);
                const chipLabel = () =>
                  opt().configured
                    ? opt().label
                      ? `${opt().name} · ${opt().label!}`
                      : opt().name
                    : `${opt().name} (${L("unconfigured", "未配置")})`;
                return (
                  <ToggleChip
                    showCheck
                    tone="neutral"
                    testID={`sched-network-chip-${opt().name}`}
                    label={chipLabel()}
                    pressed={isSelected()}
                    onChange={() => {
                      const cur = normalizeScheduleNetworkList(props.value.network) ?? [];
                      const exists = cur.includes(opt().name);
                      const next = exists
                        ? cur.filter((n) => n !== opt().name)
                        : [...cur, opt().name];
                      props.onChange({
                        ...props.value,
                        network: next.length > 0 ? next : undefined,
                      });
                    }}
                  />
                );
              }}
            </Each>
          </ToggleChipGroup>
          <Button
            size="sm"
            variant="ghost"
            icon="settings"
            label={L("Manage networks…", "管理网络…")}
            testID="sched-manage-networks-btn"
            onPress={() => {
              store.shell.selectSection("settings");
              store.shell.setSettingsTab("networks");
            }}
          />
        </View>
      </Field>

      <SchedulePreviewPanel
        visible={Boolean(props.previewFetcher) && (Boolean(previewResult()) || previewLoading())}
        previewResult={previewResult()}
        previewLoading={previewLoading()}
        isMultiMode={editorMode() === "multi"}
      />
    </View>
  );
}
