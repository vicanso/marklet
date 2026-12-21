import { reduceMotion, signal, Text, View } from "nsh";
import { L, localizeEscalationKind, localizeFileChangeKind } from "../lib/i18n";
import type {
  CandidateFileDiff,
  CandidateVerificationReport,
  EscalationItem,
  FileChangeKind,
} from "../store/types";
import {
  alpha,
  Badge,
  type BadgeVariant,
  Button,
  cardEdge,
  Collapsible,
  colors,
  computeDiffStats,
  corner,
  DisclosureButton,
  duration,
  fill,
  Icon,
  Indicator,
  mono,
  parseUnifiedDiffStats,
  spring,
  springTiming,
  tints,
  UnifiedDiffBlock,
} from "../ui";

/** Infer syntax highlighter language id from a workspace-relative file path. */
export function inferDiffLanguage(path: string): string {
  const lower = path.trim().toLowerCase();
  if (lower.endsWith(".md") || lower.endsWith(".markdown")) return "markdown";
  if (lower.endsWith(".ts") || lower.endsWith(".tsx")) return "typescript";
  if (lower.endsWith(".js") || lower.endsWith(".jsx")) return "javascript";
  if (lower.endsWith(".yaml") || lower.endsWith(".yml")) return "yaml";
  if (lower.endsWith(".json")) return "json";
  if (lower.endsWith(".sql")) return "sql";
  return "text";
}

export interface ParsedEscalationArgs {
  candidateId?: string;
  targetWorkflow?: string;
  fingerprint?: string;
  items: EscalationItem[];
}

/** Extract normalized escalation items from `candidate.approve_escalation` tool arguments. */
export function extractEscalationReviewArgs(args: unknown): ParsedEscalationArgs {
  if (!args || typeof args !== "object" || Array.isArray(args)) {
    return { items: [] };
  }
  const obj = args as Record<string, unknown>;
  const rawList = Array.isArray(obj.escalations)
    ? obj.escalations
    : Array.isArray(obj.items)
      ? obj.items
      : obj.escalation &&
          typeof obj.escalation === "object" &&
          Array.isArray((obj.escalation as Record<string, unknown>).items)
        ? ((obj.escalation as Record<string, unknown>).items as unknown[])
        : [];
  const items: EscalationItem[] = [];
  for (const entry of rawList) {
    if (!entry || typeof entry !== "object" || Array.isArray(entry)) continue;
    const item = entry as Record<string, unknown>;
    items.push({
      kind: typeof item.kind === "string" ? item.kind : "unknown",
      target: typeof item.target === "string" ? item.target : "",
      detail: typeof item.detail === "string" ? item.detail : "",
    });
  }
  return {
    candidateId: typeof obj.candidate_id === "string" ? obj.candidate_id : undefined,
    targetWorkflow: typeof obj.target_workflow === "string" ? obj.target_workflow : undefined,
    fingerprint: typeof obj.fingerprint === "string" ? obj.fingerprint : undefined,
    items,
  };
}

export interface ParsedPromoteArgs {
  candidateId?: string;
  targetWorkflow?: string;
  summary?: string;
  diffs: CandidateFileDiff[];
  verification: CandidateVerificationReport | null;
  unexecutedSideEffectScripts: string[];
}

