import { L } from "../../../lib/i18n";
import type { EditableWorkflowDoc } from "../../../lib/workflowSerializer";
import type {
  DiagnosticSeverity,
  ParsedWorkflow,
  StepDefinition,
  WorkflowDiagnostic,
} from "../../../store/types";
import { resolveDiagnosticStep } from "../helpers";

export type DiagnosticNodeTarget =
  | { kind: "workflow" }
  | { kind: "start" }
  | { kind: "output" }
  | { kind: "source" }
  | { kind: "step"; stepId: string; stepIndex: number | null };

export type DiagnosticQuickFix =
  | { kind: "set_terminal"; label: string; targetStepId: string }
  | { kind: "remove_disallowed_fields"; label: string; targetStepId?: string }
  | { kind: "open_model_settings"; label: string }
  | { kind: "reconnect_mcp"; label: string; serverName: string };

export interface ResolvedDiagnosticInfo {
  diag: WorkflowDiagnostic;
  target: DiagnosticNodeTarget;
  targetLabel: string;
  fieldKey: string;
  quickFixes: DiagnosticQuickFix[];
  nonVisualizable: boolean;
}

export interface FieldDiagnosticSummary {
  severity: DiagnosticSeverity;
  messages: string[];
  quickFixes: DiagnosticQuickFix[];
}

const PARSE_ERROR_CODES = new Set([
  "MISSING_FRONTMATTER",
  "UNCLOSED_FRONTMATTER",
  "INVALID_YAML_FRONTMATTER",
]);

const UNKNOWN_FIELD_MSG_RE = /\b(unknown field|unrecognized)\b/i;

export function isNonVisualizableDiagnostic(
  diag: WorkflowDiagnostic,
  parsed?: ParsedWorkflow | null,
): boolean {
  if (!parsed) return true;
  if (PARSE_ERROR_CODES.has(diag.code)) return true;
  if (UNKNOWN_FIELD_MSG_RE.test(diag.message)) return true;
  return false;
}

export function hasNonVisualizableDiagnostics(
  diagnostics: readonly WorkflowDiagnostic[],
  parsed?: ParsedWorkflow | null,
): boolean {
  return diagnostics.some((d) => isNonVisualizableDiagnostic(d, parsed));
}

