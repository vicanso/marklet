import { Text, View } from "nsh";
import { ExternalActorBadge, WorkspaceBadge } from "../../components/SqlExecutionCard";
import { L } from "../../lib/i18n";
import {
  cleanSingleLinePreview,
  formatExternalActorLabel,
  isExternalActor,
  resolveWorkspaceName,
} from "../../lib/statusFormat";
import { formatLocalClock, formatVisitBaselineLabel, since } from "../../lib/time";
import { useWorkbenchStore } from "../../store/workbenchStore";
import type { NotableRunEvent, OverviewSinceResponse } from "../../store/types";
import {
  alpha,
  Badge,
  type BadgeVariant,
  Button,
  colors,
  Icon,
  type IconName,
  SettingsGroup,
  SettingsItem,
} from "../../ui";

function notableEventBadge(ev: NotableRunEvent): {
  label: string;
  variant: BadgeVariant;
  icon: IconName;
  tint: string;
} {
  switch (ev.kind) {
    case "approval_expired":
      return {
        label: L("Approval expired", "审批已过期"),
        variant: "warn",
        icon: "clock",
        tint: colors.warn,
      };
    case "recovered":
      return {
        label: L("Recovered", "重启恢复"),
        variant: "info",
        icon: "recover",
        tint: colors.info,
      };
    case "replay_diverged":
      return {
        label: L("Replay diverged", "重放偏离"),
        variant: "danger",
        icon: "alert",
        tint: colors.danger,
      };
    case "interrupted_side_effect_unknown":
      return {
        label: L("Side effect unknown", "副作用状态未知"),
        variant: "danger",
        icon: "shield",
        tint: colors.danger,
      };
    case "external_delegation":
      switch (ev.run_status) {
        case "waiting_approval":
          return {
            label: L("Waiting approval", "等待审批"),
            variant: "warn",
            icon: "clock",
            tint: colors.warn,
          };
        case "waiting_input":
          return {
            label: L("Waiting input", "等待输入"),
            variant: "warn",
            icon: "edit",
            tint: colors.warn,
          };
        case "failed":
        case "rejected":
          return {
            label:
              ev.run_status === "rejected"
                ? L("Delegation rejected", "外部委派已拒绝")
                : L("Delegation failed", "外部委派失败"),
            variant: "danger",
            icon: "alert",
            tint: colors.danger,
          };
        case "cancelled":
          return {
            label: L("Delegation cancelled", "外部委派已取消"),
            variant: "neutral",
            icon: "alert",
            tint: colors.muted,
          };
        case "running":
        case "queued":
          return {
            label:
              ev.run_status === "queued"
                ? L("Delegation queued", "外部委派排队中")
                : L("Delegation running", "外部委派运行中"),
            variant: "info",
            icon: "activity",
            tint: colors.info,
          };
        default:
          return {
            label: L("Delegation completed", "外部委派已完成"),
            variant: "neutral",
            icon: "check",
            tint: colors.up,
          };
      }
    case "autorun_suspended":
      return {
        label: L("Auto-run suspended", "已挂起自动运行"),
        variant: "danger",
        icon: "alert",
        tint: colors.danger,
      };
  }
}