/** Extract normalized promotion payload from `candidate.promote` tool arguments. */
export function extractPromoteReviewArgs(args: unknown): ParsedPromoteArgs {
  if (!args || typeof args !== "object" || Array.isArray(args)) {
    return { diffs: [], verification: null, unexecutedSideEffectScripts: [] };
  }
  const obj = args as Record<string, unknown>;
  const diffsRaw = Array.isArray(obj.diffs) ? obj.diffs : [];
  const diffs: CandidateFileDiff[] = [];
  for (const entry of diffsRaw) {
    if (!entry || typeof entry !== "object" || Array.isArray(entry)) continue;
    const d = entry as Record<string, unknown>;
    const rawKind = typeof d.kind === "string" ? d.kind : "modified";
    const kind: FileChangeKind =
      rawKind === "added" || rawKind === "deleted" || rawKind === "modified"
        ? rawKind
        : "modified";
    diffs.push({
      path: typeof d.path === "string" ? d.path : "",
      kind,
      before: typeof d.before === "string" ? d.before : d.before === null ? null : undefined,
      after: typeof d.after === "string" ? d.after : d.after === null ? null : undefined,
      unified_diff: typeof d.unified_diff === "string" ? d.unified_diff : "",
      is_side_effect_script: Boolean(d.is_side_effect_script),
    });
  }
  const verification =
    obj.verification && typeof obj.verification === "object" && !Array.isArray(obj.verification)
      ? (obj.verification as CandidateVerificationReport)
      : null;

  const mergedUnexecuted = new Set<string>();
  if (Array.isArray(obj.unexecuted_side_effect_scripts)) {
    for (const s of obj.unexecuted_side_effect_scripts) {
      if (typeof s === "string" && s.trim()) mergedUnexecuted.add(s);
    }
  }
  if (Array.isArray(verification?.unexecuted_side_effect_scripts)) {
    for (const s of verification!.unexecuted_side_effect_scripts) {
      if (typeof s === "string" && s.trim()) mergedUnexecuted.add(s);
    }
  }

  return {
    candidateId: typeof obj.candidate_id === "string" ? obj.candidate_id : undefined,
    targetWorkflow: typeof obj.target_workflow === "string" ? obj.target_workflow : undefined,
    summary: typeof obj.summary === "string" ? obj.summary : undefined,
    diffs,
    verification,
    unexecutedSideEffectScripts: [...mergedUnexecuted],
  };
}

function summarizeL2Tests(rawSummary: unknown): string | null {
  if (!rawSummary) return null;
  if (typeof rawSummary === "string") return rawSummary.trim() || null;
  if (typeof rawSummary === "object" && !Array.isArray(rawSummary)) {
    const obj = rawSummary as Record<string, unknown>;
    const passed = typeof obj.passed === "number" ? obj.passed : null;
    const failed = typeof obj.failed === "number" ? obj.failed : null;
    const total =
      typeof obj.total === "number"
        ? obj.total
        : passed !== null && failed !== null
          ? passed + failed
          : null;
    if (passed !== null && total !== null) {
      return L(`${passed}/${total} tests passed`, `${passed}/${total} 测试通过`);
    }
    if (typeof obj.message === "string" && obj.message.trim()) return obj.message.trim();
  }
  return null;
}

function fileDiffStats(diff: CandidateFileDiff): { added: number; deleted: number } {
  const hasBeforeAfter =
    (diff.before !== undefined && diff.before !== null) ||
    (diff.after !== undefined && diff.after !== null);
  if (hasBeforeAfter) {
    const st = computeDiffStats(diff.before ?? "", diff.after ?? "");
    return { added: st.added, deleted: st.deleted };
  }
  const parsed = parseUnifiedDiffStats(diff.unified_diff);
  return { added: parsed.added, deleted: parsed.deleted };
}

function fileChangeBadgeVariant(kind: FileChangeKind): BadgeVariant {
  switch (kind) {
    case "added":
      return "info";
    case "deleted":
      return "danger";
    default:
      return "warn";
  }
}

