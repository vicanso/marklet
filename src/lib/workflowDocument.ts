import type {
  ParsedWorkflow,
  StepDefinition,
  UnifiedToolInfo,
} from "../store/types";
import type {
  WorkflowDiagnosticIndex,
  DiagnosticQuickFix,
  DiagnosticNodeTarget,
  FieldDiagnosticSummary,
  IndexedDiagnostic,
  StepDiagnosticRollup,
} from "./workflow-document/diagnostics";
import {
  hasFieldErrors,
  indexWorkflowDiagnostics,
  mergeAllFieldDiagnostics,
  mergeFieldDiagnosticSummaries,
} from "./workflow-document/diagnostics";
import {
  createWorkflowDraftSync,
  type DraftSyncOutcome,
  type WorkflowDraftSync,
} from "./workflow-document/draftSync";
import {
  applyBranchThen,
  type BranchTailResolution,
  computeFlowGeometry,
  computeParallelSpans,
  computeSharedBranchTailCounts,
  type CreatedStepsPayload,
  effectiveBranchCases,
  type FlowEdge,
  type FlowEdgeKind,
  type FlowGeometry,
  type FlowSelectionTarget,
  type FlowStepGeometry,
  formatLoopBudgetCopy,
  type LoopAnnotation,
  type ParallelGroupSpan,
  type ParallelRole,
  resolveBranchCaseTail,
  stepDisplayLabel,
} from "./workflow-document/flowTopology";
import {
  buildStructuredFlowTree,
  canDropStepIntoContext,
  canMoveStepInContext,
  collectSubtreeStepIds,
  deleteStepInContext,
  type FlowBranchArmOutcome,
  type FlowInsertContext,
  type FlowTreeBranchArm,
  type FlowTreeErrorArm,
  type FlowTreeItem,
  type FlowTreeLoopBudget,
  type FlowTreeLoopNode,
  type FlowTreeParallelNode,
  type FlowTreeStepNode,
  insertStepsInContext,
  mergeBranchCasesByTarget,
  type MergedBranchCaseGroup,
  moveStepInContext,
  moveStepToContext,
  reorderStepFlat,
  resolveStepDisplayLabelById,
  type StepSiblingLocation,
  type StructuredFlowTree,
} from "./workflow-document/flowTree";
import {
  isIntervalExpression,
  isMultiRuleSchedule,
  normalizeScheduleNetworkList,
  type ScheduleApiSpec,
  scheduleApiToModel,
  scheduleModelToApiSpec,
  type ScheduleRuleModel,
  type WorkflowScheduleModel,
} from "./workflow-document/schedule";
import {
  collectStateKeys,
  createUniqueStepId,
  deriveWorkflowSlug,
  type EditableWorkflowDoc,
  type ErroredFrontmatterField,
  extractOutputSchemaFields,
  generateStepId,
  type InputFieldSchemaRow,
  inputSchemaToRows,
  renameStepIdAndReferences,
  rowsToInputSchema,
  sanitizeDisallowedStepFields,
  scanInputVariables,
  summarizeBranchTargets,
  validateStepId,
  type WorkflowDocument,
} from "./workflow-document/schemaAndVars";
import {
  applyScalarDraftIdentity,
  convertToMultiStepDoc,
  fromParsedWorkflow,
  toWorkflowMarkdown,
} from "./workflow-document/serializer";
import {
  createSteps,
  createTemplateDoc,
  type DataQaSqlSelection,
  pickPreferredStarterTool,
  type StepInsertSpec,
  type WorkflowTemplateId,
  type WorkflowTemplateOptions,
} from "./workflow-document/templates";

