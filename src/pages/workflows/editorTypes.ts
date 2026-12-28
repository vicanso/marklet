import { signal } from "nsh";

export type EditorTopTab = "flow" | "tests" | "evals";
export type EditorViewMode = "visual" | "editor";
export type EditorPanelMode = "configure" | "debug";
export type DebugSubMode = "single" | "chat";
export type EditorInputMode = "form" | "json";

export type WorkflowEditorSelectionTarget =
  | { kind: "workflow" }
  | { kind: "start" }
  | { kind: "output" }
  | { kind: "step"; stepId: string };

/**
 * View-local transient state for `WorkflowsPage` editor/debug inputs.
 * Owned by the editor view rather than global store signals so switching
 * tests or mounting isolated workbenches never leaks stale draft inputs.
 */
export function createWorkflowEditorLocalState() {
  const topTab = signal<EditorTopTab>("flow");
  const viewMode = signal<EditorViewMode | null>(null);
  const panelMode = signal<EditorPanelMode>("configure");
  const debugSubMode = signal<DebugSubMode>("single");
  const selectedTarget = signal<WorkflowEditorSelectionTarget>({ kind: "workflow" });
  const capturedKey = signal("");
  const savedMarkdown = signal("");
  const hydratedInputKey = signal("");
  const inputMode = signal<EditorInputMode>("form");
  const formFields = signal<Record<string, string>>({});
  const rawJson = signal("{}");

  function resetAll() {
    topTab.set("flow");
    viewMode.set(null);
    panelMode.set("configure");
    debugSubMode.set("single");
    selectedTarget.set({ kind: "workflow" });
    capturedKey.set("");
    hydratedInputKey.set("");
  }

  return {
    topTab,
    viewMode,
    panelMode,
    debugSubMode,
    selectedTarget,
    capturedKey,
    savedMarkdown,
    hydratedInputKey,
    inputMode,
    formFields,
    rawJson,
    resetAll,
  };
}
