import { Text, View } from "nsh";
import { L } from "../../lib/i18n";
import { formatScheduleRuleLabel, schedulePresetLabel } from "../../lib/workflowI18n";
import { isIntervalExpression, type ScheduleRuleModel } from "../../lib/workflowSerializer";
import {
  alpha,
  Badge,
  Button,
  cardEdge,
  Collapsible,
  colors,
  corner,
  DisclosureButton,
  Field,
  fill,
  Icon,
  IconButton,
  Input,
  mono,
  Segmented,
  Textarea,
  TimeField,
  ToggleChip,
  ToggleChipGroup,
} from "../../ui";

function parseTimeWindow(raw: string): { start: string; end: string } | null {
  const m = raw.trim().match(/^(\d{2}:\d{2})\s*-\s*(\d{2}:\d{2})$/);
  return m ? { start: m[1], end: m[2] } : null;
}

const RULE_INTERVAL_PRESETS = ["every 5s", "every 10s", "every 1m", "every 5m", "every 30m"] as const;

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
  const hasDaysOrWindow =
    rule.days.some((d) => d.trim().length > 0) || Boolean(rule.window.trim());
  const expr = rule.expression.trim();
  if (!hasDaysOrWindow) {
    const fallbackLabel = L("All other times", "其余时段");
    return expr
      ? `${fallbackLabel} · ${formatScheduleRuleLabel({ expression: expr })}`
      : fallbackLabel;
  }
  return formatScheduleRuleLabel(rule);
}