/** Structured privilege-escalation review view for `candidate.approve_escalation`. */
export function EscalationReviewBlock(props: {
  args: unknown;
  testIDPrefix?: string;
}) {
  const parsed = () => extractEscalationReviewArgs(props.args);
  const prefix = () => props.testIDPrefix ?? "escalation";

  return (
    <View testID={`${prefix()}-review`} style={{ gap: 10 }}>
      <View
        testID={`${prefix()}-warning-callout`}
        style={{
          padding: 12,
          borderRadius: corner.field,
          borderCurve: "continuous",
          borderWidth: 1,
          borderColor: alpha(colors.warn, 0.45),
          backgroundColor: tints.warn,
          gap: 6,
        }}
      >
        <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
          <Icon name="shield" size={15} tint={colors.warn} />
          <Text style={{ flex: 1, fontSize: 13, fontWeight: "600", color: colors.warn }}>
            {L(
              "Grants host, secret, or network capability before L3 trial execution",
              "批准后将在 L3 沙盒试跑前授予宿主机、密钥或外网能力",
            )}
          </Text>
        </View>
        <Text style={{ fontSize: 12.5, lineHeight: 18, color: colors.text }}>
          {L(
            "Review each escalated tool permission below carefully. Live workspace files remain untouched until the final promotion gate.",
            "请仔细核对下方工具权限变更；在此阶段仍仅作用于隔离候选副本，尚未切换正式工作区文件。",
          )}
        </Text>
      </View>

      <If when={Boolean(parsed().targetWorkflow || parsed().candidateId)}>
        <View style={{ flexDirection: "row", alignItems: "center", flexWrap: "wrap", gap: 6 }}>
          <If when={Boolean(parsed().targetWorkflow)}>
            <Badge size="sm" variant="info" label={parsed().targetWorkflow!} />
          </If>
          <If when={Boolean(parsed().candidateId)}>
            <Badge size="sm" variant="neutral" label={parsed().candidateId!} />
          </If>
        </View>
      </If>

      <If
        when={parsed().items.length > 0}
        else={
          <Text style={{ fontSize: 12.5, color: colors.muted }}>
            {L("No escalation details provided.", "未提供权限升级明细。")}
          </Text>
        }
      >
        <View style={{ gap: 6 }}>
          <Each of={parsed().items} key={(it, idx) => `${it.kind}:${it.target}:${idx}`}>
            {(item, idx) => (
              <View
                testID={`${prefix()}-item-${idx()}`}
                style={{
                  padding: 10,
                  borderRadius: corner.item,
                  borderCurve: "continuous",
                  borderWidth: 1,
                  borderColor: cardEdge(),
                  backgroundColor: colors.surface,
                  gap: 4,
                }}
              >
                <View style={{ flexDirection: "row", alignItems: "center", flexWrap: "wrap", gap: 6 }}>
                  <Badge
                    size="sm"
                    variant="warn"
                    label={localizeEscalationKind(item().kind)}
                  />
                  <Text
                    style={{
                      fontFamily: mono,
                      fontSize: 12.5,
                      fontWeight: "600",
                      color: colors.text,
                    }}
                  >
                    {item().target || "—"}
                  </Text>
                </View>
                <If when={Boolean(item().detail)}>
                  <Text style={{ fontSize: 12.5, lineHeight: 18, color: colors.muted }}>
                    {item().detail}
                  </Text>
                </If>
              </View>
            )}
          </Each>
        </View>
      </If>
    </View>
  );
}