export type {
  BranchTailResolution,
  CreatedStepsPayload,
  DataQaSqlSelection,
  DiagnosticNodeTarget,
  DiagnosticQuickFix,
  DraftSyncOutcome,
  EditableWorkflowDoc,
  ErroredFrontmatterField,
  FieldDiagnosticSummary,
  FlowBranchArmOutcome,
  FlowEdge,
  FlowEdgeKind,
  FlowGeometry,
  FlowInsertContext,
  FlowSelectionTarget,
  FlowStepGeometry,
  FlowTreeBranchArm,
  FlowTreeErrorArm,
  FlowTreeItem,
  FlowTreeLoopBudget,
  FlowTreeLoopNode,
  FlowTreeParallelNode,
  FlowTreeStepNode,
  IndexedDiagnostic,
  InputFieldSchemaRow,
  LoopAnnotation,
  MergedBranchCaseGroup,
  ParallelGroupSpan,
  ParallelRole,
  ScheduleApiSpec,
  ScheduleRuleModel,
  StepDiagnosticRollup,
  StepInsertSpec,
  StepSiblingLocation,
  StructuredFlowTree,
  WorkflowDiagnosticIndex,
  WorkflowDocument,
  WorkflowDraftSync,
  WorkflowScheduleModel,
  WorkflowTemplateId,
  WorkflowTemplateOptions,
};

export {
  applyBranchThen,
  buildStructuredFlowTree,
  canDropStepIntoContext,
  canMoveStepInContext,
  collectStateKeys,
  collectSubtreeStepIds,
  computeFlowGeometry,
  computeParallelSpans,
  computeSharedBranchTailCounts,
  createSteps,
  createWorkflowDraftSync,
  deriveWorkflowSlug,
  effectiveBranchCases,
  extractOutputSchemaFields,
  formatLoopBudgetCopy,
  generateStepId,
  hasFieldErrors,
  indexWorkflowDiagnostics,
  inputSchemaToRows,
  isIntervalExpression,
  isMultiRuleSchedule,
  mergeAllFieldDiagnostics,
  mergeBranchCasesByTarget,
  mergeFieldDiagnosticSummaries,
  normalizeScheduleNetworkList,
  pickPreferredStarterTool,
  resolveBranchCaseTail,
  resolveStepDisplayLabelById,
  rowsToInputSchema,
  scanInputVariables,
  scheduleApiToModel,
  scheduleModelToApiSpec,
  stepDisplayLabel,
  summarizeBranchTargets,
  validateStepId,
};

export type StructuredWorkflowSource =
  | { kind: "parsed"; parsed: ParsedWorkflow; rawMarkdown?: string }
  | ({ kind: "template" } & WorkflowTemplateOptions)
  | { kind: "document"; doc: WorkflowDocument };

export interface WorkflowDraftTarget {
  kind: "draft";
  rawMarkdown: string;
  parsed?: ParsedWorkflow | null;
}

export type DocumentQuickFix =
  | { kind: "set_terminal"; targetStepId: string }
  | { kind: "remove_disallowed_fields"; targetStepId?: string };

export type WorkflowCommand =
  | {
      kind: "patch";
      update: (doc: WorkflowDocument) => WorkflowDocument;
      selectTarget?: FlowSelectionTarget;
      revealConfigure?: boolean;
    }
  | {
      kind: "set_identity";
      name?: string;
      title?: string;
      deriveSlug?: boolean;
      existingNames?: readonly string[];
      model?: string;
      schedule?: ScheduleApiSpec | WorkflowScheduleModel | null;
    }
  | { kind: "set_input_rows"; rows: readonly InputFieldSchemaRow[] }
  | { kind: "scan_inputs" }
  | { kind: "convert_to_multi_step" }
  | {
      kind: "insert_step";
      spec?: StepInsertSpec;
      created?: CreatedStepsPayload;
      at?: FlowInsertContext;
      catalog?: {
        tools?: readonly UnifiedToolInfo[];
        workflowNames?: readonly string[];
      };
    }
  | {
      kind: "move_step";
      stepId?: string;
      index?: number;
      to:
        | { kind: "sibling"; delta: -1 | 1 }
        | { kind: "context"; context: FlowInsertContext }
        | { kind: "flat"; insertIndex?: number; delta?: -1 | 1 };
    }
  | { kind: "duplicate_step"; stepId?: string; index?: number }
  | { kind: "delete_step"; stepId?: string; index?: number }
  | { kind: "rename_step"; oldId: string; newId: string }
  | { kind: "set_branch_then"; tailStepId: string; choice: string }
  | { kind: "apply_quick_fix"; fix: DocumentQuickFix };