export function ScheduleMultiRuleList(props: {
  rules: ScheduleRuleModel[];
  showInputOverride?: boolean;
  daysDrafts: Record<number, string>;
  ruleInputOpen: Record<number, boolean>;
  ruleInputDrafts: Record<number, string>;
  ruleInputErrors: Record<number, string | null>;
  onDaysDraftChange: (idx: number, val: string) => void;
  onRuleInputToggle: (idx: number) => void;
  onRuleInputDraftChange: (idx: number, val: string) => void;
  onRuleInputErrorChange: (idx: number, err: string | null) => void;
  onUpdateRuleAt: (idx: number, updater: (r: ScheduleRuleModel) => ScheduleRuleModel) => void;
  onMoveRule: (idx: number, delta: -1 | 1) => void;
  onDeleteRule: (idx: number) => void;
}) {
  return (
    <View style={{ gap: 10 }}>
      <Text style={{ fontSize: 12, color: colors.muted }}>
        {L(
          "Rules are evaluated top-to-bottom in local time; the first matching rule wins. Leave window blank for a catch-all fallback.",
          "按从上到下顺序匹配（本地时间），首个命中规则生效；时间段留空表示兜底（其余时间）。",
        )}
      </Text>

      <Each of={props.rules} key={(_, i) => String(i)}>
        {(rule, idx) => {
          const isFallback = () => rule().days.length === 0 && !rule().window.trim();
          const hasRuleInput = () =>
            Boolean(rule().input && Object.keys(rule().input!).length > 0);
          const overrideOpen = () => Boolean(props.ruleInputOpen[idx()]);
          const windowMode = (): "range" | "empty" | "legacy" =>
            parseTimeWindow(rule().window) ? "range" : rule().window.trim() === "" ? "empty" : "legacy";
          const windowStart = () => parseTimeWindow(rule().window)?.start ?? "08:00";
          const windowEnd = () => parseTimeWindow(rule().window)?.end ?? "18:00";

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
                    onPress={() => props.onMoveRule(idx(), -1)}
                  />
                  <IconButton
                    icon="arrow-down"
                    size="sm"
                    label={L("Move rule down", "下移优先级")}
                    testID={`sched-rule-down-${idx()}`}
                    disabled={idx() >= props.rules.length - 1}
                    onPress={() => props.onMoveRule(idx(), 1)}
                  />
                  <IconButton
                    icon="trash"
                    size="sm"
                    label={L("Remove rule", "删除规则")}
                    testID={`sched-rule-del-${idx()}`}
                    disabled={props.rules.length <= 1}
                    onPress={() => props.onDeleteRule(idx())}
                  />
                </View>
              </View>

              {/* Weekdays + Time Window */}
              <View style={{ flexDirection: "row", gap: 10, flexWrap: "wrap" }}>
                <View style={{ flex: 1, minWidth: 180, gap: 6 }}>
                  <Field label={L("Weekdays (optional)", "星期范围（可选）")}>
                    <View style={{ gap: 6 }}>
                      <ToggleChipGroup style={{ gap: 4 }}>
                        <Each of={[...DAY_PRESETS]} key={(p) => p.labelEn}>
                          {(preset) => (
                            <ToggleChip
                              size="xs"
                              pressed={daysEqual(rule().days, preset().days)}
                              label={L(preset().labelEn, preset().labelZh)}
                              onChange={() => {
                                const nextDays = [...preset().days];
                                props.onDaysDraftChange(idx(), nextDays.join(", "));
                                props.onUpdateRuleAt(idx(), (r) => ({ ...r, days: nextDays }));
                              }}
                            />
                          )}
                        </Each>
                      </ToggleChipGroup>
                      <Input
                        testID={`sched-rule-days-${idx()}`}
                        value={props.daysDrafts[idx()] ?? rule().days.join(", ")}
                        placeholder={L("All days, or mon-fri / sat-sun", "留空=每天，或 mon-fri / sat-sun")}
                        onChange={(val) => {
                          props.onDaysDraftChange(idx(), val);
                          props.onUpdateRuleAt(idx(), (r) => ({ ...r, days: parseDaysText(val) }));
                        }}
                      />
                    </View>
                  </Field>
                </View>

                <View style={{ flex: 1, minWidth: 180, gap: 6 }}>
                  <Field label={L("Time window [start-end)", "时间段 [起-止)")}>
                    <View style={{ gap: 6 }}>
                      <ToggleChipGroup style={{ gap: 4 }}>
                        <Each of={[...WINDOW_PRESETS]} key={(p) => p.labelEn}>
                          {(preset) => (
                            <ToggleChip
                              size="xs"
                              monospace={Boolean(preset().value)}
                              pressed={rule().window.trim() === preset().value}
                              label={L(preset().labelEn, preset().labelZh)}
                              onChange={() =>
                                props.onUpdateRuleAt(idx(), (r) => ({
                                  ...r,
                                  window: preset().value,
                                }))
                              }
                            />
                          )}
                        </Each>
                      </ToggleChipGroup>
                      <If when={windowMode() === "range"}>
                        <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
                          <TimeField
                            size="sm"
                            testID={`sched-rule-window-start-${idx()}`}
                            accessibilityLabel={L("Window start time", "开始时间")}
                            value={windowStart()}
                            onChange={(start) =>
                              props.onUpdateRuleAt(idx(), (r) => ({
                                ...r,
                                window: `${start}-${parseTimeWindow(r.window)?.end ?? windowEnd()}`,
                              }))
                            }
                          />
                          <Text style={{ fontSize: 12, color: colors.faint }}>–</Text>
                          <TimeField
                            size="sm"
                            testID={`sched-rule-window-end-${idx()}`}
                            accessibilityLabel={L("Window end time", "结束时间")}
                            value={windowEnd()}
                            onChange={(end) =>
                              props.onUpdateRuleAt(idx(), (r) => ({
                                ...r,
                                window: `${parseTimeWindow(r.window)?.start ?? windowStart()}-${end}`,
                              }))
                            }
                          />
                          <IconButton
                            size="sm"
                            icon="close"
                            testID={`sched-rule-window-clear-${idx()}`}
                            label={L("Clear time window", "清除时间段")}
                            onPress={() =>
                              props.onUpdateRuleAt(idx(), (r) => ({ ...r, window: "" }))
                            }
                          />
                        </View>
                      </If>
                      <If when={windowMode() === "empty"}>
                        <View style={{ flexDirection: "row" }}>
                          <Button
                            size="sm"
                            variant="outline"
                            testID={`sched-rule-window-enable-${idx()}`}
                            label={L("Custom time range…", "自定义起止时间…")}
                            onPress={() =>
                              props.onUpdateRuleAt(idx(), (r) => ({ ...r, window: "08:00-18:00" }))
                            }
                          />
                        </View>
                      </If>
                      <If when={windowMode() === "legacy"}>
                        <Input
                          testID={`sched-rule-window-${idx()}`}
                          value={rule().window}
                          placeholder={L("08:00-18:00 (blank = fallback)", "08:00-18:00（留空=兜底）")}
                          onChange={(val) =>
                            props.onUpdateRuleAt(idx(), (r) => ({ ...r, window: val }))
                          }
                        />
                      </If>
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
                      props.onUpdateRuleAt(idx(), (r) => ({
                        ...r,
                        mode,
                        expression: nextExpr,
                      }));
                    }}
                  />

                  <If when={rule().mode === "interval"}>
                    <ToggleChipGroup style={{ gap: 4 }}>
                      <Each of={[...RULE_INTERVAL_PRESETS]} key={(p) => p}>
                        {(expr) => (
                          <ToggleChip
                            size="xs"
                            monospace
                            pressed={rule().expression.trim() === expr()}
                            label={schedulePresetLabel(expr())}
                            accessibilityLabel={expr()}
                            onChange={() =>
                              props.onUpdateRuleAt(idx(), (r) => ({
                                ...r,
                                mode: "interval",
                                expression: expr(),
                              }))
                            }
                          />
                        )}
                      </Each>
                    </ToggleChipGroup>
                  </If>
                </View>

                <Input
                  testID={`sched-rule-expr-${idx()}`}
                  value={rule().expression}
                  placeholder={rule().mode === "interval" ? "every 10s" : "0 9 * * 1-5"}
                  onChange={(val) =>
                    props.onUpdateRuleAt(idx(), (r) => ({ ...r, expression: val }))
                  }
                />
              </View>

              {/* Optional Per-Rule Input Override JSON (Workflows only) */}
              <If when={Boolean(props.showInputOverride)}>
                <View style={{ gap: 6 }}>
                  <DisclosureButton
                    expanded={overrideOpen()}
                    testID={`sched-rule-input-toggle-${idx()}`}
                    accessibilityLabel={L("Rule input override JSON", "规则入参覆盖 JSON")}
                    onPress={() => props.onRuleInputToggle(idx())}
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
                    <>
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
                    </>
                  </DisclosureButton>
                  <Collapsible
                    open={overrideOpen()}
                    content={
                      <Field
                        label={L("Override fields merged on top of base input", "浅合并覆盖默认定时入参")}
                        error={props.ruleInputErrors[idx()] ?? undefined}
                      >
                        <Textarea
                          testID={`sched-rule-input-${idx()}`}
                          monospace
                          minHeight={54}
                          value={props.ruleInputDrafts[idx()] ?? ""}
                          placeholder='{"max_age_minutes": 10}'
                          onChange={(val) => {
                            props.onRuleInputDraftChange(idx(), val);
                            const trimmed = val.trim();
                            if (!trimmed) {
                              props.onRuleInputErrorChange(idx(), null);
                              props.onUpdateRuleAt(idx(), (r) => ({ ...r, input: undefined }));
                              return;
                            }
                            try {
                              const parsed = JSON.parse(trimmed);
                              if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
                                props.onRuleInputErrorChange(
                                  idx(),
                                  L("Must be a JSON object", "必须是 JSON 对象"),
                                );
                                return;
                              }
                              props.onRuleInputErrorChange(idx(), null);
                              props.onUpdateRuleAt(idx(), (r) => ({
                                ...r,
                                input: parsed as Record<string, unknown>,
                              }));
                            } catch (err) {
                              props.onRuleInputErrorChange(
                                idx(),
                                err instanceof Error ? err.message : L("Invalid JSON", "JSON 格式无效"),
                              );
                            }
                          }}
                        />
                      </Field>
                    }
                  />
                </View>
              </If>
            </View>
          );
        }}
      </Each>
    </View>
  );
}
