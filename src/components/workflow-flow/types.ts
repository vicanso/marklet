import type { JSX } from "nsh";
import type {
  CreatedStepsPayload,
  EditableWorkflowDoc,
  FlowEdge,
  FlowEdgeKind,
  FlowGeometry,
  FlowSelectionTarget,
  FlowStepGeometry,
  LoopAnnotation,
  ParallelGroupSpan,
  ParallelRole,
  WorkflowDiagnosticIndex,
} from "../../lib/workflowDocument";
import type {
  RunDetail,
  RunRecord,
  StepDefinition,
  StepExecutionRecord,
  UnifiedToolInfo,
  WorkflowDiagnostic,
  WorkflowSummary,
} from "../../store/types";

export type {
  CreatedStepsPayload,
  FlowEdge,
  FlowEdgeKind,
  FlowGeometry,
  FlowSelectionTarget,
  FlowStepGeometry,
  LoopAnnotation,
  ParallelGroupSpan,
  ParallelRole,
};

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
  diagIndex?: WorkflowDiagnosticIndex | null;
  diagnostics?: WorkflowDiagnostic[];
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

export interface LiveFlowOverlay {
  execByStepId: Map<string, StepExecutionRecord[]>;
  latestByStepId: Map<string, StepExecutionRecord>;
  executedStepIds: Set<string>;
  takenEdgeKeys: Set<string>;
  takenToOutput: boolean;
  childRunsByStepId: Map<string, RunRecord[]>;
}
