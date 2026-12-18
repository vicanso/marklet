import type { JSX } from "nsh";
import type { EditableWorkflowDoc } from "../../lib/workflowSerializer";
import type {
  ParsedWorkflow,
  RunDetail,
  RunRecord,
  StepDefinition,
  StepExecutionRecord,
  UnifiedToolInfo,
  WorkflowDiagnostic,
  WorkflowSummary,
} from "../../store/types";

export type FlowSelectionTarget =
  | { kind: "workflow" }
  | { kind: "start" }
  | { kind: "output" }
  | { kind: "step"; stepId: string };

export interface CreatedStepsPayload {
  steps: StepDefinition[];
  prompts: Record<string, string>;
  selectId: string;
}

export interface WorkflowStepDragPayload {
  kind: "marklet-workflow-step";
  stepId: string;
  stepType: StepDefinition["type"];
  sourceIndex: number;
}

export function isWorkflowStepDragPayload(value: unknown): value is WorkflowStepDragPayload {
  return (
    typeof value === "object" &&
    value !== null &&
    (value as { kind?: unknown }).kind === "marklet-workflow-step" &&
    typeof (value as { stepId?: unknown }).stepId === "string"
  );
}

export interface WorkflowFlowCanvasProps {
  doc: EditableWorkflowDoc;
  selectedTarget?: FlowSelectionTarget | null;
  onSelectTarget?: (target: FlowSelectionTarget) => void;
  diagnostics?: WorkflowDiagnostic[];
  parsed?: ParsedWorkflow | null;
  tools?: UnifiedToolInfo[];
  workflows?: WorkflowSummary[];
  onInsertAt?: (
    insertIndex: number,
    created: { steps: StepDefinition[]; prompts: Record<string, string>; selectId: string },
  ) => void;
  onApplyDocMutation?: (nextDoc: EditableWorkflowDoc, selectStepId?: string | null) => void;
  onReorder?: (fromIndex: number, toIndex: number) => void;
  onDuplicateStep?: (index: number) => void;
  onDeleteStep?: (index: number) => void;
  onConvertToMultiStep?: () => void;
  onChangeSinglePrompt?: (markdown: string) => void;
  readOnly?: boolean;
  liveRunDetail?: RunDetail | null;
  expandedStepIds?: string[];
  onToggleExpandStep?: (stepId: string) => void;
  renderExpandedStepDetail?: (
    stepId: string,
    getExecRecord: () => StepExecutionRecord | null,
    getChildRuns: () => RunRecord[],
  ) => JSX.Element | null;
  compact?: boolean;
}

export type FlowEdgeKind = "fallthrough" | "branch" | "next" | "loop" | "error" | "limit";

export interface FlowEdge {
  id: string;
  kind: FlowEdgeKind;
  fromIndex: number;
  toIndex: number | "output";
  fromStepId: string;
  toStepId: string;
  label?: string;
  lane: number;
  isBackEdge: boolean;
}

export interface ParallelGroupSpan {
  id: string;
  group: string;
  startIndex: number;
  endIndex: number;
  stepIds: string[];
}

export interface LoopAnnotation {
  loopEdgeId: string;
  fromStepId: string;
  toStepId: string;
  fromIndex: number;
  toIndex: number;
  budgetStepId?: string;
  maxVisits?: number;
  onLimit?: string;
  labelEn: string;
  labelZh: string;
}

export type ParallelRole = "single" | "start" | "middle" | "end";

export interface FlowStepGeometry {
  step: StepDefinition;
  index: number;
  displayLabel: string;
  parallelGroup: string | null;
  parallelSpanIndex: number | null;
  parallelRole: ParallelRole | null;
  isFanOut: boolean;
  fanOutConcurrency: number | null;
  isTerminal: boolean;
  isLoopEntry: boolean;
  loopBudget: { maxVisits?: number; onLimit?: string; labelEn: string; labelZh: string } | null;
  fallsThroughToNext: boolean;
  hasIncomingFallthrough: boolean;
  connectsToOutput: boolean;
  outgoingEdges: FlowEdge[];
}

export interface FlowGeometry {
  nodes: FlowStepGeometry[];
  edges: FlowEdge[];
  forwardEdges: FlowEdge[];
  loopEdges: FlowEdge[];
  parallelSpans: ParallelGroupSpan[];
  loopAnnotations: LoopAnnotation[];
  forwardLaneCount: number;
  loopLaneCount: number;
  hasParallelBracket: boolean;
  anyConnectsToOutput: boolean;
}

export interface LiveFlowOverlay {
  execByStepId: Map<string, StepExecutionRecord[]>;
  latestByStepId: Map<string, StepExecutionRecord>;
  executedStepIds: Set<string>;
  takenEdgeKeys: Set<string>;
  takenToOutput: boolean;
  childRunsByStepId: Map<string, RunRecord[]>;
}