function notableEventSubtitle(ev: NotableRunEvent): string {
  switch (ev.kind) {
    case "approval_expired":
      return ev.tool_name
        ? L(
            `Approval for ${ev.tool_name} expired before a decision`,
            `${ev.tool_name} 审批超时未响应`,
          )
        : L("Approval expired before a decision", "审批超时未响应");
    case "recovered":
      return ev.step_id
        ? L(
            `Engine restarted · resumed at ${ev.step_id} (${formatLocalClock(ev.occurred_at)})`,
            `引擎重启 · ${formatLocalClock(ev.occurred_at)} 从 ${ev.step_id} 继续`,
          )
        : L(
            `Engine restarted · recovered at ${formatLocalClock(ev.occurred_at)}`,
            `引擎重启 · ${formatLocalClock(ev.occurred_at)} 已恢复`,
          );
    case "replay_diverged":
      return ev.step_id
        ? L(`Workflow changed while paused (at ${ev.step_id})`, `暂停期间工作流被修改（位置：${ev.step_id}）`)
        : L("Workflow changed while paused", "暂停期间工作流被修改");
    case "interrupted_side_effect_unknown":
      return ev.tool_name
        ? L(`${ev.tool_name} was running when the engine stopped`, `引擎中断时 ${ev.tool_name} 正在执行`)
        : L("A side-effecting tool was running when the engine stopped", "引擎中断时副作用工具正在执行");
    case "external_delegation": {
      const actorText = formatExternalActorLabel(ev.actor, ev.origin_kind);
      const preview = cleanSingleLinePreview(ev.detail);
      if (ev.run_status === "waiting_approval" || ev.run_status === "waiting_input") {
        return L(
          `Delegated by ${actorText} · waiting for your decision`,
          `由 ${actorText} 委派 · 等待你处理`,
        );
      }
      if (ev.run_status === "failed" || ev.run_status === "rejected") {
        return preview
          ? L(`Delegated by ${actorText} · ${preview}`, `由 ${actorText} 委派 · ${preview}`)
          : L(`External delegation from ${actorText} failed`, `来自 ${actorText} 的外部委派失败`);
      }
      return preview
        ? L(`Delegated by ${actorText} · ${preview}`, `由 ${actorText} 委派 · ${preview}`)
        : L(`External delegation from ${actorText}`, `来自 ${actorText} 的外部委派`);
    }
    case "autorun_suspended": {
      const preview = cleanSingleLinePreview(ev.detail);
      return preview
        ? L(
            `Auto-run paused after repeated failures · ${preview}`,
            `连续失败后已挂起自动运行 · ${preview}`,
          )
        : L(
            "Auto-run suspended after consecutive failures",
            "连续失败达到阈值，已挂起自动运行",
          );
    }
  }
}

/**
 * "Since last visit" summary line with Button counts (not links) + notable event rows below.
 * When there are no notable events, only the summary line renders.
 */
