import { cleanup, effect, signal, Text, untracked, View } from "nsh";
import { L } from "../lib/i18n";
import {
  formatPreviewFireTime,
  schedulePresetLabel,
} from "../lib/workflowI18n";
import {
  isIntervalExpression,
  isMultiRuleSchedule,
  type ScheduleApiSpec,
  scheduleApiToModel,
  scheduleModelToApiSpec,
  type ScheduleRuleModel,
  type WorkflowScheduleModel,
} from "../lib/workflowSerializer";
import type { SchedulePreviewResult } from "../store/types";
import {
  alpha,
  Badge,
  Button,
  cardEdge,
  colors,
  corner,
  duration,
  Field,
  fill,
  Icon,
  IconButton,
  Input,
  mono,
  press,
  Segmented,
  Separator,
  Textarea,
  tints,
} from "../ui";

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
  { expr: "every 10s", testID: "sched-preset-10s" },
  { expr: "every 1m", testID: "sched-preset-1m" },
  { expr: "every 5m", testID: "sched-preset-5m" },
  { expr: "every 15m", testID: "sched-preset-15m" },
  { expr: "every 1h", testID: "sched-preset-1h" },
] as const;

const RULE_INTERVAL_PRESETS = ["every 10s", "every 1m", "every 5m", "every 30m"] as const;

const CRON_PRESETS = [
  { expr: "0 9 * * *", labelEn: "Daily 09:00", labelZh: "每天 09:00", testID: "sched-preset-daily" },
  { expr: "0 9 * * 1-5", labelEn: "Weekdays 09:00", labelZh: "工作日 09:00", testID: "sched-preset-weekday" },
] as const;

const WINDOW_PRESETS = [
  { value: "08:00-18:00", labelEn: "08:00-18:00", labelZh: "08:00-18:00" },
  { value: "09:00-21:00", labelEn: "09:00-21:00", labelZh: "09:00-21:00" },
  { value: "22:00-06:00", labelEn: "22:00-06:00", labelZh: "22:00-06:00" },
  { value: "", labelEn: "Fallback", labelZh: "兜底" },
] as const;

const DAY_PRESETS = [
  { days: [] as string[], labelEn: "Every day", labelZh: "每天" },
  { days: ["mon-fri"], labelEn: "Weekdays", labelZh: "工作日" },
  { days: ["sat-sun"], labelEn: "Weekends", labelZh: "周末" },
] as const;

function daysEqual(a: readonly string[], b: readonly string[]): boolean {
  const normA = a.map((s) => s.trim().toLowerCase()).filter(Boolean).join(",");
  const normB = b.map((s) => s.trim().toLowerCase()).filter(Boolean).join(",");
  return normA === normB;
}

function parseDaysText(text: string): string[] {
  return text
    .split(/[,\s]+/)
    .map((s) => s.trim())
    .filter(Boolean);
}

function formatRuleSummary(rule: ScheduleRuleModel): string {
  const parts: string[] = [];
  if (rule.days.length > 0) parts.push(rule.days.join(","));
  if (rule.window.trim()) parts.push(rule.window.trim());
  if (parts.length === 0) parts.push(L("All other times", "其余时段"));
  if (rule.expression.trim()) parts.push(rule.expression.trim());
  return parts.join(" · ");
}

