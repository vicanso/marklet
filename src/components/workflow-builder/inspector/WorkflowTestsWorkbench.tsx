import { effect, signal, Text, View } from "nsh";
import { L } from "../../../lib/i18n";
import { useWorkbenchStore } from "../../../store/workbenchStore";
import type {
  TestCaseResult,
  WorkflowTestCaseSummary,
  WorkflowTestSuiteSummary,
} from "../../../store/types";
import {
  alpha,
  Badge,
  Button,
  colors,
  corner,
  DisclosureButton,
  Empty,
  fill,
  mono,
  Separator,
  tints,
} from "../../../ui";

export interface WorkflowTestsWorkbenchProps {
  highlightedCaseName?: string | null;
  onDismissHighlight?: () => void;
  onRunTests: (wfName: string, wsId: string) => void;
}

export function WorkflowTestsWorkbench(props: WorkflowTestsWorkbenchProps) {
  const store = useWorkbenchStore();
  const expandedKeys = signal<Record<string, boolean>>({});
  let lastHighlighted: string | null = null;

  const currentWfCanonicalName = () =>
    store.workflows.selectedWorkflow()?.parsed?.name || store.workflows.selectedWorkflowName() || "";

  const currentTestSuite = (): WorkflowTestSuiteSummary | null => {
    const selected = store.workflows.selectedWorkflowName();
    const canonical = currentWfCanonicalName();
    const fileStem = store.workflows.selectedWorkflow()?.file_name?.replace(/\.md$/, "");
    return (
      store.quality.testSuites().find(
        (s) =>
          (canonical && s.workflow === canonical) ||
          (selected && s.workflow === selected) ||
          (fileStem && s.file_name === `${fileStem}.test.yaml`),
      ) ?? null
    );
  };

  const directTestCases = (): WorkflowTestCaseSummary[] => currentTestSuite()?.cases ?? [];

  const lookupCaseResult = (wfName: string, caseName: string): TestCaseResult | undefined =>
    store.quality.testResultsByKey()[`${wfName}::${caseName}`];

  const callerTestResults = (): TestCaseResult[] => {
    const summary = store.quality.lastTestRunSummary();
    const canonical = currentWfCanonicalName();
    const selected = store.workflows.selectedWorkflowName();
    if (!summary || (!canonical && !selected)) return [];
    return summary.results.filter(
      (r) => r.workflow !== canonical && r.workflow !== selected,
    );
  };

  effect(() => {
    const hl = props.highlightedCaseName ?? null;
    if (!hl || hl === lastHighlighted) return;
    lastHighlighted = hl;
    const suiteWf = currentTestSuite()?.workflow || currentWfCanonicalName();
    const rowKey = `${suiteWf}::${hl}`;
    expandedKeys.update((prev) => ({ ...prev, [rowKey]: true }));
  });

  const toggleRowExpanded = (key: string) => {
    expandedKeys.update((prev) => ({ ...prev, [key]: !prev[key] }));
  };

  return (
    <View testID="wf-tests-panel" style={{ gap: 14 }}>
      <View
        style={{
          flexDirection: "row",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 12,
        }}
      >
        <View style={{ gap: 2 }}>
          <Text style={{ fontSize: 16, fontWeight: "600", color: colors.text }}>
            {L("Sealed tests", "密封测试")}
          </Text>
          <Text style={{ fontSize: 12.5, color: colors.muted }}>
            {currentTestSuite()?.file_name ??
              `${currentWfCanonicalName() || "workflow"}.test.yaml`}
          </Text>
        </View>
        <Button
          size="sm"
          variant="primary"
          icon="play"
          label={L("Run tests", "运行测试")}
          loading={store.quality.isTestsRunning()}
          disabled={!store.workflows.selectedWorkflowName()}
          testID="wf-run-tests-btn"
          onPress={() => {
            const target = currentWfCanonicalName();
            if (target) props.onRunTests(target, store.workspaces.activeWorkspaceId());
          }}
        />
      </View>

      <If when={Boolean(props.highlightedCaseName)}>
        <View
          testID="wf-tests-highlighted-banner"
          style={{
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 10,
            paddingHorizontal: 12,
            paddingVertical: 8,
            borderRadius: corner.item,
            borderWidth: 1,
            borderColor: alpha(colors.info, 0.3),
            backgroundColor: tints.info,
          }}
        >
          <Text style={{ fontSize: 12.5, color: colors.info, flex: 1 }}>
            {L(
              `Saved new test case: ${props.highlightedCaseName}`,
              `已保存新测试用例：${props.highlightedCaseName}`,
            )}
          </Text>
          <If when={Boolean(props.onDismissHighlight)}>
            <Button
              size="sm"
              variant="ghost"
              label={L("Dismiss", "知道了")}
              onPress={() => props.onDismissHighlight?.()}
            />
          </If>
        </View>
      </If>

      <If
        when={store.quality.testDiagnostics().some(
          (d) =>
            d.severity === "error" &&
            currentTestSuite()?.file_name === d.file_name,
        )}
      >
        <View
          testID="wf-tests-diagnostics"
          style={{
            padding: 10,
            gap: 4,
            borderRadius: corner.item,
            backgroundColor: tints.danger,
            borderWidth: 1,
            borderColor: alpha(colors.danger, 0.3),
          }}
        >
          <Each
            of={store.quality.testDiagnostics().filter(
              (d) =>
                d.severity === "error" &&
                currentTestSuite()?.file_name === d.file_name,
            )}
            key={(d, i) => `${d.code}:${i}`}
          >
            {(d) => (
              <Text style={{ fontSize: 12, color: colors.danger }}>
                {`[${d().code}] ${d().message}`}
              </Text>
            )}
          </Each>
        </View>
      </If>

      <If
        when={directTestCases().length > 0}
        else={
          <Empty
            icon="check"
            title={L("No test cases yet", "暂无测试用例")}
            description={L(
              'Run this workflow in Debug mode and click "Save as Test" to create a regression test.',
              "在右侧「调试」面板运行一次后，点击「存为测试」即可生成回放测试。",
            )}
          />
        }
      >
        <View style={{ gap: 8 }}>
          <Each of={directTestCases()} key={(c) => c.name}>
            {(c) => {
              const suiteWf = () => currentTestSuite()?.workflow || currentWfCanonicalName();
              const res = () =>
                lookupCaseResult(suiteWf(), c().name) ??
                lookupCaseResult(currentWfCanonicalName(), c().name);
              const rowKey = () => `${suiteWf()}::${c().name}`;
              const expanded = () => Boolean(expandedKeys()[rowKey()]);
              const isHighlighted = () =>
                Boolean(props.highlightedCaseName && props.highlightedCaseName === c().name);

              return (
                <View
                  testID={`wf-test-case-${c().name}`}
                  style={{
                    borderRadius: corner.item,
                    borderWidth: 1,
                    borderColor: isHighlighted() ? colors.accent : colors.border,
                    backgroundColor: isHighlighted()
                      ? alpha(colors.accent, 0.06)
                      : colors.surface,
                    overflow: "hidden",
                  }}
                >
                  <DisclosureButton
                    testID={`wf-test-case-btn-${c().name}`}
                    expanded={expanded()}
                    accessibilityLabel={c().name}
                    onPress={() => toggleRowExpanded(rowKey())}
                    hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover / 2) }}
                    style={{
                      flexDirection: "row",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 10,
                      paddingHorizontal: 12,
                      paddingVertical: 10,
                    }}
                  >
                    <View style={{ flex: 1, gap: 2 }}>
                      <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                        <Text style={{ fontSize: 13, fontWeight: "600", color: colors.text }}>
                          {c().name}
                        </Text>
                        <If when={isHighlighted()}>
                          <Badge size="sm" variant="accent" label={L("New", "新增")} />
                        </If>
                      </View>
                      <If when={Boolean(res())}>
                        <Text style={{ fontSize: 11.5, color: colors.faint }}>
                          {`${res()!.duration_ms}ms`}
                        </Text>
                      </If>
                    </View>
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
                  </DisclosureButton>
                  <If when={Boolean(res() && !res()!.passed && expanded())}>
                    <View
                      testID={`wf-test-case-failures-${c().name}`}
                      style={{
                        paddingHorizontal: 12,
                        paddingVertical: 10,
                        gap: 4,
                        borderTopWidth: 1,
                        borderColor: colors.border,
                        backgroundColor: tints.danger,
                      }}
                    >
                      <Each of={res()?.failures ?? []} key={(_f, idx) => String(idx)}>
                        {(msg) => (
                          <Text
                            style={{ fontSize: 11.5, color: colors.danger, fontFamily: mono }}
                          >
                            {msg()}
                          </Text>
                        )}
                      </Each>
                    </View>
                  </If>
                </View>
              );
            }}
          </Each>
        </View>
      </If>

      <If when={callerTestResults().length > 0}>
        <Separator />
        <View testID="wf-caller-tests-section" style={{ gap: 8 }}>
          <Text style={{ fontSize: 12.5, fontWeight: "600", color: colors.muted }}>
            {L("Caller regression tests", "调用方回归测试")}
          </Text>
          <Each of={callerTestResults()} key={(r) => `${r.workflow}::${r.case}`}>
            {(r) => {
              const rowKey = () => `caller::${r().workflow}::${r().case}`;
              const expanded = () => Boolean(expandedKeys()[rowKey()]);
              return (
                <View
                  testID={`wf-caller-test-${r().workflow}`}
                  style={{
                    borderRadius: corner.item,
                    borderWidth: 1,
                    borderColor: colors.border,
                    backgroundColor: colors.surface,
                    overflow: "hidden",
                  }}
                >
                  <DisclosureButton
                    testID={`wf-caller-test-btn-${r().workflow}-${r().case}`}
                    expanded={expanded()}
                    accessibilityLabel={`${r().workflow} ${r().case}`}
                    onPress={() => toggleRowExpanded(rowKey())}
                    hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover / 2) }}
                    style={{
                      flexDirection: "row",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 8,
                      paddingHorizontal: 12,
                      paddingVertical: 9,
                    }}
                  >
                    <View style={{ flex: 1, gap: 2 }}>
                      <Text style={{ fontSize: 12.5, fontWeight: "500", color: colors.text }}>
                        {`${r().workflow} :: ${r().case}`}
                      </Text>
                      <Text style={{ fontSize: 11.5, color: colors.faint }}>
                        {`${r().duration_ms}ms`}
                      </Text>
                    </View>
                    <Badge
                      size="sm"
                      variant={r().passed ? "info" : "danger"}
                      label={r().passed ? L("Passed", "通过") : L("Failed", "失败")}
                    />
                  </DisclosureButton>
                  <If when={!r().passed && expanded()}>
                    <View
                      style={{
                        paddingHorizontal: 12,
                        paddingVertical: 9,
                        gap: 4,
                        borderTopWidth: 1,
                        borderColor: colors.border,
                        backgroundColor: tints.danger,
                      }}
                    >
                      <Each of={r().failures} key={(_f, idx) => String(idx)}>
                        {(msg) => (
                          <Text
                            style={{ fontSize: 11.5, color: colors.danger, fontFamily: mono }}
                          >
                            {msg()}
                          </Text>
                        )}
                      </Each>
                    </View>
                  </If>
                </View>
              );
            }}
          </Each>
        </View>
      </If>
    </View>
  );
}