export function OverviewSinceLastVisitSection(props: {
  summary: OverviewSinceResponse | null;
  visitBaseline: string | null;
}) {
  const store = useWorkbenchStore();
  const effectiveSinceIso = () =>
    props.summary?.since ||
    props.visitBaseline ||
    new Date(Date.now() - 24 * 60 * 60 * 1000).toISOString();

  const totalRuns = () => props.summary?.total_runs ?? 0;
  const completedRuns = () => props.summary?.completed_runs ?? 0;
  const failedRuns = () => props.summary?.failed_runs ?? 0;
  const catchUpRuns = () => props.summary?.catch_up_runs ?? 0;
  const notableEvents = () => props.summary?.notable_events ?? [];

  const targetWorkspaceId = () =>
    store.catalog.statsScope() === "workspace" ? store.workspaces.activeWorkspaceId() : "all";

  const jumpToRuns = (opts: {
    status?: "all" | "completed" | "failed";
    catchUp?: boolean;
  }) => {
    void store.shell.openRunsSinceLastVisit({
      since: effectiveSinceIso(),
      status: opts.status ?? "all",
      catchUp: Boolean(opts.catchUp),
      workspaceId: targetWorkspaceId(),
    });
  };

  return (
    <SettingsGroup
      testID="overview-since-last-visit-section"
      compactTitle
      title={L("Since last visit", "自上次查看以来")}
      cardStyle={{ backgroundColor: alpha(colors.text, 0.02) }}
    >
      <View>
        {/* Summary line: baseline label + count Buttons (never link-styled) */}
        <SettingsItem
          compact
          first
          testID="overview-since-summary-row"
          style={{
            flexDirection: "row",
            alignItems: "center",
            flexWrap: "wrap",
            gap: 4,
            paddingVertical: 10,
          }}
        >
          <>
            <Text
              testID="overview-since-baseline-label"
              style={{
                fontSize: 13,
                fontWeight: "500",
                color: colors.muted,
                marginRight: 4,
              }}
            >
              {formatVisitBaselineLabel(props.visitBaseline)}
            </Text>
            <Button
              size="sm"
              variant="ghost"
              label={
                totalRuns() === 1
                  ? L("1 run", "1 次运行")
                  : L(`${totalRuns()} runs`, `${totalRuns()} 次运行`)
              }
              testID="overview-since-count-total"
              onPress={() => jumpToRuns({ status: "all" })}
            />
            <Button
              size="sm"
              variant="ghost"
              label={L(`${completedRuns()} completed`, `${completedRuns()} 已完成`)}
              testID="overview-since-count-completed"
              onPress={() => jumpToRuns({ status: "completed" })}
            />
            <Button
              size="sm"
              variant="ghost"
              tone={failedRuns() > 0 ? "danger" : undefined}
              label={L(`${failedRuns()} failed`, `${failedRuns()} 失败`)}
              testID="overview-since-count-failed"
              onPress={() => jumpToRuns({ status: "failed" })}
            />
            <If when={catchUpRuns() > 0}>
              <Button
                size="sm"
                variant="ghost"
                label={
                  catchUpRuns() === 1
                    ? L("1 catch-up", "1 次补跑")
                    : L(`${catchUpRuns()} catch-ups`, `${catchUpRuns()} 次补跑`)
                }
                testID="overview-since-count-catchups"
                onPress={() => jumpToRuns({ status: "all", catchUp: true })}
              />
            </If>
          </>
        </SettingsItem>

        {/* Notable events below the summary line (omitted completely when empty) */}
        <If when={notableEvents().length > 0}>
          <Each
            of={notableEvents()}
            key={(ev, i) => `${ev.kind}:${ev.workspace_id}:${ev.workflow_name}:${ev.trace_id}:${i}`}
          >
            {(ev) => {
              const meta = () => notableEventBadge(ev());
              const wfLabel = () => ev().workflow_title?.trim() || ev().workflow_name;
              const wsName = () =>
                resolveWorkspaceName(
                  ev().workspace_id,
                  ev().workspace_name,
                  store.workspaces.items(),
                );
              const showWsBadge = () =>
                (store.catalog.statsScope() === "all" || store.workspaces.items().length > 1) &&
                Boolean(wsName());
              const showActorBadge = () =>
                isExternalActor(ev().actor, ev().origin_kind);
              const rowKeySuffix = () =>
                ev().trace_id ? `${ev().kind}-${ev().trace_id}` : `${ev().kind}-${ev().workflow_name}`;
              return (
                <SettingsItem
                  compact
                  testID={`overview-since-event-${rowKeySuffix()}`}
                  onPress={() => {
                    if (ev().trace_id) {
                      void store.shell.openRunDetail(ev().trace_id);
                    } else {
                      void store.shell.openWorkflowEditor(ev().workflow_name, ev().workspace_id);
                    }
                  }}
                  style={{ flexDirection: "row", alignItems: "center" }}
                >
                  <>
                    <Icon name={meta().icon} size={14} tint={meta().tint} />
                    <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                      <View
                        style={{
                          flexDirection: "row",
                          alignItems: "center",
                          flexWrap: "wrap",
                          gap: 6,
                        }}
                      >
                        <Text
                          style={{
                            fontSize: 13.5,
                            fontWeight: "500",
                            color: colors.text,
                            numberOfLines: 1,
                          }}
                        >
                          {wfLabel()}
                        </Text>
                        <Badge size="sm" variant={meta().variant} label={meta().label} />
                        <If when={showWsBadge()}>
                          <WorkspaceBadge
                            name={wsName()}
                            testID={`overview-since-event-ws-${rowKeySuffix()}`}
                          />
                        </If>
                        <If when={showActorBadge()}>
                          <ExternalActorBadge
                            actor={ev().actor}
                            originKind={ev().origin_kind}
                            testID={`overview-since-event-actor-${rowKeySuffix()}`}
                          />
                        </If>
                      </View>
                      <Text style={{ fontSize: 12, color: colors.muted, numberOfLines: 1 }}>
                        {notableEventSubtitle(ev())}
                      </Text>
                    </View>
                    <Text
                      style={{
                        fontSize: 12,
                        color: colors.faint,
                        fontVariant: ["tabular-nums"],
                      }}
                    >
                      {since(ev().occurred_at)}
                    </Text>
                  </>
                </SettingsItem>
              );
            }}
          </Each>
        </If>
      </View>
    </SettingsGroup>
  );
}
