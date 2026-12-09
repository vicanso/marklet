import type {
  ApprovalRequestRecord,
  AutorunStreakTransition,
  HumanInputRequestRecord,
  RunRecord,
  WorkflowSummary,
} from "../store/types";
import { L } from "./i18n";
import type { NotificationPrefs } from "./preferences";
import { cleanSingleLinePreview } from "./statusFormat";

export interface SystemNotificationPlan {
  id: string;
  title: string;
  body: string;
  silent: boolean;
  requestAttention: boolean;
}

/**
 * Top-level non-debug/non-eval runs that fail trigger a desktop notification
 * (sub-runs and interactive debug/eval traces already report to their parent or editor).
 */
export function shouldNotifyFailedRun(
  run: Pick<RunRecord, "status" | "parent_trace_id" | "source" | "origin">,
): boolean {
  if (run.status !== "failed") return false;
  if (run.parent_trace_id) return false;
  const kind = (run.origin?.kind || run.source || "").trim().toLowerCase();
  if (kind === "debug" || kind === "eval") return false;
  return true;
}

function resolveWorkflowLabel(
  workflowName: string,
  workflows: readonly Pick<WorkflowSummary, "name" | "title">[],
): string {
  const wf = workflows.find((w) => w.name === workflowName);
  const title = wf?.title?.trim();
  return title || workflowName;
}

function truncatePreview(text: string, maxLen: number): string {
  const trimmed = text.trim();
  if (!trimmed || trimmed.length <= maxLen) return trimmed;
  return `${trimmed.slice(0, maxLen).trimEnd()}…`;
}

/**
 * Builds an OS notification payload for a failed top-level workflow run, or `null` if suppressed.
 *
 * When `streakTransition` is present (automatic `schedule` / `webhook` / `file_watch` Runs):
 * - 1st consecutive failure (`consecutive_failures === 1 && !suspended`): standard failure copy.
 * - 2nd failure (or already suspended without `newly_suspended`): silent (`null`).
 * - 3rd failure (`newly_suspended === true`): single Auto-run Suspension notification.
 */
export function planFailureNotification(
  run: Pick<
    RunRecord,
    | "trace_id"
    | "workspace_id"
    | "workflow_name"
    | "status"
    | "error"
    | "parent_trace_id"
    | "source"
    | "origin"
  >,
  prefs: NotificationPrefs,
  workflows: readonly Pick<WorkflowSummary, "name" | "title">[] = [],
  streakTransition?: AutorunStreakTransition | null,
): SystemNotificationPlan | null {
  if (!shouldNotifyFailedRun(run) || prefs.mode === "muted" || !prefs.onFailure) {
    return null;
  }
  const wfLabel = resolveWorkflowLabel(run.workflow_name, workflows);
  const err = truncatePreview(cleanSingleLinePreview(run.error), 140);

  if (streakTransition) {
    if (streakTransition.newly_suspended) {
      const count = streakTransition.consecutive_failures;
      const prefix = L(`${count} consecutive failures`, `连续失败 ${count} 次`);
      return {
        id: `suspend:${run.workspace_id}:${run.workflow_name}`,
        title: L(`Auto-run suspended: ${wfLabel}`, `已挂起 ${wfLabel} 的自动运行`),
        body: err ? `${prefix} · ${err}` : prefix,
        silent: prefs.mode === "silent",
        requestAttention: prefs.mode === "enabled",
      };
    }
    if (streakTransition.consecutive_failures !== 1 || streakTransition.suspended) {
      return null;
    }
  }

  return {
    id: `trace:${run.trace_id}`,
    title: L("Marklet Run Failed", "Marklet 任务运行失败"),
    body: err ? `${wfLabel} · ${err}` : L(`${wfLabel} failed`, `${wfLabel} 运行失败`),
    silent: prefs.mode === "silent",
    requestAttention: prefs.mode === "enabled",
  };
}

/** Builds an OS notification payload for a tool approval request, or `null` if suppressed. */
export function planApprovalNotification(
  apr: Pick<ApprovalRequestRecord, "trace_id" | "workflow_name" | "tool_name">,
  prefs: NotificationPrefs,
  workflows: readonly Pick<WorkflowSummary, "name" | "title">[] = [],
): SystemNotificationPlan | null {
  if (prefs.mode === "muted" || !prefs.onApproval) {
    return null;
  }
  const wfLabel = resolveWorkflowLabel(apr.workflow_name, workflows);
  return {
    id: `trace:${apr.trace_id}`,
    title: L("Marklet Approval Required", "Marklet 需要授权审批"),
    body: L(
      `${wfLabel} wants to run ${apr.tool_name}`,
      `${wfLabel} 请求授权运行 ${apr.tool_name}`,
    ),
    silent: prefs.mode === "silent",
    requestAttention: prefs.mode === "enabled",
  };
}

/** Builds an OS notification payload for an expired tool approval, or `null` if suppressed. */
export function planApprovalExpiredNotification(
  apr: Pick<
    ApprovalRequestRecord,
    "approval_id" | "workflow_name" | "tool_name" | "status" | "decided_by"
  >,
  prefs: NotificationPrefs,
  workflows: readonly Pick<WorkflowSummary, "name" | "title">[] = [],
): SystemNotificationPlan | null {
  if (apr.status !== "expired" || apr.decided_by !== "system:timeout") {
    return null;
  }
  if (prefs.mode === "muted" || !prefs.onApproval) {
    return null;
  }
  const wfLabel = resolveWorkflowLabel(apr.workflow_name, workflows);
  return {
    id: `apr-expired:${apr.approval_id}`,
    title: L("Marklet Approval Expired", "Marklet 审批已过期"),
    body: L(
      `${wfLabel} · ${apr.tool_name} expired before a decision was made`,
      `${wfLabel} · ${apr.tool_name} 等待超时，运行已结束`,
    ),
    silent: prefs.mode === "silent",
    requestAttention: prefs.mode === "enabled",
  };
}

/** Builds an OS notification payload for a human input wait, or `null` if suppressed. */
export function planHumanInputNotification(
  req: Pick<HumanInputRequestRecord, "trace_id" | "workflow_name" | "step_id" | "prompt">,
  prefs: NotificationPrefs,
  workflows: readonly Pick<WorkflowSummary, "name" | "title">[] = [],
): SystemNotificationPlan | null {
  if (prefs.mode === "muted" || !prefs.onApproval) {
    return null;
  }
  const wfLabel = resolveWorkflowLabel(req.workflow_name, workflows);
  const promptText = truncatePreview(cleanSingleLinePreview(req.prompt), 120);
  return {
    id: `trace:${req.trace_id}`,
    title: L("Marklet Input Required", "Marklet 需要人工输入"),
    body: promptText
      ? `${wfLabel} · ${promptText}`
      : L(
          `${wfLabel} is waiting for input (${req.step_id})`,
          `${wfLabel} 等待人工输入（${req.step_id}）`,
        ),
    silent: prefs.mode === "silent",
    requestAttention: prefs.mode === "enabled",
  };
}
