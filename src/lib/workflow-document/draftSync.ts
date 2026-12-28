import type { ParsedWorkflow } from "../../store/types";
import type { FlowSelectionTarget } from "./flowTopology";
import { type InputFieldSchemaRow, inputSchemaToRows, type WorkflowDocument } from "./schemaAndVars";
import { fromParsedWorkflow, toWorkflowMarkdown } from "./serializer";

export type DraftSyncOutcome =
  | { kind: "noop" }
  | { kind: "unparseable"; switchedWorkflow: boolean }
  | {
      kind: "hydrated";
      doc: WorkflowDocument;
      inputRows: InputFieldSchemaRow[];
      enumDrafts: Record<number, string>;
      target: FlowSelectionTarget;
      switchedWorkflow: boolean;
    };

export interface WorkflowDraftSync {
  reconcile(input: {
    workflowName: string | null;
    rawMarkdown: string;
    parsed: ParsedWorkflow | null;
    activeTarget: FlowSelectionTarget;
    hasCurrentDoc: boolean;
  }): DraftSyncOutcome;
  serializeCommit(doc: WorkflowDocument): string;
  markEmitted(markdown: string): void;
}

/**
 * Encapsulates bidirectional Visual <-> Markdown draft synchronization, CRLF normalization,
 * local serialization echo suppression, stale `parsed.raw_markdown` tracking, and fallback
 * of invalidated step selections when an external source edit removes a step.
 */
export function createWorkflowDraftSync(): WorkflowDraftSync {
  let lastEmittedMarkdown: string | null = null;
  let lastWorkflowName: string | null = null;
  let lastWasStaleParsed = false;

  return {
    reconcile(input) {
      const wfName = input.workflowName;
      const raw = input.rawMarkdown;
      const parsed = input.parsed;

      const normRaw = raw.replace(/\r\n/g, "\n").replace(/\r/g, "\n");
      const parsedRaw =
        typeof parsed?.raw_markdown === "string"
          ? parsed.raw_markdown.replace(/\r\n/g, "\n").replace(/\r/g, "\n")
          : null;
      const isStaleParsed = parsedRaw !== null && parsedRaw !== normRaw;

      const switchedWorkflow = wfName !== lastWorkflowName;
      if (
        !switchedWorkflow &&
        raw === lastEmittedMarkdown &&
        !lastWasStaleParsed &&
        input.hasCurrentDoc
      ) {
        return { kind: "noop" };
      }

      lastWorkflowName = wfName;
      if (!parsed) {
        lastWasStaleParsed = false;
        return { kind: "unparseable", switchedWorkflow };
      }

      const doc = fromParsedWorkflow(parsed, raw);
      lastEmittedMarkdown = raw;
      lastWasStaleParsed = isStaleParsed;

      const inputRows = inputSchemaToRows(doc.input_schema);
      const enumDrafts: Record<number, string> = {};
      inputRows.forEach((r, i) => {
        enumDrafts[i] = r.enumValues.join(", ");
      });

      const activeStepId =
        input.activeTarget.kind === "step" ? input.activeTarget.stepId : null;
      const targetInvalidStep =
        activeStepId !== null && !doc.steps.some((s) => s.id === activeStepId);
      const nextTarget: FlowSelectionTarget =
        switchedWorkflow || targetInvalidStep ? { kind: "workflow" } : input.activeTarget;

      return {
        kind: "hydrated",
        doc,
        inputRows,
        enumDrafts,
        target: nextTarget,
        switchedWorkflow,
      };
    },
    serializeCommit(doc) {
      const md = toWorkflowMarkdown(doc);
      lastEmittedMarkdown = md;
      lastWasStaleParsed = false;
      return md;
    },
    markEmitted(markdown) {
      lastEmittedMarkdown = markdown;
      lastWasStaleParsed = false;
    },
  };
}
