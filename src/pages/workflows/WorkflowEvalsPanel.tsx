import { effect, signal, Text, View } from "nsh";
import { L } from "../../lib/i18n";
import { formatLocalClock } from "../../lib/time";
import {
  getActiveWorkspaceId,
  getEvalRunsForWorkflow,
  getModels,
  getWorkspaceEvalDiagnostics,
  getWorkspaceEvalSuites,
  isEvalsRunning,
  openEvolveDialog,
  refreshEvalResults,
  runWorkflowEvals,
} from "../../store/appStore";
import type {
  EvalFileDiagnostic,
  EvalRunSummary,
  EvalSuiteSummary,
} from "../../store/types";
import {
  Accordion,
  AccordionItem,
  AccordionPanel,
  AccordionTrigger,
  Badge,
  Button,
  cardEdge,
  colors,
  corner,
  Empty,
  Meter,
  mono,
  pushToast,
  SelectField,
  tints,
  tracking,
} from "../../ui";
import { WorkflowEvalCaseDetail } from "./WorkflowEvalCaseDetail";
import {
  buildEvalCaseRows,
  evalAssertionLabel,
  evalDiffBadgeSpec,
  formatInputPreview,
} from "./workflowEvalHelpers";

export { buildEvalCaseRows, evalAssertionLabel, evalDiffBadgeSpec };

export interface WorkflowEvalsPanelProps {
  workflowName: string;
  fileStem?: string;
  suiteOverride?: EvalSuiteSummary | null;
  runsOverride?: EvalRunSummary[];
  diagnosticsOverride?: EvalFileDiagnostic[];
  onRunEvalCaseOverride?: (caseId?: string, model?: string) => Promise<void> | void;
}