export type WorkflowEditResult<TDoc extends WorkflowDocument | null = WorkflowDocument | null> =
  | {
      ok: true;
      doc: TDoc;
      markdown: string;
      selectTarget?: FlowSelectionTarget;
      revealConfigure?: boolean;
      removedId?: string;
      fallbackId?: string | null;
    }
  | {
      ok: false;
      doc: TDoc;
      markdown: string;
      error: string;
    };

function isWorkflowDraftTarget(
  target: WorkflowDocument | WorkflowDraftTarget,
): target is WorkflowDraftTarget {
  return "kind" in target && target.kind === "draft";
}

function normLineEndings(s: string): string {
  return s.replace(/\r\n/g, "\n").replace(/\r/g, "\n");
}

function draftHasFreshParsed(draft: WorkflowDraftTarget): ParsedWorkflow | null {
  const parsed = draft.parsed;
  if (!parsed) return null;
  if (typeof parsed.raw_markdown === "string" && parsed.raw_markdown.length > 0) {
    if (normLineEndings(parsed.raw_markdown) !== normLineEndings(draft.rawMarkdown)) {
      return null;
    }
  }
  return parsed;
}

function resolveStepIndex(
  doc: WorkflowDocument,
  ref: { stepId?: string; index?: number },
): number {
  if (typeof ref.index === "number") return ref.index;
  if (ref.stepId) return doc.steps.findIndex((s) => s.id === ref.stepId);
  return -1;
}

function resolveStepId(
  doc: WorkflowDocument,
  ref: { stepId?: string; index?: number },
): string | null {
  if (ref.stepId) return ref.stepId;
  if (typeof ref.index === "number") return doc.steps[ref.index]?.id ?? null;
  return null;
}

const PROTECTED_FRONTMATTER_FIELDS: readonly ErroredFrontmatterField[] = [
  "timeout",
  "schedule",
  "token_budget",
  "conversation",
];

function clearChangedPreservedBlocks(
  prev: WorkflowDocument,
  next: WorkflowDocument,
): WorkflowDocument {
  const blocks = next.preserved_frontmatter_blocks;
  if (!blocks) return next;
  let remaining: Partial<Record<ErroredFrontmatterField, string>> | null = null;
  for (const field of PROTECTED_FRONTMATTER_FIELDS) {
    if (prev[field] !== next[field] && blocks[field] !== undefined) {
      if (!remaining) remaining = { ...blocks };
      delete remaining[field];
    }
  }
  if (!remaining) return next;
  return {
    ...next,
    preserved_frontmatter_blocks:
      Object.keys(remaining).length > 0 ? remaining : undefined,
  };
}