export function extractFallthroughStepId(diag: WorkflowDiagnostic): string | null {
  if (diag.code !== "BRANCH_FALLTHROUGH_RISK") return null;
  const m =
    /Branch step chain ending at `([^`]+)`/.exec(diag.message) ||
    /Step `([^`]+)` in branch target/.exec(diag.message);
  return m?.[1]?.trim() || null;
}

export function extractMcpServerName(diag: WorkflowDiagnostic): string | null {
  if (diag.code !== "MCP_SERVER_UNAVAILABLE") return null;
  const m = /MCP server `([^`]+)`/.exec(diag.message);
  return m?.[1]?.trim() || null;
}

function buildQuickFixes(
  diag: WorkflowDiagnostic,
  stepId: string | null,
): DiagnosticQuickFix[] {
  const fixes: DiagnosticQuickFix[] = [];
  if (diag.code === "BRANCH_FALLTHROUGH_RISK") {
    const targetStepId = extractFallthroughStepId(diag) ?? stepId;
    if (targetStepId) {
      fixes.push({
        kind: "set_terminal",
        label: L("Set terminal", "设为终止步骤"),
        targetStepId,
      });
    }
  }
  if (diag.code === "STEP_FIELD_NOT_ALLOWED") {
    fixes.push({
      kind: "remove_disallowed_fields",
      label: L("Remove disallowed fields", "一键移除无效字段"),
      targetStepId: stepId ?? undefined,
    });
  }
  if (
    diag.code === "NO_MODEL_RESOLVED" ||
    diag.code === "UNKNOWN_DEFAULT_MODEL" ||
    diag.code === "INVALID_DEFAULT_MODEL_KIND" ||
    diag.code === "UNKNOWN_MODEL" ||
    diag.code === "UNKNOWN_STEP_MODEL" ||
    diag.code === "INVALID_STEP_MODEL_KIND"
  ) {
    fixes.push({
      kind: "open_model_settings",
      label: L("Open model settings", "打开模型设置"),
    });
  }
  if (diag.code === "MCP_SERVER_UNAVAILABLE") {
    const serverName = extractMcpServerName(diag);
    if (serverName) {
      fixes.push({
        kind: "reconnect_mcp",
        label: L("Reconnect MCP", "重连 MCP"),
        serverName,
      });
    }
  }
  return fixes;
}

function resolveStepDiagnosticFieldKey(
  diag: WorkflowDiagnostic,
  step: StepDefinition | undefined,
): string {
  switch (diag.code) {
    case "EMPTY_STEP_ID":
    case "RESERVED_STEP_ID":
    case "DUPLICATE_STEP_ID":
      return "id";
    case "NO_MODEL_RESOLVED":
    case "UNKNOWN_STEP_MODEL":
    case "INVALID_STEP_MODEL_KIND":
      return "model";
    case "MCP_SERVER_UNAVAILABLE":
    case "UNKNOWN_A2A_PEER_TOOL":
      if (step?.type === "llm") return "tools";
      if (step?.type === "tool" && step.on) return "cases";
      return "tool";
    case "MISSING_TOOL_TARGET":
    case "AMBIGUOUS_TOOL_TARGET":
    case "UNKNOWN_TOOL":
    case "ADHOC_NOT_ENABLED":
      if (step?.type === "tool" && step.on) return "cases";
      return "tool";
    case "RETRY_REQUESTS_APPROVAL_AGAIN":
      return "retry";
    case "UNKNOWN_ALLOWED_TOOL":
      return diag.message.includes("workflow:") ? "workflows" : "tools";
    case "MISSING_WORKFLOW_TARGET":
    case "AMBIGUOUS_WORKFLOW_TARGET":
    case "UNKNOWN_WORKFLOW":
    case "NOT_CALLABLE_WORKFLOW":
      if (step?.type === "llm") return "workflows";
      if (step?.type === "workflow" && step.on) return "cases";
      return "workflow";
    case "CONVERSATION_NOT_DECLARED":
    case "INVALID_CONVERSATION":
    case "INVALID_ACTOR_MAPPING":
      return "workflow";
    case "MISSING_SUBWORKFLOW_ARG":
    case "UNKNOWN_SUBWORKFLOW_ARG":
      return "args";
    case "MISSING_PROMPT_SECTION":
    case "EMPTY_PROMPT_SECTION":
    case "CITATIONS_WITHOUT_SOURCES":
      return "prompt";
    case "UNKNOWN_CONTEXT_STEP":
    case "UNKNOWN_TOOL_OUTPUT_FIELD":
    case "LEGACY_SUBWORKFLOW_OUTPUT_PATH":
    case "UNKNOWN_SUBWORKFLOW_OUTPUT_FIELD":
      if (step?.type === "llm" || step?.type === "end" || step?.type === "input") return "prompt";
      if (step?.type === "branch") return step.on ? "on" : "cases";
      if (step?.type === "tool" || step?.type === "workflow") return "args";
      return "general";
    case "INVALID_OUTPUT_SCHEMA":
      return "output_schema";
    case "MISSING_FORM_SCHEMA":
    case "INVALID_FORM_SCHEMA":
      return "form_schema";
    case "MISSING_CASE_ON":
      return "on";
    case "EMPTY_CASES":
    case "MISSING_CASE_DEFAULT":
      return "cases";
    case "UNKNOWN_BRANCH_TARGET":
      return step?.type === "branch" && step.on ? "cases" : "then";
    case "BRANCH_FALLTHROUGH_RISK":
      return "next";
    case "UNKNOWN_NEXT_STEP":
      return "next";
    case "UNKNOWN_ON_ERROR_TARGET":
      return "on_error";
    case "INVALID_MAX_VISITS":
      return "max_visits";
    case "ON_LIMIT_WITHOUT_MAX_VISITS":
    case "UNKNOWN_ON_LIMIT_TARGET":
      return "on_limit";
    case "INVALID_RETRY":
      return "retry";
    case "INVALID_STEP_TIMEOUT":
      return "timeout";
    case "FOREACH_NOT_LIST":
      return "foreach";
    case "CONCURRENCY_WITHOUT_FOREACH":
    case "INVALID_CONCURRENCY":
      return "concurrency";
    case "PARALLEL_GROUP_CONTROL_STEP":
    case "PARALLEL_GROUP_NOT_CONTIGUOUS":
    case "PARALLEL_GROUP_SINGLE_MEMBER":
    case "PARALLEL_MEMBER_FLOW_FIELD":
    case "PARALLEL_VISITS_ON_NON_FIRST":
    case "PARALLEL_STATE_KEY_CONFLICT":
    case "PARALLEL_SIBLING_REFERENCE":
    case "PARALLEL_GROUP_JUMP_INTO_MIDDLE":
      return "parallel";
    case "STEP_FIELD_NOT_ALLOWED":
      return "disallowed_fields";
    case "PARTIAL_NOT_ALLOWED_HERE":
      return step?.type === "workflow" ? "workflow" : "prompt";
    case "PUBLISHED_UNAPPROVED_HOST_SIDE_EFFECT":
      if (step?.type === "llm") return "tools";
      if (step?.type === "workflow") return step.on ? "cases" : "workflow";
      if (step?.type === "tool") return step.on ? "cases" : "tool";
      return "general";
    default:
      return "general";
  }
}

function findStepForDiagnostic(
  diag: WorkflowDiagnostic,
  parsed?: ParsedWorkflow | null,
): { stepId: string; stepIndex: number | null; step?: StepDefinition } | null {
  const resolved = resolveDiagnosticStep(diag, parsed);
  if (resolved.stepId) {
    const idx = resolved.stepIndex;
    const step =
      parsed && idx !== null && idx >= 0 && idx < parsed.steps.length
        ? parsed.steps[idx]
        : parsed?.steps.find((s) => s.id === resolved.stepId);
    return { stepId: resolved.stepId, stepIndex: idx, step };
  }
  if (!parsed || !Array.isArray(parsed.steps)) return null;

  // Fallback for diagnostics whose message embeds `## <stepId>` or `Branch step chain ending at <stepId>`
  const fallthroughId = extractFallthroughStepId(diag);
  if (fallthroughId) {
    const idx = parsed.steps.findIndex((s) => s.id === fallthroughId);
    if (idx >= 0) {
      return { stepId: fallthroughId, stepIndex: idx, step: parsed.steps[idx] };
    }
  }
  const promptSectionMatch = /`## ([^`]+)`/.exec(diag.message);
  if (promptSectionMatch?.[1]) {
    const sid = promptSectionMatch[1].trim();
    const idx = parsed.steps.findIndex((s) => s.id === sid);
    if (idx >= 0) {
      return { stepId: sid, stepIndex: idx, step: parsed.steps[idx] };
    }
  }
  return null;
}

function formatStepTargetLabel(step: StepDefinition | undefined, stepId: string, stepIndex: number | null): string {
  const prefix = stepIndex !== null ? `#${stepIndex + 1} ` : "";
  const title = step?.title?.trim();
  return title ? `${prefix}${title}` : `${prefix}${stepId}`;
}

