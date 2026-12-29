import type {
  DiagnosticQuickFixWire,
  DiagnosticSeverity,
  ParsedWorkflow,
  StepDefinition,
  WorkflowDiagnostic,
} from "../../store/types";
import type { EditorDiagnostic } from "../../ui";
import { L } from "../i18n";
import type { FlowSelectionTarget } from "./flowTopology";
import type { WorkflowDocument } from "./schemaAndVars";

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

export interface FieldDiagnosticSummary {
  severity: DiagnosticSeverity;
  messages: string[];
  quickFixes: DiagnosticQuickFix[];
}

export interface IndexedDiagnostic {
  diag: WorkflowDiagnostic;
  target: DiagnosticNodeTarget;
  problemTargetId: string;
  targetLabel: string;
  fieldKey: string;
  quickFixes: DiagnosticQuickFix[];
  nonVisualizable: boolean;
  configureTarget: FlowSelectionTarget | null;
}

export interface StepDiagnosticRollup {
  readonly ordered: readonly WorkflowDiagnostic[];
  readonly errorCount: number;
  readonly warningCount: number;
}

export interface WorkflowDiagnosticIndex {
  readonly all: readonly IndexedDiagnostic[];
  readonly errorCount: number;
  readonly warningCount: number;
  readonly hasSourceOnly: boolean;
  readonly editorMarkers: EditorDiagnostic[];
  fieldsFor(target: FlowSelectionTarget): Readonly<Record<string, FieldDiagnosticSummary>>;
  forStep(stepId: string): StepDiagnosticRollup;
}

const EMPTY_FIELD_MAP: Readonly<Record<string, FieldDiagnosticSummary>> = Object.freeze({});
const EMPTY_STEP_ROLLUP: StepDiagnosticRollup = Object.freeze({
  ordered: Object.freeze([]),
  errorCount: 0,
  warningCount: 0,
});