function applySingleCommand(
  doc: WorkflowDocument,
  cmd: WorkflowCommand,
):
  | {
      ok: true;
      doc: WorkflowDocument;
      selectTarget?: FlowSelectionTarget;
      revealConfigure?: boolean;
      removedId?: string;
      fallbackId?: string | null;
    }
  | { ok: false; error: string } {
  switch (cmd.kind) {
    case "patch": {
      const next = clearChangedPreservedBlocks(doc, cmd.update(doc));
      return {
        ok: true,
        doc: next,
        selectTarget: cmd.selectTarget,
        revealConfigure: cmd.revealConfigure,
      };
    }

    case "set_identity": {
      const nextTitle =
        cmd.title !== undefined ? (cmd.title.trim() ? cmd.title.trim() : undefined) : doc.title;
      const nextName = cmd.deriveSlug
        ? deriveWorkflowSlug(nextTitle ?? doc.name, cmd.existingNames ?? [])
        : cmd.name !== undefined
          ? cmd.name.trim() || doc.name
          : doc.name;
      const nextModel = cmd.model !== undefined ? cmd.model.trim() : doc.model;
      let nextSchedule = doc.schedule;
      if (cmd.schedule !== undefined) {
        if (cmd.schedule === null) {
          nextSchedule = null;
        } else if (
          typeof cmd.schedule === "object" &&
          "mode" in cmd.schedule &&
          "expression" in cmd.schedule
        ) {
          nextSchedule = cmd.schedule;
        } else {
          nextSchedule = scheduleApiToModel(cmd.schedule, true);
        }
      }
      const nextDoc = clearChangedPreservedBlocks(doc, {
        ...doc,
        name: nextName,
        title: nextTitle,
        model: nextModel,
        schedule: nextSchedule,
      });
      return {
        ok: true,
        doc: nextDoc,
      };
    }

    case "set_input_rows": {
      return {
        ok: true,
        doc: {
          ...doc,
          input_schema: rowsToInputSchema(cmd.rows, doc.input_schema),
        },
      };
    }

    case "scan_inputs": {
      const scanned = scanInputVariables(doc);
      const existing = inputSchemaToRows(doc.input_schema);
      const existingNames = new Set(existing.map((r) => r.name.trim()));
      const added: InputFieldSchemaRow[] = [];
      for (const varName of scanned) {
        if (!existingNames.has(varName)) {
          added.push({
            name: varName,
            title: varName,
            type: "string",
            description: "",
            defaultValue: "",
            required: true,
            enumValues: [],
          });
        }
      }
      if (added.length === 0) {
        return { ok: true, doc };
      }
      return {
        ok: true,
        doc: {
          ...doc,
          input_schema: rowsToInputSchema([...existing, ...added], doc.input_schema),
        },
      };
    }

    case "convert_to_multi_step": {
      const next = convertToMultiStepDoc(doc);
      const firstId = next.steps[0]?.id ?? "main";
      return {
        ok: true,
        doc: next,
        selectTarget: { kind: "step", stepId: firstId },
        revealConfigure: true,
      };
    }

    case "insert_step": {
      let working = doc;
      if (working.is_single_prompt) {
        working = convertToMultiStepDoc(working);
        if (!cmd.at && working.steps.length === 1 && working.steps[0].terminal) {
          working = {
            ...working,
            steps: [{ ...working.steps[0], terminal: false }],
          };
        }
      }
      const insertAt: FlowInsertContext = cmd.at ?? {
        kind: "spine",
        insertIndex: working.steps.length,
      };
      const payload =
        cmd.created ??
        (cmd.spec
          ? createSteps(working.steps, cmd.spec, {
              tools: cmd.catalog?.tools,
              workflowNames: cmd.catalog?.workflowNames,
              insertIndex: insertAt.insertIndex,
            })
          : null);
      if (!payload || payload.steps.length === 0) {
        return { ok: false, error: "Nothing to insert" };
      }
      const inserted = insertStepsInContext(working, insertAt, payload);
      return {
        ok: true,
        doc: inserted.nextDoc,
        selectTarget: { kind: "step", stepId: inserted.selectId },
        revealConfigure: true,
      };
    }

    case "move_step": {
      if (cmd.to.kind === "sibling") {
        const sid = resolveStepId(doc, cmd);
        if (!sid) return { ok: false, error: "Step not found" };
        const moved = moveStepInContext(doc, sid, cmd.to.delta);
        if (!moved) return { ok: false, error: "Cannot move step further in that direction" };
        return { ok: true, doc: moved };
      }
      if (cmd.to.kind === "context") {
        const sid = resolveStepId(doc, cmd);
        if (!sid) return { ok: false, error: "Step not found" };
        const moved = moveStepToContext(doc, sid, cmd.to.context);
        if (!moved) return { ok: false, error: "Invalid step move destination" };
        return {
          ok: true,
          doc: moved.nextDoc,
          selectTarget: { kind: "step", stepId: moved.selectId },
          revealConfigure: false,
        };
      }
      const fromIndex = resolveStepIndex(doc, cmd);
      if (fromIndex < 0 || fromIndex >= doc.steps.length) {
        return { ok: false, error: "Step not found" };
      }
      if (typeof cmd.to.delta === "number") {
        const target = fromIndex + cmd.to.delta;
        if (target < 0 || target >= doc.steps.length) {
          return { ok: false, error: "Cannot move step out of bounds" };
        }
        const nextSteps = [...doc.steps];
        const [moved] = nextSteps.splice(fromIndex, 1);
        nextSteps.splice(target, 0, moved);
        return { ok: true, doc: { ...doc, steps: nextSteps } };
      }
      const sid = doc.steps[fromIndex]?.id;
      const insertIndex = cmd.to.insertIndex ?? fromIndex;
      const reordered = sid ? reorderStepFlat(doc.steps, sid, insertIndex) : null;
      if (!reordered) return { ok: false, error: "Step position unchanged" };
      return { ok: true, doc: { ...doc, steps: reordered } };
    }

    case "duplicate_step": {
      const index = resolveStepIndex(doc, cmd);
      const source = index >= 0 ? doc.steps[index] : undefined;
      if (!source) return { ok: false, error: "Step not found" };
      const newId = createUniqueStepId(
        `${source.id}_copy`,
        doc.steps.map((s) => s.id),
      );
      const cloned: StepDefinition = JSON.parse(JSON.stringify(source)) as StepDefinition;
      cloned.id = newId;
      const nextSteps = [...doc.steps];
      nextSteps.splice(index + 1, 0, cloned);
      const nextPrompts = { ...doc.prompts };
      if (
        source.type === "llm" ||
        source.type === "end" ||
        (source.type === "input" && source.id in doc.prompts)
      ) {
        nextPrompts[newId] = doc.prompts[source.id] ?? "";
      }
      return {
        ok: true,
        doc: { ...doc, steps: nextSteps, prompts: nextPrompts },
        selectTarget: { kind: "step", stepId: newId },
        revealConfigure: true,
      };
    }

    case "delete_step": {
      const sid = resolveStepId(doc, cmd);
      if (!sid) return { ok: false, error: "Step not found" };
      const res = deleteStepInContext(doc, sid);
      if (!res) {
        return {
          ok: false,
          error:
            doc.steps.length <= 1
              ? "Workflow must keep at least one step"
              : `Step "${sid}" not found`,
        };
      }
      return {
        ok: true,
        doc: res.nextDoc,
        removedId: res.removedId,
        fallbackId: res.fallbackId,
        selectTarget: res.fallbackId
          ? { kind: "step", stepId: res.fallbackId }
          : { kind: "workflow" },
        revealConfigure: false,
      };
    }

    case "rename_step": {
      try {
        const nextDoc = renameStepIdAndReferences(doc, cmd.oldId, cmd.newId);
        return {
          ok: true,
          doc: nextDoc,
          selectTarget: { kind: "step", stepId: cmd.newId },
          revealConfigure: true,
        };
      } catch (err) {
        return {
          ok: false,
          error: err instanceof Error ? err.message : String(err),
        };
      }
    }

    case "set_branch_then": {
      return {
        ok: true,
        doc: {
          ...doc,
          steps: applyBranchThen(doc.steps, cmd.tailStepId, cmd.choice),
        },
      };
    }

    case "apply_quick_fix": {
      if (cmd.fix.kind === "set_terminal") {
        const targetId = cmd.fix.targetStepId;
        return {
          ok: true,
          doc: {
            ...doc,
            steps: doc.steps.map((s) =>
              s.id === targetId && s.type !== "end" && s.type !== "branch"
                ? { ...s, terminal: true, next: undefined }
                : s,
            ),
          },
        };
      }
      return {
        ok: true,
        doc: sanitizeDisallowedStepFields(doc, cmd.fix.targetStepId),
      };
    }
  }
}