export function resolveDiagnosticInfo(
  diag: WorkflowDiagnostic,
  parsed?: ParsedWorkflow | null,
): ResolvedDiagnosticInfo {
  const nonVisualizable = isNonVisualizableDiagnostic(diag, parsed);

  if (!parsed) {
    return {
      diag,
      target: { kind: "source" },
      targetLabel: L("Source", "源码"),
      fieldKey: "general",
      quickFixes: buildQuickFixes(diag, null),
      nonVisualizable,
    };
  }

  const matchedStep = findStepForDiagnostic(diag, parsed);

  // Start node diagnostics (top-level triggers, schedule, input schema, allowed actors)
  if (diag.code === "INVALID_INPUT_SCHEMA") {
    return {
      diag,
      target: { kind: "start" },
      targetLabel: L("Start", "开始"),
      fieldKey: "input_schema",
      quickFixes: buildQuickFixes(diag, null),
      nonVisualizable,
    };
  }
  if (diag.code === "INVALID_SCHEDULE") {
    return {
      diag,
      target: { kind: "start" },
      targetLabel: L("Start", "开始"),
      fieldKey: "schedule",
      quickFixes: buildQuickFixes(diag, null),
      nonVisualizable,
    };
  }
  if (
    diag.code === "INVALID_ALLOWED_ACTORS" ||
    diag.code === "UNKNOWN_ACTOR_GROUP" ||
    diag.code === "ADHOC_SQL_REQUIRES_ALLOWED_ACTORS"
  ) {
    return {
      diag,
      target: { kind: "start" },
      targetLabel: L("Start", "开始"),
      fieldKey: "allowed_actors",
      quickFixes: buildQuickFixes(diag, null),
      nonVisualizable,
    };
  }
  if (
    diag.code === "DUPLICATE_TRIGGER_ID" ||
    diag.code === "MISSING_WEBHOOK_SECRET" ||
    diag.code === "INVALID_TRIGGER" ||
    diag.code === "INVALID_TRIGGER_GLOB" ||
    diag.code === "CONVERSATION_KEY_ON_UNSUPPORTED_TRIGGER"
  ) {
    return {
      diag,
      target: { kind: "start" },
      targetLabel: L("Start", "开始"),
      fieldKey: "triggers",
      quickFixes: buildQuickFixes(diag, null),
      nonVisualizable,
    };
  }

  // Output node diagnostics (workflow-level output_schema; step-level INVALID_OUTPUT_SCHEMA belongs to the step)
  if (
    diag.code === "OUTPUT_SCHEMA_MISSING_REQUIRED" ||
    diag.code === "OUTPUT_SCHEMA_UNVERIFIED" ||
    (diag.code === "INVALID_OUTPUT_SCHEMA" && !matchedStep)
  ) {
    return {
      diag,
      target: { kind: "output" },
      targetLabel: L("Output", "输出"),
      fieldKey: "output_schema",
      quickFixes: buildQuickFixes(diag, null),
      nonVisualizable,
    };
  }

  // Step diagnostics
  if (matchedStep) {
    return {
      diag,
      target: {
        kind: "step",
        stepId: matchedStep.stepId,
        stepIndex: matchedStep.stepIndex,
      },
      targetLabel: formatStepTargetLabel(
        matchedStep.step,
        matchedStep.stepId,
        matchedStep.stepIndex,
      ),
      fieldKey: resolveStepDiagnosticFieldKey(diag, matchedStep.step),
      quickFixes: buildQuickFixes(diag, matchedStep.stepId),
      nonVisualizable,
    };
  }

  // Trigger-scoped actor/conversation diagnostics without a step
  if (
    (diag.code === "PARTIAL_NOT_ALLOWED_HERE" ||
      diag.code === "INVALID_ACTOR_MAPPING" ||
      diag.code === "INVALID_CONVERSATION" ||
      diag.code === "CONVERSATION_NOT_DECLARED") &&
    /\btrigger/i.test(diag.message)
  ) {
    return {
      diag,
      target: { kind: "start" },
      targetLabel: L("Start", "开始"),
      fieldKey: "triggers",
      quickFixes: buildQuickFixes(diag, null),
      nonVisualizable,
    };
  }

  // Workflow-level settings diagnostics
  let workflowField = "general";
  switch (diag.code) {
    case "EMPTY_NAME":
      workflowField = "name";
      break;
    case "INVALID_MAX_DEPTH":
      workflowField = "max_depth";
      break;
    case "INVALID_TIMEOUT":
      workflowField = "timeout";
      break;
    case "INVALID_TOKEN_BUDGET":
      workflowField = "token_budget";
      break;
    case "INVALID_CONVERSATION":
    case "CONVERSATION_NOT_DECLARED":
      workflowField = "conversation";
      break;
    case "UNKNOWN_DEFAULT_MODEL":
    case "INVALID_DEFAULT_MODEL_KIND":
    case "UNKNOWN_MODEL":
    case "NO_MODEL_RESOLVED":
    case "INVALID_STEP_MODEL_KIND":
      workflowField = "model";
      break;
    case "EMPTY_STEPS":
      workflowField = "steps";
      break;
    case "PUBLISHED_WORKFLOW_MISSING_CONTRACT":
    case "PUBLISHED_WORKFLOW_MISSING_ACTORS":
    case "PUBLISHED_UNAPPROVED_HOST_SIDE_EFFECT":
      workflowField = "published";
      break;
    default:
      workflowField = "general";
      break;
  }

  return {
    diag,
    target: { kind: "workflow" },
    targetLabel: L("Workflow", "工作流"),
    fieldKey: workflowField,
    quickFixes: buildQuickFixes(diag, null),
    nonVisualizable,
  };
}

