import { expect, test } from "nsh/test";
import { buildGapDocDefaults } from "../pages/overview/OverviewKnowledgeGapWriteModal";
import { buildEvalCaseRows, evalAssertionLabel, evalDiffBadgeSpec } from "../pages/workflows/WorkflowEvalsPanel";
import { getLangPref, localizeCandidateStatus, localizeEscalationKind, localizeFileChangeKind, localizeRevertMode, localizeRevisionKind, setLangPref } from "../lib/i18n";
import { localizeOriginKind } from "../lib/statusFormat";
import { parseUnifiedDiffStats } from "../ui";
import { extractEscalationReviewArgs, extractPromoteReviewArgs, inferDiffLanguage } from "../components/CandidateReviewSection";
import type { EvalRunSummary, EvalSuiteSummary } from "../store/types";

test("Phase 9B unit: eval case merger, diff badges, assertion labels, KB gap doc defaults, and eval run origin", () => {
  expect(evalDiffBadgeSpec("regression").variant).toBe("danger");
  expect(evalDiffBadgeSpec("fixed").variant).toBe("info");
  expect(evalDiffBadgeSpec("unchanged_fail").variant).toBe("warn");
  expect(evalDiffBadgeSpec("unchanged_pass").variant).toBe("neutral");
  expect(evalDiffBadgeSpec("new").variant).toBe("accent");

  expect(["Status", "状态"]).toContain(evalAssertionLabel("status"));
  expect(["Citations", "引用"]).toContain(evalAssertionLabel("citations_include"));
  expect(["SQL result", "SQL 结果"]).toContain(evalAssertionLabel("sql_result"));
  expect(["Side-effect args", "副作用参数"]).toContain(evalAssertionLabel("side_effect_args"));
  expect(["LLM Judge", "LLM 评审"]).toContain(evalAssertionLabel("judge"));

  expect(["Eval", "评测"]).toContain(localizeOriginKind("eval", { kind: "eval" }));

  const suite: EvalSuiteSummary = {
    workflow: "refund_qa",
    file_name: "refund_qa.eval.yaml",
    concurrency: 1,
    cases: [
      { id: "c1", input: { question: "q1" }, expect: { status: "completed" } },
      { id: "c2", input: { question: "q2" }, expect: { status: "completed" } },
    ],
  };
  const run: EvalRunSummary = {
    id: "r1",
    workspace_id: "ws1",
    workflow: "refund_qa",
    passed: 1,
    failed: 1,
    total_cases: 2,
    total_tokens: 120,
    duration_ms: 80,
    created_at: "2026-12-03T12:00:00Z",
    cases: [
      {
        case_id: "c1",
        passed: false,
        diff_status: "regression",
        failures: ["mismatch"],
        assertions: [],
        intercepted_calls: [],
        total_tokens: 60,
        duration_ms: 40,
      },
      {
        case_id: "legacy_case",
        passed: true,
        diff_status: "unchanged_pass",
        failures: [],
        assertions: [],
        intercepted_calls: [],
        total_tokens: 60,
        duration_ms: 40,
      },
    ],
  };
  const merged = buildEvalCaseRows(suite, run);
  expect(merged.map((m) => m.caseId)).toEqual(["c1", "c2", "legacy_case"]);
  expect(merged[0]?.result?.diff_status).toBe("regression");
  expect(merged[1]?.result).toBeUndefined();
  expect(merged[2]?.spec).toBeUndefined();

  const defaults = buildGapDocDefaults({
    group_key: "refund arrival sla",
    sample_question: "When will refunds arrive?",
    count: 2,
    signals: { empty: 1, citation: 0, down: 1 },
    latest_correction: "Approved refunds arrive in 1-3 business days.",
    latest_runs: [],
    feedback_ids: ["fb-1"],
  });
  expect(defaults.docId).toBe("gap-refund-arrival-sla");
  expect(defaults.title).toBe("When will refunds arrive?");
  expect(defaults.content).toContain("Approved refunds arrive in 1-3 business days.");
});