function localizeQuickFix(wire: DiagnosticQuickFixWire | null | undefined): DiagnosticQuickFix[] {
  if (!wire) return [];
  switch (wire.kind) {
    case "set_terminal":
      return wire.step_id
        ? [
            {
              kind: "set_terminal",
              label: L("Set terminal", "设为终止步骤"),
              targetStepId: wire.step_id,
            },
          ]
        : [];
    case "remove_disallowed_fields":
      return [
        {
          kind: "remove_disallowed_fields",
          label: L("Remove disallowed fields", "一键移除无效字段"),
          targetStepId: wire.step_id ?? undefined,
        },
      ];
    case "open_model_settings":
      return [
        {
          kind: "open_model_settings",
          label: L("Open model settings", "打开模型设置"),
        },
      ];
    case "reconnect_mcp":
      return wire.server_name
        ? [
            {
              kind: "reconnect_mcp",
              label: L("Reconnect MCP", "重连 MCP"),
              serverName: wire.server_name,
            },
          ]
        : [];
    default:
      return [];
  }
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

function formatStepTargetLabel(
  step: StepDefinition | undefined,
  stepId: string,
  stepIndex: number | null,
): string {
  const prefix = stepIndex !== null ? `#${stepIndex + 1} ` : "";
  const title = step?.title?.trim();
  return title ? `${prefix}${title}` : `${prefix}${stepId}`;
}

function mergeFieldDiagnosticMap(
  items: readonly IndexedDiagnostic[],
): Record<string, FieldDiagnosticSummary> {
  if (items.length === 0) return {};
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

function buildStepRollup(diags: readonly WorkflowDiagnostic[]): StepDiagnosticRollup {
  if (diags.length === 0) return EMPTY_STEP_ROLLUP;
  const sorted = [
    ...diags.filter((d) => d.severity === "error"),
    ...diags.filter((d) => d.severity !== "error"),
  ];
  const seen = new Set<string>();
  const unique: WorkflowDiagnostic[] = [];
  let errorCount = 0;
  let warningCount = 0;
  for (const d of sorted) {
    const key = `${d.severity}:${d.message}`;
    if (!seen.has(key)) {
      seen.add(key);
      unique.push(d);
    }
    if (d.severity === "error") errorCount += 1;
    else if (d.severity === "warning") warningCount += 1;
  }
  return { ordered: unique, errorCount, warningCount };
}

/**
 * Single-pass `O(S + D)` authoritative diagnostic indexer.
 * Reads `diag.target`, `diag.field`, and `diag.fix` emitted by `marklet-core` directly
 * without regex prose scraping, line-span guessing, or `switch (diag.code)` tables.
 */
export function indexWorkflowDiagnostics(
  diagnostics: readonly WorkflowDiagnostic[] | undefined,
  docOrParsed?: WorkflowDocument | ParsedWorkflow | null,
): WorkflowDiagnosticIndex {
  const list = diagnostics ?? [];
  const steps = docOrParsed?.steps;
  const hasVisualModel = Boolean(docOrParsed);

  const stepById = new Map<string, { step: StepDefinition; index: number }>();
  if (Array.isArray(steps)) {
    steps.forEach((step, index) => {
      if (!stepById.has(step.id)) {
        stepById.set(step.id, { step, index });
      }
    });
  }

  let errorCount = 0;
  let warningCount = 0;
  let hasSourceOnly = false;
  const workflowItems: IndexedDiagnostic[] = [];
  const startItems: IndexedDiagnostic[] = [];
  const outputItems: IndexedDiagnostic[] = [];
  const stepItemsById = new Map<string, IndexedDiagnostic[]>();
  const stepRawById = new Map<string, WorkflowDiagnostic[]>();

  const all: IndexedDiagnostic[] = list.map((diag) => {
    if (diag.severity === "error") errorCount += 1;
    else if (diag.severity === "warning") warningCount += 1;

    const quickFixes = localizeQuickFix(diag.fix);
    const wireTarget = diag.target;

    if (!hasVisualModel || !wireTarget || wireTarget.kind === "source") {
      hasSourceOnly = true;
      return {
        diag,
        target: { kind: "source" },
        problemTargetId: "source",
        targetLabel: L("Source", "源码"),
        fieldKey: diag.field?.trim() || "general",
        quickFixes,
        nonVisualizable: true,
        configureTarget: null,
      };
    }

    if (wireTarget.kind === "start") {
      const item: IndexedDiagnostic = {
        diag,
        target: { kind: "start" },
        problemTargetId: "start",
        targetLabel: L("Start", "开始"),
        fieldKey: diag.field?.trim() || "general",
        quickFixes,
        nonVisualizable: false,
        configureTarget: { kind: "start" },
      };
      startItems.push(item);
      return item;
    }

    if (wireTarget.kind === "output") {
      const item: IndexedDiagnostic = {
        diag,
        target: { kind: "output" },
        problemTargetId: "output",
        targetLabel: L("Output", "输出"),
        fieldKey: diag.field?.trim() || "output_schema",
        quickFixes,
        nonVisualizable: false,
        configureTarget: { kind: "output" },
      };
      outputItems.push(item);
      return item;
    }

    if (wireTarget.kind === "step") {
      const matched = stepById.get(wireTarget.step_id);
      if (matched) {
        const item: IndexedDiagnostic = {
          diag,
          target: {
            kind: "step",
            stepId: matched.step.id,
            stepIndex: matched.index,
          },
          problemTargetId: matched.step.id,
          targetLabel: formatStepTargetLabel(matched.step, matched.step.id, matched.index),
          fieldKey: diag.field?.trim() || "general",
          quickFixes,
          nonVisualizable: false,
          configureTarget: { kind: "step", stepId: matched.step.id },
        };
        const listForStep = stepItemsById.get(matched.step.id) ?? [];
        listForStep.push(item);
        stepItemsById.set(matched.step.id, listForStep);
        const rawList = stepRawById.get(matched.step.id) ?? [];
        rawList.push(diag);
        stepRawById.set(matched.step.id, rawList);
        return item;
      }
      // Step was renamed or deleted locally while re-validation is debounced: degrade cleanly to Workflow.
      const fallbackItem: IndexedDiagnostic = {
        diag,
        target: { kind: "workflow" },
        problemTargetId: "workflow",
        targetLabel: L("Workflow", "工作流"),
        fieldKey: "general",
        quickFixes,
        nonVisualizable: false,
        configureTarget: { kind: "workflow" },
      };
      workflowItems.push(fallbackItem);
      return fallbackItem;
    }

    const wfItem: IndexedDiagnostic = {
      diag,
      target: { kind: "workflow" },
      problemTargetId: "workflow",
      targetLabel: L("Workflow", "工作流"),
      fieldKey: diag.field?.trim() || "general",
      quickFixes,
      nonVisualizable: false,
      configureTarget: { kind: "workflow" },
    };
    workflowItems.push(wfItem);
    return wfItem;
  });

  const workflowFieldMap = mergeFieldDiagnosticMap(workflowItems);
  const startFieldMap = mergeFieldDiagnosticMap(startItems);
  const outputFieldMap = mergeFieldDiagnosticMap(outputItems);
  const stepFieldMaps = new Map<string, Record<string, FieldDiagnosticSummary>>();
  for (const [stepId, items] of stepItemsById.entries()) {
    stepFieldMaps.set(stepId, mergeFieldDiagnosticMap(items));
  }
  const stepRollups = new Map<string, StepDiagnosticRollup>();
  for (const [stepId, diags] of stepRawById.entries()) {
    stepRollups.set(stepId, buildStepRollup(diags));
  }

  const editorMarkers: EditorDiagnostic[] = list.map((d) => ({
    range: {
      start: { line: d.line, column: d.column },
      end: { line: d.end_line, column: Math.max(d.end_column, d.column + 1) },
    },
    severity: d.severity,
    message: `[${d.code}] ${d.message}`,
    code: d.code,
  }));

  return {
    all,
    errorCount,
    warningCount,
    hasSourceOnly,
    editorMarkers,
    fieldsFor(target: FlowSelectionTarget) {
      if (target.kind === "workflow") return workflowFieldMap;
      if (target.kind === "start") return startFieldMap;
      if (target.kind === "output") return outputFieldMap;
      return stepFieldMaps.get(target.stepId) ?? EMPTY_FIELD_MAP;
    },
    forStep(stepId: string) {
      return stepRollups.get(stepId) ?? EMPTY_STEP_ROLLUP;
    },
  };
}

/** Combine multiple field diagnostic summaries, keeping `"error"` over `"warning"` and deduplicating messages/fixes. */
export function mergeFieldDiagnosticSummaries(
  ...items: Array<FieldDiagnosticSummary | null | undefined>
): FieldDiagnosticSummary | null {
  const valid = items.filter(
    (item): item is FieldDiagnosticSummary => Boolean(item && item.messages.length > 0),
  );
  if (valid.length === 0) return null;

  const ordered = [
    ...valid.filter((e) => e.severity === "error"),
    ...valid.filter((e) => e.severity === "warning"),
    ...valid.filter((e) => e.severity !== "error" && e.severity !== "warning"),
  ];

  const messages: string[] = [];
  const quickFixes: DiagnosticQuickFix[] = [];
  const seenMessages = new Set<string>();
  const seenFixes = new Set<string>();
  const severity: DiagnosticSeverity = ordered[0].severity;

  for (const entry of ordered) {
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

  return messages.length > 0 ? { severity, messages, quickFixes } : null;
}

/** Merge all field diagnostics for a step (errors first, unique messages & fixes) into one summary. */
export function mergeAllFieldDiagnostics(
  fieldMap: Readonly<Record<string, FieldDiagnosticSummary>> | undefined,
): FieldDiagnosticSummary | undefined {
  if (!fieldMap) return undefined;
  return mergeFieldDiagnosticSummaries(...Object.values(fieldMap)) ?? undefined;
}

export function hasFieldErrors(
  fieldMap: Readonly<Record<string, FieldDiagnosticSummary>>,
  keys: readonly string[],
): boolean {
  return keys.some((k) => Boolean(fieldMap[k]));
}