function diagnosticQuickFixKey(fix: DiagnosticQuickFix): string {
  switch (fix.kind) {
    case "reconnect_mcp":
      return `${fix.kind}:${fix.serverName}`;
    case "set_terminal":
      return `${fix.kind}:${fix.targetStepId}`;
    case "remove_disallowed_fields":
      return `${fix.kind}:${fix.targetStepId ?? "*"}`;
    default:
      return fix.kind;
  }
}

function mergeFieldDiagnosticMap(
  items: ResolvedDiagnosticInfo[],
): Record<string, FieldDiagnosticSummary> {
  const map: Record<string, FieldDiagnosticSummary> = {};
  const fixDedupe = new Map<string, Set<string>>();

  for (const item of items) {
    let entry = map[item.fieldKey];
    if (!entry) {
      entry = {
        severity: item.diag.severity,
        messages: [],
        quickFixes: [],
      };
      map[item.fieldKey] = entry;
      fixDedupe.set(item.fieldKey, new Set());
    } else if (item.diag.severity === "error") {
      entry.severity = "error";
    }

    if (!entry.messages.includes(item.diag.message)) {
      entry.messages.push(item.diag.message);
    }

    const seenFixes = fixDedupe.get(item.fieldKey)!;
    for (const fix of item.quickFixes) {
      const key = diagnosticQuickFixKey(fix);
      if (!seenFixes.has(key)) {
        seenFixes.add(key);
        entry.quickFixes.push(fix);
      }
    }
  }
  return map;
}