test("ADR-0021 unit: evolution argument parsers, diff language/stats, and localized badges", () => {
  expect(inferDiffLanguage("workflows/after_sale_qa.md")).toBe("markdown");
  expect(inferDiffLanguage("tools/check.ts")).toBe("typescript");
  expect(inferDiffLanguage("scripts/run.sh")).toBe("text");
  expect(inferDiffLanguage("queries/gap.sql")).toBe("sql");

  const stats = parseUnifiedDiffStats(
    [
      "--- a/workflows/after_sale_qa.md",
      "+++ b/workflows/after_sale_qa.md",
      "@@ -1,3 +1,4 @@",
      " # after_sale_qa",
      "-Old policy text",
      "+New policy text",
      "+Always cite KB",
    ].join("\n"),
  );
  expect(stats).toEqual({ added: 2, deleted: 1, hunks: 1 });

  expect(extractEscalationReviewArgs(null)).toEqual({ items: [] });
  const parsedEsc = extractEscalationReviewArgs({
    candidate_id: "cand_esc_1",
    target_workflow: "after_sale_qa",
    fingerprint: "fp_123",
    escalations: [
      {
        kind: "new_host_or_bash_tool",
        target: "notify_webhook",
        detail: "Uses host shell execution",
      },
      {
        kind: "new_secret_env_binding",
        target: "WEBHOOK_TOKEN",
        detail: "Binds secret environment variable",
      },
    ],
  });
  expect(parsedEsc.candidateId).toBe("cand_esc_1");
  expect(parsedEsc.targetWorkflow).toBe("after_sale_qa");
  expect(parsedEsc.fingerprint).toBe("fp_123");
  expect(parsedEsc.items.length).toBe(2);
  expect(parsedEsc.items[0]?.kind).toBe("new_host_or_bash_tool");

  const parsedEscNested = extractEscalationReviewArgs({
    escalation: {
      items: [{ kind: "sandbox_allowed_hosts_widened", target: "api.example.com", detail: "Added host" }],
    },
  });
  expect(parsedEscNested.items.length).toBe(1);
  expect(parsedEscNested.items[0]?.target).toBe("api.example.com");

  expect(extractPromoteReviewArgs("invalid")).toEqual({
    diffs: [],
    verification: null,
    unexecutedSideEffectScripts: [],
  });
  const parsedPromote = extractPromoteReviewArgs({
    candidate_id: "cand_promo_1",
    target_workflow: "after_sale_qa",
    summary: "Add citation check",
    unexecuted_side_effect_scripts: ["scripts/notify.sh"],
    verification: {
      passed: true,
      verified_at: "2026-12-21T10:00:00Z",
      content_fingerprint: "fp_p1",
      affected_workflows: ["after_sale_qa"],
      l1_passed: true,
      l1_errors: [],
      l1_warnings: [],
      l2_passed: true,
      l2_tests_summary: { passed: 1, failed: 0, total: 1 },
      l2_eval_regressions: [],
      l3_passed: true,
      l3_intercepted_side_effects: ["http_post(https://example.test/hook)"],
      unexecuted_side_effect_scripts: ["scripts/notify.sh", "scripts/audit.ts"],
      escalation: { items: [], fingerprint: "fp_0" },
      escalation_approved: true,
      missing_trial_input_fields: [],
    },
    diffs: [
      {
        path: "workflows/after_sale_qa.md",
        kind: "modified",
        unified_diff: "@@ -1 +1 @@\n-old\n+new",
        is_side_effect_script: false,
      },
      {
        path: "scripts/notify.sh",
        kind: "added",
        before: null,
        after: "echo hi",
        unified_diff: "",
        is_side_effect_script: true,
      },
    ],
  });
  expect(parsedPromote.candidateId).toBe("cand_promo_1");
  expect(parsedPromote.diffs.length).toBe(2);
  expect(parsedPromote.diffs[1]?.is_side_effect_script).toBe(true);
  expect(parsedPromote.unexecutedSideEffectScripts).toEqual([
    "scripts/notify.sh",
    "scripts/audit.ts",
  ]);

  const prevLang = getLangPref();
  try {
    setLangPref("en");
    expect(localizeRevisionKind("baseline")).toBe("Baseline");
    expect(localizeRevisionKind("promoted")).toBe("Promoted");
    expect(localizeRevisionKind("reverted")).toBe("Reverted");
    expect(localizeCandidateStatus("verified")).toBe("Verified");
    expect(localizeFileChangeKind("deleted")).toBe("Deleted");
    expect(localizeEscalationKind("new_host_or_bash_tool")).toBe("New host or bash tool");
    expect(localizeRevertMode("undo_revision")).toBe("Undo revision");

    setLangPref("zh");
    expect(localizeRevisionKind("baseline")).toBe("基线");
    expect(localizeRevisionKind("manual")).toBe("手动快照");
    expect(localizeCandidateStatus("verified")).toBe("已验证");
    expect(localizeFileChangeKind("added")).toBe("新增");
    expect(localizeEscalationKind("new_secret_env_binding")).toBe("新增密钥环境变量绑定");
    expect(localizeRevertMode("restore_snapshot")).toBe("恢复至此快照");
  } finally {
    setLangPref(prevLang);
  }
});
