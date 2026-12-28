import type {
  Actor,
  ApprovalRequestRecord,
  HumanInputRequestRecord,
  RunOrigin,
} from "./protocolTypes";

export type AppSection = "overview" | "sessions" | "workflows" | "tools" | "settings" | "gallery";
export type SettingsTab =
  | "general"
  | "workspaces"
  | "models"
  | "networks"
  | "secrets"
  | "engine"
  | "gallery";
export type WorkflowDirectoryFilter = "all" | "autorun";
export type ToolsTab = "connections" | "tools" | "services";
export type WorkflowPaneTab = "run" | "chat" | "tests" | "evals";

export interface QuickRunLaunchIntent {
  workflow?: string | null;
  workspace?: string | null;
  input?: Record<string, unknown> | null;
  autoFillClipboard?: boolean;
  seq?: number;
}

export interface EvolveDialogLaunchIntent {
  workspaceId?: string;
  workflowName?: string | null;
  requirement?: string;
  seedRunId?: string | null;
  feedbackId?: string | null;
  gapQuery?: string | null;
  sampleInput?: Record<string, unknown> | null;
  seq?: number;
}

export interface RevisionsDialogLaunchIntent {
  workspaceId?: string;
  workflowName?: string | null;
  seq?: number;
}

export interface NeedsMeBase {
  key: string;
  expiresAtMs: number;
  expiresAt: string;
  createdAt: string;
  workspaceId: string;
  workspaceName: string;
  workflowName: string;
  workflowTitle: string;
  actor?: Actor | null;
  origin?: RunOrigin | null;
  source?: string | null;
  traceId: string;
}

export type NeedsMeEntry =
  | (NeedsMeBase & {
      kind: "approval";
      approval: ApprovalRequestRecord;
    })
  | (NeedsMeBase & {
      kind: "input";
      request: HumanInputRequestRecord;
    });

export type RunRecoveryFailureInfo =
  | { kind: "replay_diverged"; stepId: string }
  | { kind: "interrupted_side_effect_unknown"; toolName: string };

export interface EffectiveRunMetrics {
  latencyMs: number;
  totalTokens: number;
  promptTokens: number;
  completionTokens: number;
  cachedPromptTokens: number;
  reasoningTokens: number;
  estimated: boolean;
}