export function collectStepFieldDiagnostics(
  diagnostics: readonly WorkflowDiagnostic[] | undefined,
  stepId: string,
  parsed?: ParsedWorkflow | null,
): Record<string, FieldDiagnosticSummary> {
  if (!diagnostics || diagnostics.length === 0) return {};
  const matched: ResolvedDiagnosticInfo[] = [];
  for (const d of diagnostics) {
    const info = resolveDiagnosticInfo(d, parsed);
    if (info.target.kind === "step" && info.target.stepId === stepId) {
      matched.push(info);
    }
  }
  return mergeFieldDiagnosticMap(matched);
}

export function collectNodeFieldDiagnostics(
  diagnostics: readonly WorkflowDiagnostic[] | undefined,
  targetKind: "workflow" | "start" | "output",
  parsed?: ParsedWorkflow | null,
): Record<string, FieldDiagnosticSummary> {
  if (!diagnostics || diagnostics.length === 0) return {};
  const matched: ResolvedDiagnosticInfo[] = [];
  for (const d of diagnostics) {
    const info = resolveDiagnosticInfo(d, parsed);
    if (info.target.kind === targetKind) {
      matched.push(info);
    }
  }
  return mergeFieldDiagnosticMap(matched);
}

/** Merges all field diagnostics for a step (errors first, unique messages & fixes) into one top-level summary. */
export function mergeAllFieldDiagnostics(
  fieldMap: Record<string, FieldDiagnosticSummary> | undefined,
): FieldDiagnosticSummary | undefined {
  if (!fieldMap) return undefined;
  const entries = Object.values(fieldMap);
  if (entries.length === 0) return undefined;

  const ordered = [
    ...entries.filter((e) => e.severity === "error"),
    ...entries.filter((e) => e.severity !== "error"),
  ];

  const messages: string[] = [];
  const quickFixes: DiagnosticQuickFix[] = [];
  const seenMessages = new Set<string>();
  const seenFixes = new Set<string>();
  let severity: "error" | "warning" = "warning";

  for (const entry of ordered) {
    if (entry.severity === "error") {
      severity = "error";
    }
    for (const msg of entry.messages) {
      if (!seenMessages.has(msg)) {
        seenMessages.add(msg);
        messages.push(msg);
      }
    }
    for (const fix of entry.quickFixes) {
      const key = diagnosticQuickFixKey(fix);
      if (!seenFixes.has(key)) {
        seenFixes.add(key);
        quickFixes.push(fix);
      }
    }
  }

  return messages.length > 0 ? { severity, messages, quickFixes } : undefined;
}