/** Structured L1 / L2 / L3 verification summary + unexecuted side-effect script warnings. */
export function CandidateVerificationSummary(props: {
  verification?: CandidateVerificationReport | null;
  targetWorkflow?: string;
  extraUnexecutedScripts?: string[];
  testIDPrefix?: string;
}) {
  const v = () => props.verification ?? null;
  const prefix = () => props.testIDPrefix ?? "candidate-verify";

  const unexecutedScripts = (): string[] => {
    const set = new Set<string>();
    for (const s of props.extraUnexecutedScripts ?? []) {
      if (s.trim()) set.add(s);
    }
    for (const s of v()?.unexecuted_side_effect_scripts ?? []) {
      if (s.trim()) set.add(s);
    }
    return [...set];
  };

  const affectedWorkflows = (): string[] => {
    const list = v()?.affected_workflows ?? [];
    if (list.length > 0) return list;
    return props.targetWorkflow ? [props.targetWorkflow] : [];
  };

  const l2Text = () => summarizeL2Tests(v()?.l2_tests_summary);
  const l3Intercepted = () => v()?.l3_intercepted_side_effects ?? [];
  const missingFields = () => v()?.missing_trial_input_fields ?? [];
  const l3StatusLabel = () => {
    const rep = v();
    if (!rep) return "";
    if (rep.l3_skipped_reason) {
      return L(`Skipped (${rep.l3_skipped_reason})`, `已跳过（${rep.l3_skipped_reason}）`);
    }
    if (rep.l3_trial_status) return rep.l3_trial_status;
    return rep.l3_passed ? L("Passed", "通过") : L("Failed", "未通过");
  };

  return (
    <If when={Boolean(v()) || unexecutedScripts().length > 0}>
      <View testID={`${prefix()}-summary`} style={{ gap: 10 }}>
        {/* Affected Workflows */}
        <If when={affectedWorkflows().length > 0}>
          <View
            testID={`${prefix()}-affected-workflows`}
            style={{ flexDirection: "row", alignItems: "center", flexWrap: "wrap", gap: 6 }}
          >
            <Text style={{ fontSize: 12, fontWeight: "600", color: colors.muted }}>
              {L("Affected workflows", "影响工作流")}
            </Text>
            <Each of={affectedWorkflows()} key={(wf) => wf}>
              {(wf) => <Badge size="sm" variant="neutral" label={wf()} />}
            </Each>
          </View>
        </If>

        {/* L1 / L2 / L3 Verification Tiers */}
        <If when={Boolean(v())}>
          <View style={{ gap: 6 }}>
            {/* L1 Static & Call Graph */}
            <View
              testID={`${prefix()}-l1`}
              style={{
                paddingHorizontal: 10,
                paddingVertical: 8,
                borderRadius: corner.item,
                borderCurve: "continuous",
                borderWidth: 1,
                borderColor: v()!.l1_passed ? cardEdge() : alpha(colors.danger, 0.35),
                backgroundColor: v()!.l1_passed ? colors.surface : tints.danger,
                gap: 4,
              }}
            >
              <View style={{ flexDirection: "row", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                <Indicator status={v()!.l1_passed ? "done" : "error"} />
                <Text style={{ fontSize: 12.5, fontWeight: "600", color: colors.text }}>
                  {L("L1 Static & Call Graph", "L1 静态与调用图校验")}
                </Text>
                <Badge
                  size="sm"
                  variant={v()!.l1_passed ? "info" : "danger"}
                  label={v()!.l1_passed ? L("Pass", "通过") : L("Fail", "失败")}
                />
                <If when={v()!.l1_warnings.length > 0}>
                  <Badge
                    size="sm"
                    variant="warn"
                    label={L(
                      `${v()!.l1_warnings.length} warning(s)`,
                      `${v()!.l1_warnings.length} 条警告`,
                    )}
                  />
                </If>
              </View>
              <If when={v()!.l1_errors.length > 0}>
                <Each of={v()!.l1_errors} key={(err, i) => `l1e-${i}-${err}`}>
                  {(err) => (
                    <Text style={{ fontSize: 12, fontFamily: mono, color: colors.danger }}>
                      {err()}
                    </Text>
                  )}
                </Each>
              </If>
              <If when={v()!.l1_warnings.length > 0}>
                <Each of={v()!.l1_warnings} key={(w, i) => `l1w-${i}-${w}`}>
                  {(w) => (
                    <Text style={{ fontSize: 12, color: colors.warn }}>{w()}</Text>
                  )}
                </Each>
              </If>
            </View>

            {/* L2 Tests & Evals */}
            <View
              testID={`${prefix()}-l2`}
              style={{
                paddingHorizontal: 10,
                paddingVertical: 8,
                borderRadius: corner.item,
                borderCurve: "continuous",
                borderWidth: 1,
                borderColor: v()!.l2_passed ? cardEdge() : alpha(colors.danger, 0.35),
                backgroundColor: v()!.l2_passed ? colors.surface : tints.danger,
                gap: 4,
              }}
            >
              <View style={{ flexDirection: "row", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                <Indicator status={v()!.l2_passed ? "done" : "error"} />
                <Text style={{ fontSize: 12.5, fontWeight: "600", color: colors.text }}>
                  {L("L2 Regression Suites", "L2 测试与评测回归")}
                </Text>
                <Badge
                  size="sm"
                  variant={v()!.l2_passed ? "info" : "danger"}
                  label={v()!.l2_passed ? L("Pass", "通过") : L("Fail", "失败")}
                />
                <If when={Boolean(l2Text())}>
                  <Text style={{ fontSize: 12, color: colors.muted }}>{l2Text()!}</Text>
                </If>
              </View>
              <If when={v()!.l2_eval_regressions.length > 0}>
                <Each of={v()!.l2_eval_regressions} key={(reg, i) => `l2r-${i}-${reg}`}>
                  {(reg) => (
                    <Text style={{ fontSize: 12, color: colors.danger }}>
                      {L(`Eval regression: ${reg()}`, `评测回归：${reg()}`)}
                    </Text>
                  )}
                </Each>
              </If>
            </View>

            {/* L3 Sandboxed Live Trial */}
            <View
              testID={`${prefix()}-l3`}
              style={{
                paddingHorizontal: 10,
                paddingVertical: 8,
                borderRadius: corner.item,
                borderCurve: "continuous",
                borderWidth: 1,
                borderColor: v()!.l3_passed ? cardEdge() : alpha(colors.danger, 0.35),
                backgroundColor: v()!.l3_passed ? colors.surface : tints.danger,
                gap: 6,
              }}
            >
              <View style={{ flexDirection: "row", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                <Indicator
                  status={
                    v()!.l3_skipped_reason
                      ? "waiting"
                      : v()!.l3_passed
                        ? "done"
                        : "error"
                  }
                />
                <Text style={{ fontSize: 12.5, fontWeight: "600", color: colors.text }}>
                  {L("L3 Sandboxed Trial", "L3 沙盒试跑")}
                </Text>
                <Badge
                  size="sm"
                  variant={v()!.l3_passed ? "info" : "danger"}
                  label={l3StatusLabel()}
                />
              </View>

              <If when={Boolean(v()!.l3_trial_error)}>
                <Text style={{ fontSize: 12, fontFamily: mono, color: colors.danger }}>
                  {v()!.l3_trial_error!}
                </Text>
              </If>

              <If when={missingFields().length > 0}>
                <Text style={{ fontSize: 12, color: colors.warn }}>
                  {L(
                    `Missing trial input fields: ${missingFields().join(", ")}`,
                    `缺少试跑输入字段：${missingFields().join("、")}`,
                  )}
                </Text>
              </If>

              <If when={l3Intercepted().length > 0}>
                <View
                  testID={`${prefix()}-l3-intercepted`}
                  style={{
                    padding: 8,
                    borderRadius: corner.badge,
                    backgroundColor: tints.info,
                    gap: 4,
                  }}
                >
                  <Text style={{ fontSize: 11.5, fontWeight: "600", color: colors.info }}>
                    {L("Intercepted side effects during trial", "试跑中已拦截的副作用调用")}
                  </Text>
                  <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 4 }}>
                    <Each of={l3Intercepted()} key={(item, i) => `l3i-${i}-${item}`}>
                      {(item) => <Badge size="sm" variant="neutral" label={item()} />}
                    </Each>
                  </View>
                </View>
              </If>
            </View>
          </View>
        </If>

        {/* Prominent warning if unexecuted side-effect scripts exist */}
        <If when={unexecutedScripts().length > 0}>
          <View
            testID={`${prefix()}-unexecuted-scripts-warning`}
            style={{
              padding: 10,
              borderRadius: corner.item,
              borderCurve: "continuous",
              borderWidth: 1,
              borderColor: alpha(colors.warn, 0.45),
              backgroundColor: tints.warn,
              gap: 6,
            }}
          >
            <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
              <Icon name="alert" size={14} tint={colors.warn} />
              <Badge
                size="sm"
                variant="warn"
                label={L("Unexecuted side-effect scripts", "未执行的副作用脚本变更")}
              />
            </View>
            <Text style={{ fontSize: 12, lineHeight: 17, color: colors.text }}>
              {L(
                "These modified side-effect scripts were intercepted during L3 trial and did not execute for real. Inspect their diff carefully before switching live.",
                "以下副作用脚本变更在沙盒试跑中被拦截而未真实执行，请在切换上线前仔细审查代码差异。",
              )}
            </Text>
            <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 4 }}>
              <Each of={unexecutedScripts()} key={(p) => p}>
                {(scriptPath) => (
                  <Text
                    style={{
                      fontFamily: mono,
                      fontSize: 11.5,
                      color: colors.warn,
                      paddingHorizontal: 6,
                      paddingVertical: 2,
                      borderRadius: corner.key,
                      backgroundColor: alpha(colors.warn, 0.14),
                    }}
                  >
                    {scriptPath()}
                  </Text>
                )}
              </Each>
            </View>
          </View>
        </If>
      </View>
    </If>
  );
}

/** Collapsible multi-file diff list supporting `added` / `modified` / `deleted` and `unified_diff`. */
export function CandidateDiffList(props: {
  diffs: CandidateFileDiff[];
  defaultExpandLimit?: number;
  testIDPrefix?: string;
}) {
  const prefix = () => props.testIDPrefix ?? "candidate-diff";
  const expandLimit = () => props.defaultExpandLimit ?? 3;
  const openMap = signal<Record<string, boolean>>({});

  const isDiffOpen = (path: string, idx: number): boolean => {
    const map = openMap();
    if (path in map) return map[path];
    return idx < expandLimit();
  };

  const toggleDiff = (path: string, idx: number) => {
    const current = isDiffOpen(path, idx);
    openMap.update((prev) => ({ ...prev, [path]: !current }));
  };

  const allExpanded = () =>
    props.diffs.length > 0 && props.diffs.every((d, i) => isDiffOpen(d.path, i));

  const toggleAll = () => {
    const nextVal = !allExpanded();
    const nextMap: Record<string, boolean> = {};
    for (const d of props.diffs) {
      nextMap[d.path] = nextVal;
    }
    openMap.set(nextMap);
  };

  return (
    <View testID={`${prefix()}-list`} style={{ gap: 8 }}>
      <View
        style={{
          flexDirection: "row",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 8,
        }}
      >
        <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
          <Text style={{ fontSize: 12.5, fontWeight: "600", color: colors.muted }}>
            {L("Changed files", "变更文件")}
          </Text>
          <Badge size="sm" variant="neutral" label={String(props.diffs.length)} />
        </View>
        <If when={props.diffs.length > 1}>
          <Button
            size="sm"
            variant="ghost"
            label={allExpanded() ? L("Collapse all", "全部收起") : L("Expand all", "全部展开")}
            testID={`${prefix()}-toggle-all-btn`}
            onPress={toggleAll}
          />
        </If>
      </View>

      <If
        when={props.diffs.length > 0}
        else={
          <Text style={{ fontSize: 12.5, color: colors.faint }}>
            {L("No file changes recorded.", "未记录文件变更。")}
          </Text>
        }
      >
        <View style={{ gap: 6 }}>
          <Each of={props.diffs} key={(d) => d.path}>
            {(diff, idx) => {
              const expanded = () => isDiffOpen(diff().path, idx());
              const stats = () => fileDiffStats(diff());
              return (
                <View
                  testID={`${prefix()}-file-${idx()}`}
                  style={{
                    borderRadius: corner.field,
                    borderCurve: "continuous",
                    borderWidth: 1,
                    borderColor: cardEdge(),
                    backgroundColor: colors.surface,
                    overflow: "hidden",
                  }}
                >
                  <DisclosureButton
                    expanded={expanded()}
                    testID={`${prefix()}-toggle-${idx()}`}
                    accessibilityLabel={`${diff().path} (${localizeFileChangeKind(diff().kind)})`}
                    onPress={() => toggleDiff(diff().path, idx())}
                    hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover / 2) }}
                    style={{
                      minHeight: 36,
                      flexDirection: "row",
                      alignItems: "center",
                      gap: 8,
                      paddingHorizontal: 10,
                      paddingVertical: 6,
                      transitionProperty: reduceMotion() ? "none" : "background-color",
                      transitionDuration: duration.quick,
                    }}
                  >
                    <>
                      <View
                        style={{
                          transform: [{ rotate: expanded() ? "90deg" : "0deg" }],
                          transitionProperty: reduceMotion() ? "none" : "transform",
                          transitionDuration: reduceMotion() ? 0 : duration.settle,
                          transitionTimingFunction: reduceMotion()
                            ? "ease-out"
                            : springTiming(spring.control),
                        }}
                      >
                        <Icon name="chevron" size={13} tint={colors.faint} />
                      </View>
                      <Badge
                        size="sm"
                        variant={fileChangeBadgeVariant(diff().kind)}
                        label={localizeFileChangeKind(diff().kind)}
                      />
                      <Text
                        style={{
                          flex: 1,
                          minWidth: 0,
                          fontFamily: mono,
                          fontSize: 12.5,
                          color: colors.text,
                          numberOfLines: 1,
                        }}
                      >
                        {diff().path}
                      </Text>
                      <If when={diff().is_side_effect_script}>
                        <Badge
                          size="sm"
                          variant="warn"
                          label={L("Side-effect", "副作用脚本")}
                        />
                      </If>
                      <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                        <If when={stats().added > 0}>
                          <Text
                            style={{
                              fontFamily: mono,
                              fontSize: 11.5,
                              fontWeight: "600",
                              color: colors.up,
                              fontVariant: ["tabular-nums"],
                            }}
                          >
                            {`+${stats().added}`}
                          </Text>
                        </If>
                        <If when={stats().deleted > 0}>
                          <Text
                            style={{
                              fontFamily: mono,
                              fontSize: 11.5,
                              fontWeight: "600",
                              color: colors.danger,
                              fontVariant: ["tabular-nums"],
                            }}
                          >
                            {`-${stats().deleted}`}
                          </Text>
                        </If>
                      </View>
                    </>
                  </DisclosureButton>
                  <Collapsible
                    open={expanded()}
                    content={
                      <View
                        testID={`${prefix()}-body-${idx()}`}
                        style={{
                          paddingHorizontal: 10,
                          paddingBottom: 10,
                          paddingTop: 4,
                          borderTopWidth: 1,
                          borderTopColor: cardEdge(),
                        }}
                      >
                        <UnifiedDiffBlock
                          filePath={diff().path}
                          oldValue={diff().before}
                          newValue={diff().after}
                          patch={diff().unified_diff}
                          language={inferDiffLanguage(diff().path)}
                          testID={`${prefix()}-view-${idx()}`}
                        />
                      </View>
                    }
                  />
                </View>
              );
            }}
          </Each>
        </View>
      </If>
    </View>
  );
}