/** Evals workbench tab: suite cases, Run Evals button, pass rate, diff badges, and breakdowns. */
export function WorkflowEvalsPanel(props: WorkflowEvalsPanelProps) {
  const selectedRunId = signal<string>("");
  const modelOverride = signal<string>("__default__");
  const expandedCases = signal<string[]>([]);
  const runningCaseId = signal<string | null>(null);
  let lastFetchedKey = "";

  const activeSuite = (): EvalSuiteSummary | null => {
    if (props.suiteOverride !== undefined) return props.suiteOverride;
    const wf = props.workflowName;
    const stem = props.fileStem ?? wf;
    return (
      getWorkspaceEvalSuites().find(
        (s) => s.workflow === wf || (stem && s.file_name === `${stem}.eval.yaml`),
      ) ?? null
    );
  };

  const runs = (): EvalRunSummary[] => {
    if (props.runsOverride !== undefined) return props.runsOverride;
    const suiteWf = activeSuite()?.workflow ?? props.workflowName;
    const hist = getEvalRunsForWorkflow(suiteWf);
    if (hist.length > 0) return hist;
    const latest = activeSuite()?.latest_run;
    return latest ? [latest] : [];
  };

  const activeRun = (): EvalRunSummary | null => {
    const list = runs();
    if (list.length === 0) return null;
    const picked = selectedRunId();
    return (picked ? list.find((r) => r.id === picked) : null) ?? list[0];
  };

  const suiteDiagnostics = (): EvalFileDiagnostic[] => {
    if (props.diagnosticsOverride !== undefined) return props.diagnosticsOverride;
    const wf = props.workflowName;
    const stem = props.fileStem ?? wf;
    const targetFile = activeSuite()?.file_name ?? (stem ? `${stem}.eval.yaml` : `${wf}.eval.yaml`);
    return getWorkspaceEvalDiagnostics().filter((d) => d.file_name === targetFile);
  };

  effect(() => {
    if (props.runsOverride !== undefined) return;
    const suiteWf = activeSuite()?.workflow ?? props.workflowName;
    const wsId = getActiveWorkspaceId();
    if (!suiteWf || !wsId) return;
    const key = `${wsId}:${suiteWf}`;
    if (key === lastFetchedKey) return;
    lastFetchedKey = key;
    selectedRunId.set("");
    void refreshEvalResults(suiteWf, 20, wsId);
  });

  const handleRun = async (caseId?: string) => {
    const wf = activeSuite()?.workflow ?? props.workflowName;
    if (!wf || isEvalsRunning()) return;
    runningCaseId.set(caseId ?? null);
    try {
      const modelVal = modelOverride();
      const effectiveModel = modelVal && modelVal !== "__default__" ? modelVal : undefined;
      if (props.onRunEvalCaseOverride) {
        await props.onRunEvalCaseOverride(caseId, effectiveModel);
        return;
      }
      const summary = await runWorkflowEvals({
        workspaceId: getActiveWorkspaceId(),
        workflow: wf,
        caseId,
        model: effectiveModel,
      });
      if (summary.runs.length > 0) {
        selectedRunId.set(summary.runs[0].id);
        const failIds = summary.runs[0].cases
          .filter((c) => !c.passed || c.diff_status === "regression")
          .map((c) => c.case_id);
        if (failIds.length > 0) expandedCases.set(failIds);
      }
    } catch (err) {
      pushToast({
        title: L("Failed to run evals", "运行评测失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      runningCaseId.set(null);
    }
  };

  const modelOptions = () => [
    { value: "__default__", title: L("Suite default model", "评测集默认模型") },
    ...getModels()
      .filter((m) => (m.kind ?? "chat") === "chat")
      .map((m) => ({ value: m.name, title: m.name })),
  ];

  const runHistoryOptions = () =>
    runs().map((r, idx) => ({
      value: r.id,
      title: `${idx === 0 ? L("Latest", "最新") : formatLocalClock(r.created_at, true)} · ${r.passed}/${r.total_cases}`,
    }));

  const regressionCount = () =>
    activeRun()?.cases.filter((c) => c.diff_status === "regression").length ?? 0;

  const fixedCount = () =>
    activeRun()?.cases.filter((c) => c.diff_status === "fixed").length ?? 0;

  const passRatePct = () => {
    const r = activeRun();
    if (!r || r.total_cases === 0) return 0;
    return Math.round((r.passed / r.total_cases) * 100);
  };

  const rows = () => buildEvalCaseRows(activeSuite(), activeRun());

  const firstFailedEvalCase = () =>
    activeRun()?.cases.find((c) => !c.passed) ?? null;

  const handleEvolveFromEvals = () => {
    const wf = activeSuite()?.workflow ?? props.workflowName;
    const failedCase = firstFailedEvalCase();
    const failureText = failedCase?.failures?.join("; ") || "";
    const judgeReason = failedCase?.judge?.reason || "";
    const detailText = [failureText, judgeReason].filter(Boolean).join(" — ");
    openEvolveDialog({
      workspaceId: getActiveWorkspaceId(),
      workflowName: wf,
      seedRunId: failedCase?.trace_id ?? undefined,
      requirement: failedCase
        ? L(
            `Fix eval failure on case "${failedCase.case_id}"${detailText ? `: ${detailText}` : ""}`,
            `修复评测用例「${failedCase.case_id}」失败问题${detailText ? `：${detailText}` : ""}`,
          )
        : "",
    });
  };

  return (
    <View testID="wf-evals-panel" style={{ gap: 12 }}>
      <View
        style={{
          flexDirection: "row",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 8,
          flexWrap: "wrap",
        }}
      >
        <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
          <Text style={{ fontSize: 13.5, fontWeight: "600", color: colors.text }}>
            {L("Eval suite", "评测集")}
          </Text>
          <Text style={{ fontSize: 11.5, color: colors.faint, fontFamily: mono }}>
            {activeSuite()
              ? `workflows/${activeSuite()!.file_name}`
              : `workflows/${props.fileStem ?? props.workflowName}.eval.yaml`}
          </Text>
        </View>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
          <If when={Boolean(firstFailedEvalCase())}>
            <Button
              size="sm"
              variant="outline"
              icon="sparkles"
              testID="wf-eval-evolve-btn"
              label={L("Evolve Fix", "优化修复")}
              onPress={handleEvolveFromEvals}
            />
          </If>
          <Button
            size="sm"
            variant="primary"
            icon="play"
            testID="wf-run-evals-btn"
            accessibilityLabel={L("Run Evals", "运行评测")}
            label={
              isEvalsRunning() && !runningCaseId()
                ? L("Running…", "运行中…")
                : L("Run Evals", "运行评测")
            }
            loading={isEvalsRunning() && !runningCaseId()}
            disabled={!activeSuite() || isEvalsRunning()}
            onPress={() => void handleRun()}
          />
        </View>
      </View>

      <If when={Boolean(activeSuite()) && getModels().length > 0}>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
          <Text style={{ fontSize: 11.5, color: colors.muted }}>{L("Model", "模型")}</Text>
          <View style={{ flex: 1, minWidth: 0 }}>
            <SelectField
              size="sm"
              testID="wf-eval-model-select"
              accessibilityLabel={L("Eval model override", "评测模型覆盖")}
              value={modelOverride()}
              items={modelOptions()}
              onChange={(v) => modelOverride.set(v ?? "__default__")}
            />
          </View>
        </View>
      </If>

      <If when={suiteDiagnostics().length > 0}>
        <View
          testID="wf-eval-diagnostics"
          style={{
            padding: 10,
            borderRadius: corner.item,
            borderWidth: 1,
            borderColor: colors.danger,
            backgroundColor: tints.danger,
            gap: 4,
          }}
        >
          <Each of={suiteDiagnostics()} key={(d, i) => `${d.code}-${i}`}>
            {(diag) => (
              <Text style={{ fontSize: 12, color: colors.danger, fontFamily: mono }}>
                {`[${diag().code}] ${diag().message}`}
              </Text>
            )}
          </Each>
        </View>
      </If>

      <If when={!activeSuite() && suiteDiagnostics().length === 0 && runs().length === 0}>
        <Empty
          icon="scale"
          title={L("No eval suite found", "未找到评测集")}
          description={L(
            "Create workflows/<name>.eval.yaml or click Add to Eval Suite from Chat or Knowledge Gaps.",
            "创建 workflows/<name>.eval.yaml，或从“对话”轮次与“知识缺口”一键加入评测集。",
          )}
        />
      </If>

      <If when={Boolean(activeRun())}>
        <View
          testID="wf-eval-summary"
          style={{
            padding: 12,
            borderRadius: corner.field,
            borderCurve: "continuous",
            borderWidth: 1,
            borderColor: cardEdge(),
            backgroundColor: colors.surface,
            gap: 10,
          }}
        >
          <View
            style={{
              flexDirection: "row",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 8,
              flexWrap: "wrap",
            }}
          >
            <View style={{ flexDirection: "row", alignItems: "baseline", gap: 6 }}>
              <Text
                testID="wf-eval-pass-rate"
                style={{
                  fontSize: 20,
                  lineHeight: 26,
                  letterSpacing: tracking.display,
                  fontWeight: "600",
                  color: activeRun()!.failed > 0 ? colors.danger : colors.info,
                  fontVariant: ["tabular-nums"],
                }}
              >
                {`${passRatePct()}%`}
              </Text>
              <Text style={{ fontSize: 12, color: colors.muted, fontVariant: ["tabular-nums"] }}>
                {L(
                  `${activeRun()!.passed}/${activeRun()!.total_cases} passed`,
                  `${activeRun()!.passed}/${activeRun()!.total_cases} 通过`,
                )}
              </Text>
            </View>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
              <If when={regressionCount() > 0}>
                <Badge
                  size="sm"
                  variant="danger"
                  label={L(`${regressionCount()} regression`, `${regressionCount()} 项回归`)}
                />
              </If>
              <If when={fixedCount() > 0}>
                <Badge
                  size="sm"
                  variant="info"
                  label={L(`${fixedCount()} fixed`, `${fixedCount()} 项修复`)}
                />
              </If>
              <If when={Boolean(activeRun()!.judge_model)}>
                <Badge size="sm" variant="neutral" label={activeRun()!.judge_model!} />
              </If>
            </View>
          </View>

          <Meter
            value={activeRun()!.total_cases > 0 ? activeRun()!.passed / activeRun()!.total_cases : 0}
            tone={activeRun()!.failed > 0 ? "danger" : "info"}
            accessibilityLabel={L("Eval pass rate", "评测通过率")}
          />

          <View
            style={{
              flexDirection: "row",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 8,
            }}
          >
            <Text style={{ fontSize: 11.5, color: colors.faint, fontVariant: ["tabular-nums"] }}>
              {`${activeRun()!.duration_ms}ms · ${activeRun()!.total_tokens} tok`}
            </Text>
            <If when={runs().length > 1}>
              <View style={{ width: 168 }}>
                <SelectField
                  size="sm"
                  testID="wf-eval-history-select"
                  accessibilityLabel={L("Eval run history", "评测历史记录")}
                  value={activeRun()!.id}
                  items={runHistoryOptions()}
                  onChange={(id) => {
                    if (id) selectedRunId.set(id);
                  }}
                />
              </View>
            </If>
          </View>
        </View>
      </If>

      <If when={rows().length > 0}>
        <Accordion
          multiple
          variant="card"
          value={expandedCases()}
          onValueChange={(next) => expandedCases.set(next)}
          testID="wf-eval-cases-accordion"
          accessibilityLabel={L("Eval cases breakdown", "评测用例详情")}
        >
          <Each of={rows()} key={(row) => row.caseId}>
            {(row, idx) => {
              const res = () => row().result;
              const diff = () => (res() ? evalDiffBadgeSpec(res()!.diff_status) : null);
              return (
                <AccordionItem value={row().caseId} first={idx() === 0}>
                  <AccordionTrigger
                    testID={`wf-eval-case-trigger-${row().caseId}`}
                    accessibilityLabel={`${row().caseId} ${res() ? (res()!.passed ? "passed" : "failed") : "not run"}`}
                    title={row().caseId}
                    subtitle={
                      row().spec
                        ? formatInputPreview(row().spec!.input)
                        : res()
                          ? `${res()!.duration_ms}ms · ${res()!.total_tokens} tok`
                          : undefined
                    }
                    badge={
                      <View style={{ flexDirection: "row", alignItems: "center", gap: 4 }}>
                        <If when={Boolean(diff())}>
                          <Badge size="sm" variant={diff()!.variant} label={diff()!.label} />
                        </If>
                        <Badge
                          size="sm"
                          variant={res() ? (res()!.passed ? "info" : "danger") : "neutral"}
                          label={
                            res()
                              ? res()!.passed
                                ? L("Passed", "通过")
                                : L("Failed", "失败")
                              : L("Not run", "未运行")
                          }
                        />
                      </View>
                    }
                  />
                  <AccordionPanel testID={`wf-eval-case-panel-${row().caseId}`}>
                    <WorkflowEvalCaseDetail
                      caseId={row().caseId}
                      spec={row().spec}
                      result={res()}
                      runningThisCase={runningCaseId() === row().caseId}
                      evalsBusy={isEvalsRunning()}
                      onRunCase={(cid) => void handleRun(cid)}
                    />
                  </AccordionPanel>
                </AccordionItem>
              );
            }}
          </Each>
        </Accordion>
      </If>
    </View>
  );
}