export function hasFieldErrors(
  fieldMap: Record<string, FieldDiagnosticSummary>,
  keys: readonly string[],
): boolean {
  return keys.some((k) => Boolean(fieldMap[k]));
}

export function applyTerminalFixInDoc(
  doc: EditableWorkflowDoc,
  targetStepId: string,
): EditableWorkflowDoc {
  return {
    ...doc,
    steps: doc.steps.map((s) =>
      s.id === targetStepId && s.type !== "end" && s.type !== "branch"
        ? { ...s, terminal: true, next: undefined }
        : s,
    ),
  };
}

export function cleanDisallowedFieldsInDoc(
  doc: EditableWorkflowDoc,
  targetStepId?: string,
): EditableWorkflowDoc {
  const disallowedPromptIds = new Set(
    doc.steps
      .filter(
        (s) =>
          (!targetStepId || s.id === targetStepId) &&
          s.type !== "llm" &&
          s.type !== "end" &&
          s.type !== "input",
      )
      .map((s) => s.id),
  );
  const cleanedPrompts: Record<string, string> = {};
  for (const [k, v] of Object.entries(doc.prompts)) {
    if (!disallowedPromptIds.has(k)) {
      cleanedPrompts[k] = v;
    }
  }
  const cleanedSteps = doc.steps.map((s) => {
    if (targetStepId && s.id !== targetStepId) return s;
    if (s.type === "input") {
      return {
        ...s,
        foreach: undefined,
        item_var: undefined,
        concurrency: undefined,
        parallel: undefined,
        checkpoint_key: undefined,
        retry: undefined,
      };
    }
    if (s.type === "branch" || s.type === "end") {
      return {
        ...s,
        foreach: undefined,
        item_var: undefined,
        concurrency: undefined,
        parallel: undefined,
        checkpoint_key: undefined,
        retry: undefined,
        timeout: undefined,
        on_error: undefined,
        append_context: undefined,
        next: undefined,
        terminal: undefined,
      };
    }
    return s;
  });
  return {
    ...doc,
    steps: cleanedSteps,
    prompts: cleanedPrompts,
  };
}