export function ScheduleEditor(props: ScheduleEditorProps) {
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
        mode: first?.mode ?? cur.mode,
        expression: first?.expression || cur.expression || "every 5m",
        input: cur.input,
        rules: undefined,
      });
    }
  };

  const updateRuleAt = (idx: number, updater: (r: ScheduleRuleModel) => ScheduleRuleModel) => {
    const next = activeRules().map((r, i) => (i === idx ? updater(r) : r));
    commitRules(next);
  };

  const handleAddRule = () => {
    const next: ScheduleRuleModel[] = [
      ...activeRules(),
      {
        mode: "interval",
        expression: "every 5m",
        days: [],
        window: "",
      },
    ];
    commitRules(next);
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
                { value: "interval", label: L("Interval", "固定间隔") },
                { value: "cron", label: "Cron" },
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
                <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
                  <Each of={[...CRON_PRESETS]} key={(p) => p.testID}>
                    {(preset) => {
                      const active = () => props.value.expression.trim() === preset().expr;
                      return (
                        <Button
                          size="sm"
                          variant={active() ? "secondary" : "ghost"}
                          checked={active()}
                          testID={preset().testID}
                          label={L(preset().labelEn, preset().labelZh)}
                          onPress={() =>
                            props.onChange({
                              ...props.value,
                              mode: "cron",
                              expression: preset().expr,
                              rules: undefined,
                            })
                          }
                        />
                      );
                    }}
                  </Each>
                </View>
              }
            >
              <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
                <Each of={[...SINGLE_INTERVAL_PRESETS]} key={(p) => p.testID}>
                  {(preset) => {
                    const active = () => props.value.expression.trim() === preset().expr;
                    return (
                      <Button
                        size="sm"
                        variant={active() ? "secondary" : "ghost"}
                        checked={active()}
                        testID={preset().testID}
                        label={schedulePresetLabel(preset().expr)}
                        onPress={() =>
                          props.onChange({
                            ...props.value,
                            mode: "interval",
                            expression: preset().expr,
                            rules: undefined,
                          })
                        }
                      />
                    );
                  }}
                </Each>
              </View>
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
                    "e.g. every 10s, every 5m, every 1h (minimum 10s)",
                    "例如 every 10s、every 5m、every 1h（最小 10s）",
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
        <View style={{ gap: 10 }}>
          <Text style={{ fontSize: 12, color: colors.muted }}>
            {L(
              "Rules are evaluated top-to-bottom in local time; the first matching rule wins. Leave window blank for a catch-all fallback.",
              "按从上到下顺序匹配（本地时间），首个命中规则生效；时间段留空表示兜底（其余时间）。",
            )}
          </Text>

          <Each of={activeRules()} key={(_, i) => String(i)}>
            {(rule, idx) => {
              const isFallback = () =>
                rule().days.length === 0 && !rule().window.trim();
              const hasRuleInput = () =>
                Boolean(rule().input && Object.keys(rule().input!).length > 0);
              const overrideOpen = () => Boolean(ruleInputOpen()[idx()]);

              return (
                <View
                  testID={`sched-rule-card-${idx()}`}
                  style={{
                    padding: 10,
                    borderRadius: corner.item,
                    borderCurve: "continuous",
                    borderWidth: 1,
                    borderColor: cardEdge(),
                    backgroundColor: colors.surface,
                    gap: 10,
                  }}
                >
                  {/* Rule Header (sibling buttons, never nested inside onPress) */}
                  <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                    <Badge size="sm" variant="info" label={`#${idx() + 1}`} />
                    <If when={isFallback()}>
                      <Badge size="sm" variant="neutral" label={L("Fallback", "兜底")} />
                    </If>
                    <Text
                      style={{
                        flex: 1,
                        minWidth: 0,
                        fontFamily: mono,
                        fontSize: 12,
                        color: colors.muted,
                        numberOfLines: 1,
                      }}
                    >
                      {formatRuleSummary(rule())}
                    </Text>
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 2, flexShrink: 0 }}>
                      <IconButton
                        icon="arrow-up"
                        size="sm"
                        label={L("Move rule up", "上移优先级")}
                        testID={`sched-rule-up-${idx()}`}
                        disabled={idx() === 0}
                        onPress={() => handleMoveRule(idx(), -1)}
                      />
                      <IconButton
                        icon="arrow-down"
                        size="sm"
                        label={L("Move rule down", "下移优先级")}
                        testID={`sched-rule-down-${idx()}`}
                        disabled={idx() >= activeRules().length - 1}
                        onPress={() => handleMoveRule(idx(), 1)}
                      />
                      <IconButton
                        icon="trash"
                        size="sm"
                        label={L("Remove rule", "删除规则")}
                        testID={`sched-rule-del-${idx()}`}
                        disabled={activeRules().length <= 1}
                        onPress={() => handleDeleteRule(idx())}
                      />
                    </View>
                  </View>

                  {/* Weekdays + Time Window */}
                  <View style={{ flexDirection: "row", gap: 10, flexWrap: "wrap" }}>
                    <View style={{ flex: 1, minWidth: 180, gap: 6 }}>
                      <Field label={L("Weekdays (optional)", "星期范围（可选）")}>
                        <View style={{ gap: 6 }}>
                          <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 4 }}>
                            <Each of={[...DAY_PRESETS]} key={(p) => p.labelEn}>
                              {(preset) => {
                                const active = () => daysEqual(rule().days, preset().days);
                                return (
                                  <View
                                    role="button"
                                    accessibilityLabel={L(preset().labelEn, preset().labelZh)}
                                    onPress={() => {
                                      const nextDays = [...preset().days];
                                      daysDrafts.update((prev) => ({
                                        ...prev,
                                        [idx()]: nextDays.join(", "),
                                      }));
                                      updateRuleAt(idx(), (r) => ({ ...r, days: nextDays }));
                                    }}
                                    hoverStyle={{
                                      backgroundColor: active()
                                        ? tints.info
                                        : alpha(colors.text, fill.hover),
                                    }}
                                    activeStyle={{ transform: [{ scale: press.control }] }}
                                    style={{
                                      height: 22,
                                      paddingHorizontal: 7,
                                      justifyContent: "center",
                                      borderRadius: corner.badge,
                                      borderCurve: "continuous",
                                      backgroundColor: active()
                                        ? tints.info
                                        : alpha(colors.text, fill.rest),
                                    }}
                                  >
                                    <Text
                                      style={{
                                        fontSize: 11,
                                        fontWeight: active() ? "600" : "400",
                                        color: active() ? colors.info : colors.muted,
                                      }}
                                    >
                                      {L(preset().labelEn, preset().labelZh)}
                                    </Text>
                                  </View>
                                );
                              }}
                            </Each>
                          </View>
                          <Input
                            testID={`sched-rule-days-${idx()}`}
                            value={daysDrafts()[idx()] ?? rule().days.join(", ")}
                            placeholder={L("All days, or mon-fri / sat-sun", "留空=每天，或 mon-fri / sat-sun")}
                            onChange={(val) => {
                              daysDrafts.update((prev) => ({ ...prev, [idx()]: val }));
                              updateRuleAt(idx(), (r) => ({ ...r, days: parseDaysText(val) }));
                            }}
                          />
                        </View>
                      </Field>
                    </View>

                    <View style={{ flex: 1, minWidth: 180, gap: 6 }}>
                      <Field label={L("Time window [start-end)", "时间段 [起-止)")}>
                        <View style={{ gap: 6 }}>
                          <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 4 }}>
                            <Each of={[...WINDOW_PRESETS]} key={(p) => p.labelEn}>
                              {(preset) => {
                                const active = () => rule().window.trim() === preset().value;
                                return (
                                  <View
                                    role="button"
                                    accessibilityLabel={L(preset().labelEn, preset().labelZh)}
                                    onPress={() =>
                                      updateRuleAt(idx(), (r) => ({
                                        ...r,
                                        window: preset().value,
                                      }))
                                    }
                                    hoverStyle={{
                                      backgroundColor: active()
                                        ? tints.info
                                        : alpha(colors.text, fill.hover),
                                    }}
                                    activeStyle={{ transform: [{ scale: press.control }] }}
                                    style={{
                                      height: 22,
                                      paddingHorizontal: 7,
                                      justifyContent: "center",
                                      borderRadius: corner.badge,
                                      borderCurve: "continuous",
                                      backgroundColor: active()
                                        ? tints.info
                                        : alpha(colors.text, fill.rest),
                                    }}
                                  >
                                    <Text
                                      style={{
                                        fontFamily: preset().value ? mono : undefined,
                                        fontSize: 11,
                                        fontWeight: active() ? "600" : "400",
                                        color: active() ? colors.info : colors.muted,
                                      }}
                                    >
                                      {L(preset().labelEn, preset().labelZh)}
                                    </Text>
                                  </View>
                                );
                              }}
                            </Each>
                          </View>
                          <Input
                            testID={`sched-rule-window-${idx()}`}
                            value={rule().window}
                            placeholder={L("08:00-18:00 (blank = fallback)", "08:00-18:00（留空=兜底）")}
                            onChange={(val) =>
                              updateRuleAt(idx(), (r) => ({ ...r, window: val }))
                            }
                          />
                        </View>
                      </Field>
                    </View>
                  </View>

                  {/* Cadence row */}
                  <View style={{ gap: 6 }}>
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
                      <Segmented
                        size="small"
                        value={rule().mode}
                        options={[
                          { value: "interval", label: L("Interval", "间隔") },
                          { value: "cron", label: "Cron" },
                        ]}
                        onChange={(mode) => {
                          const curExpr = rule().expression;
                          const nextExpr =
                            mode === "interval"
                              ? isIntervalExpression(curExpr)
                                ? curExpr
                                : "every 5m"
                              : isIntervalExpression(curExpr)
                                ? "0 9 * * *"
                                : curExpr;
                          updateRuleAt(idx(), (r) => ({
                            ...r,
                            mode,
                            expression: nextExpr,
                          }));
                        }}
                      />

                      <If when={rule().mode === "interval"}>
                        <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 4 }}>
                          <Each of={[...RULE_INTERVAL_PRESETS]} key={(p) => p}>
                            {(expr) => {
                              const active = () => rule().expression.trim() === expr();
                              return (
                                <View
                                  role="button"
                                  accessibilityLabel={expr()}
                                  onPress={() =>
                                    updateRuleAt(idx(), (r) => ({
                                      ...r,
                                      mode: "interval",
                                      expression: expr(),
                                    }))
                                  }
                                  hoverStyle={{
                                    backgroundColor: active()
                                      ? tints.info
                                      : alpha(colors.text, fill.hover),
                                  }}
                                  style={{
                                    height: 22,
                                    paddingHorizontal: 7,
                                    justifyContent: "center",
                                    borderRadius: corner.badge,
                                    borderCurve: "continuous",
                                    backgroundColor: active()
                                      ? tints.info
                                      : alpha(colors.text, fill.rest),
                                  }}
                                >
                                  <Text
                                    style={{
                                      fontFamily: mono,
                                      fontSize: 11,
                                      color: active() ? colors.info : colors.code,
                                    }}
                                  >
                                    {schedulePresetLabel(expr())}
                                  </Text>
                                </View>
                              );
                            }}
                          </Each>
                        </View>
                      </If>
                    </View>

                    <Input
                      testID={`sched-rule-expr-${idx()}`}
                      value={rule().expression}
                      placeholder={rule().mode === "interval" ? "every 10s" : "0 9 * * 1-5"}
                      onChange={(val) =>
                        updateRuleAt(idx(), (r) => ({ ...r, expression: val }))
                      }
                    />
                  </View>

                  {/* Optional Per-Rule Input Override JSON (Workflows only) */}
                  <If when={Boolean(props.showInputOverride)}>
                    <View style={{ gap: 6 }}>
                      <View
                        role="button"
                        testID={`sched-rule-input-toggle-${idx()}`}
                        onPress={() =>
                          ruleInputOpen.update((prev) => ({
                            ...prev,
                            [idx()]: !prev[idx()],
                          }))
                        }
                        hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover / 2) }}
                        style={{
                          flexDirection: "row",
                          alignItems: "center",
                          gap: 6,
                          paddingVertical: 2,
                          paddingHorizontal: 2,
                          borderRadius: corner.icon,
                        }}
                      >
                        <Icon
                          name={overrideOpen() ? "chevron-down" : "chevron"}
                          size={12}
                          tint={colors.faint}
                        />
                        <Text style={{ fontSize: 12, color: colors.muted }}>
                          {L("Rule input override JSON (optional)", "规则入参覆盖（可选）")}
                        </Text>
                        <If when={hasRuleInput()}>
                          <Badge size="sm" variant="info" label="JSON" />
                        </If>
                      </View>
                      <If when={overrideOpen()}>
                        <Field
                          label={L("Override fields merged on top of base input", "浅合并覆盖默认定时入参")}
                          error={ruleInputErrors()[idx()] ?? undefined}
                        >
                          <Textarea
                            testID={`sched-rule-input-${idx()}`}
                            monospace
                            minHeight={54}
                            value={ruleInputDrafts()[idx()] ?? ""}
                            placeholder='{"max_age_minutes": 10}'
                            onChange={(val) => {
                              ruleInputDrafts.update((prev) => ({ ...prev, [idx()]: val }));
                              const trimmed = val.trim();
                              if (!trimmed) {
                                ruleInputErrors.update((prev) => ({ ...prev, [idx()]: null }));
                                updateRuleAt(idx(), (r) => ({ ...r, input: undefined }));
                                return;
                              }
                              try {
                                const parsed = JSON.parse(trimmed);
                                if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
                                  ruleInputErrors.update((prev) => ({
                                    ...prev,
                                    [idx()]: L("Must be a JSON object", "必须是 JSON 对象"),
                                  }));
                                  return;
                                }
                                ruleInputErrors.update((prev) => ({ ...prev, [idx()]: null }));
                                updateRuleAt(idx(), (r) => ({
                                  ...r,
                                  input: parsed as Record<string, unknown>,
                                }));
                              } catch (err) {
                                ruleInputErrors.update((prev) => ({
                                  ...prev,
                                  [idx()]:
                                    err instanceof Error
                                      ? err.message
                                      : L("Invalid JSON", "JSON 格式无效"),
                                }));
                              }
                            }}
                          />
                        </Field>
                      </If>
                    </View>
                  </If>
                </View>
              );
            }}
          </Each>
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

      {/* Live Preview Strip */}
      <If when={Boolean(props.previewFetcher) && (Boolean(previewResult()) || previewLoading())}>
        <Separator />
        <View
          testID="sched-preview-strip"
          style={{
            padding: 10,
            borderRadius: corner.item,
            borderCurve: "continuous",
            borderWidth: 1,
            borderColor:
              previewResult() && !previewResult()!.ok
                ? alpha(colors.danger, 0.35)
                : cardEdge(),
            backgroundColor:
              previewResult() && !previewResult()!.ok ? tints.danger : colors.surface,
            gap: 8,
            transitionProperty: "background-color, border-color",
            transitionDuration: duration.quick,
          }}
        >
          <If
            when={!previewResult() || previewResult()!.ok}
            else={
              <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                <Icon name="alert" size={14} tint={colors.danger} />
                <Text style={{ flex: 1, fontSize: 12, color: colors.danger }}>
                  {previewResult()?.error || L("Invalid schedule configuration", "定时规则配置无效")}
                </Text>
              </View>
            }
          >
            <>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
                <Icon name="calendar-clock" size={13} tint={colors.muted} />
                <Text style={{ fontSize: 12, fontWeight: "600", color: colors.text }}>
                  {L("Live preview", "实时触发预览")}
                </Text>
                <If when={Boolean(previewResult()?.in_silent_window)}>
                  <Badge size="sm" variant="neutral" label={L("Silent window", "当前静默时段")} />
                </If>
                <If
                  when={
                    !previewResult()?.in_silent_window &&
                    Boolean(previewResult()?.active_rule_label)
                  }
                >
                  <Badge
                    size="sm"
                    variant="info"
                    label={L(
                      `Active: ${previewResult()!.active_rule_label}`,
                      `当前命中：${previewResult()!.active_rule_label}`,
                    )}
                  />
                </If>
                <View style={{ flex: 1 }} />
                <If when={previewLoading()}>
                  <Text style={{ fontSize: 11, color: colors.faint }}>
                    {L("Updating…", "计算中…")}
                  </Text>
                </If>
              </View>

              <If
                when={(previewResult()?.upcoming_runs ?? []).length > 0}
                else={
                  <If when={!previewLoading()}>
                    <Text style={{ fontSize: 11.5, color: colors.faint }}>
                      {L(
                        "No matching triggers predicted within the next 14 days.",
                        "未来 14 天内未命中可触发时段。",
                      )}
                    </Text>
                  </If>
                }
              >
                <View style={{ gap: 4 }}>
                  <Text style={{ fontSize: 11.5, color: colors.faint }}>
                    {L("Next 5 triggers (local time):", "接下来 5 次预计触发（本地时间）：")}
                  </Text>
                  <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 5 }}>
                    <Each
                      of={previewResult()?.upcoming_runs ?? []}
                      key={(item, i) => `${item.fire_at}:${i}`}
                    >
                      {(item) => (
                        <View
                          style={{
                            flexDirection: "row",
                            alignItems: "center",
                            gap: 4,
                            paddingHorizontal: 7,
                            paddingVertical: 3,
                            borderRadius: corner.badge,
                            borderCurve: "continuous",
                            backgroundColor: colors.inset,
                            borderWidth: 1,
                            borderColor: cardEdge(),
                          }}
                        >
                          <Text
                            style={{
                              fontFamily: mono,
                              fontSize: 11.5,
                              color: colors.text,
                              fontVariant: ["tabular-nums"],
                            }}
                          >
                            {formatPreviewFireTime(item().fire_at)}
                          </Text>
                          <If when={editorMode() === "multi"}>
                            <Text style={{ fontSize: 10.5, color: colors.faint }}>
                              {`#${item().rule_index + 1}`}
                            </Text>
                          </If>
                        </View>
                      )}
                    </Each>
                  </View>
                </View>
              </If>
            </>
          </If>
        </View>
      </If>
    </View>
  );
}