/** Combined candidate promotion review block rendered inside `candidate.promote` ApprovalCard. */
export function CandidatePromoteReviewBlock(props: {
  args: unknown;
  testIDPrefix?: string;
}) {
  const parsed = () => extractPromoteReviewArgs(props.args);
  const prefix = () => props.testIDPrefix ?? "candidate-promote";

  return (
    <View testID={`${prefix()}-review`} style={{ gap: 12 }}>
      <If when={Boolean(parsed().summary || parsed().targetWorkflow || parsed().candidateId)}>
        <View style={{ gap: 4 }}>
          <View style={{ flexDirection: "row", alignItems: "center", flexWrap: "wrap", gap: 6 }}>
            <If when={Boolean(parsed().targetWorkflow)}>
              <Badge size="sm" variant="info" label={parsed().targetWorkflow!} />
            </If>
            <If when={Boolean(parsed().candidateId)}>
              <Badge size="sm" variant="neutral" label={parsed().candidateId!} />
            </If>
          </View>
          <If when={Boolean(parsed().summary)}>
            <Text style={{ fontSize: 13, lineHeight: 19, color: colors.text }}>
              {parsed().summary!}
            </Text>
          </If>
        </View>
      </If>

      <CandidateVerificationSummary
        verification={parsed().verification}
        targetWorkflow={parsed().targetWorkflow}
        extraUnexecutedScripts={parsed().unexecutedSideEffectScripts}
        testIDPrefix={`${prefix()}-verify`}
      />

      <CandidateDiffList diffs={parsed().diffs} testIDPrefix={`${prefix()}-diff`} />
    </View>
  );
}