/**
 * Construct a `WorkflowDocument` + canonical Markdown from a `ParsedWorkflow`,
 * any of the 9 built-in templates, or an existing `WorkflowDocument`.
 */
export function createWorkflow(
  source: StructuredWorkflowSource,
): { doc: WorkflowDocument; markdown: string } {
  if (source.kind === "parsed") {
    const doc = fromParsedWorkflow(source.parsed, source.rawMarkdown);
    return { doc, markdown: toWorkflowMarkdown(doc) };
  }
  if (source.kind === "template") {
    const doc = createTemplateDoc(source);
    return { doc, markdown: toWorkflowMarkdown(doc) };
  }
  return { doc: source.doc, markdown: toWorkflowMarkdown(source.doc) };
}

/**
 * Execute an atomic single command or command batch on either a `WorkflowDocument`
 * or a `{ kind: "draft", rawMarkdown, parsed }` target, emitting canonical Markdown.
 *
 * If any command in a batch fails, prior commands in the batch are rolled back.
 * On unparseable raw drafts (`parsed == null`), only scalar `set_identity` falls back
 * to minimal frontmatter replacement; structural edits fail safely without corrupting YAML.
 */
export function editWorkflow(
  target: WorkflowDocument,
  command: WorkflowCommand | readonly WorkflowCommand[],
): WorkflowEditResult<WorkflowDocument>;
export function editWorkflow(
  target: WorkflowDraftTarget,
  command: WorkflowCommand | readonly WorkflowCommand[],
): WorkflowEditResult<WorkflowDocument | null>;
export function editWorkflow(
  target: WorkflowDocument | WorkflowDraftTarget,
  command: WorkflowCommand | readonly WorkflowCommand[],
): WorkflowEditResult<WorkflowDocument | null> {
  const cmds = Array.isArray(command) ? [...command] : [command as WorkflowCommand];

  if (isWorkflowDraftTarget(target)) {
    const freshParsed = draftHasFreshParsed(target);
    if (!freshParsed) {
      if (cmds.length === 1 && cmds[0].kind === "set_identity") {
        const c = cmds[0];
        const nextName = c.deriveSlug
          ? deriveWorkflowSlug(c.title ?? "workflow", c.existingNames ?? [])
          : c.name;
        const nextMd = applyScalarDraftIdentity(target.rawMarkdown, {
          name: nextName,
          title: c.title,
          model: c.model,
        });
        return { ok: true, doc: null, markdown: nextMd };
      }
      return {
        ok: false,
        doc: null,
        markdown: target.rawMarkdown,
        error: "Workflow YAML has syntax errors or has not been parsed yet",
      };
    }

    let currentDoc = fromParsedWorkflow(freshParsed, target.rawMarkdown);
    let selectTarget: FlowSelectionTarget | undefined;
    let revealConfigure: boolean | undefined;
    let removedId: string | undefined;
    let fallbackId: string | null | undefined;

    for (const cmd of cmds) {
      const res = applySingleCommand(currentDoc, cmd);
      if (!res.ok) {
        return { ok: false, doc: null, markdown: target.rawMarkdown, error: res.error };
      }
      currentDoc = res.doc;
      if (res.selectTarget !== undefined) selectTarget = res.selectTarget;
      if (res.revealConfigure !== undefined) revealConfigure = res.revealConfigure;
      if (res.removedId !== undefined) removedId = res.removedId;
      if (res.fallbackId !== undefined) fallbackId = res.fallbackId;
    }

    return {
      ok: true,
      doc: currentDoc,
      markdown: toWorkflowMarkdown(currentDoc),
      selectTarget,
      revealConfigure,
      removedId,
      fallbackId,
    };
  }

  let currentDoc = target;
  let selectTarget: FlowSelectionTarget | undefined;
  let revealConfigure: boolean | undefined;
  let removedId: string | undefined;
  let fallbackId: string | null | undefined;

  for (const cmd of cmds) {
    const res = applySingleCommand(currentDoc, cmd);
    if (!res.ok) {
      return {
        ok: false,
        doc: target,
        markdown: toWorkflowMarkdown(target),
        error: res.error,
      };
    }
    currentDoc = res.doc;
    if (res.selectTarget !== undefined) selectTarget = res.selectTarget;
    if (res.revealConfigure !== undefined) revealConfigure = res.revealConfigure;
    if (res.removedId !== undefined) removedId = res.removedId;
    if (res.fallbackId !== undefined) fallbackId = res.fallbackId;
  }

  return {
    ok: true,
    doc: currentDoc,
    markdown: toWorkflowMarkdown(currentDoc),
    selectTarget,
    revealConfigure,
    removedId,
    fallbackId,
  };
}
