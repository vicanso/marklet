import { cleanup, computed, reduceMotion, signal, Text, View, type ViewRef } from "nsh";
import { ApprovalCard } from "../../components/ApprovalCard";
import { HumanInputCard } from "../../components/HumanInputCard";
import { ExternalActorBadge, WorkspaceBadge } from "../../components/SqlExecutionCard";
import { L } from "../../lib/i18n";
import {
  formatExternalActorLabel,
  isExternalActor,
  resolveWorkspaceName,
  serviceBadgeVariant,
  serviceStateLabel,
} from "../../lib/statusFormat";
import { formatDeadlineCountdown } from "../../lib/time";
import {
  getActiveWorkspaceId,
  getLiveRunRecords,
  getRuns,
  getStatsScope,
  getWorkflows,
  getWorkspaces,
  openRunDetail,
} from "../../store/appStore";
import type {
  Actor,
  ApprovalRequestRecord,
  HumanInputRequestRecord,
  ManagedServiceStatus,
  RunOrigin,
  RunRecord,
  StatsScope,
  WorkflowSummary,
  WorkspaceRecord,
} from "../../store/types";
import {
  Accordion,
  AccordionItem,
  AccordionPanel,
  AccordionTrigger,
  alpha,
  Badge,
  type BadgeVariant,
  Button,
  cardEdge,
  Collapsible,
  colors,
  corner,
  duration,
  Icon,
  Indicator,
  SettingsItem,
  spring,
  tints,
  tracking,
} from "../../ui";

export function MetricCard(props: {
  label: string;
  value: string;
  sub?: string;
  badge?: string;
  badgeVariant?: BadgeVariant;
  testID?: string;
}) {
  return (
    <View
      testID={props.testID}
      style={{
        flex: 1,
        minWidth: 165,
        borderRadius: corner.field,
        borderCurve: "continuous",
        borderWidth: 1,
        borderColor: cardEdge(),
        backgroundColor: alpha(colors.text, 0.02),
        padding: 14,
        gap: 6,
      }}
    >
      <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 6 }}>
        <Text style={{ fontSize: 12.5, color: colors.muted }}>{props.label}</Text>
        <If when={Boolean(props.badge)}>
          <Badge size="sm" variant={props.badgeVariant ?? "neutral"} label={props.badge!} />
        </If>
      </View>
      <Text
        style={{
          fontSize: 22,
          lineHeight: 28,
          letterSpacing: tracking.display,
          fontWeight: "600",
          color: colors.text,
          fontVariant: ["tabular-nums"],
        }}
      >
        {props.value}
      </Text>
      <If when={Boolean(props.sub)}>
        <Text style={{ fontSize: 12, color: colors.faint, numberOfLines: 2 }}>{props.sub!}</Text>
      </If>
    </View>
  );
}

/** Conditional top banner displayed only when one or more Background Services have crashed. */
export function OverviewServiceAlertBanner(props: {
  crashedServices: ManagedServiceStatus[];
  serviceActionId: string | null;
  onRestartService: (svc: ManagedServiceStatus) => void;
  onManageServices: () => void;
}) {
  return (
    <If when={props.crashedServices.length > 0}>
      <View
        testID="overview-service-alert"
        style={{
          borderRadius: corner.field + 2,
          borderCurve: "continuous",
          borderWidth: 1,
          borderColor: alpha(colors.danger, 0.35),
          backgroundColor: tints.danger,
          padding: 14,
          gap: 10,
        }}
      >
        <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 10 }}>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 8, flex: 1, minWidth: 0 }}>
            <Icon name="alert" size={16} tint={colors.danger} />
            <Text style={{ fontSize: 13.5, fontWeight: "600", color: colors.danger, numberOfLines: 1 }}>
              {props.crashedServices.length === 1
                ? L("1 background service crashed", "1 个后台服务异常退出")
                : L(
                    `${props.crashedServices.length} background services crashed`,
                    `${props.crashedServices.length} 个后台服务异常退出`,
                  )}
            </Text>
          </View>
          <Button
            size="sm"
            variant="outline"
            tone="danger"
            label={L("Manage", "管理服务")}
            testID="overview-manage-services-btn"
            onPress={props.onManageServices}
          />
        </View>

        <View style={{ gap: 6 }}>
          <Each of={props.crashedServices} key={(s) => `${s.workspace_id}:${s.id}`}>
            {(svc) => (
              <View
                testID={`overview-service-row-${svc().id}`}
                style={{
                  flexDirection: "row",
                  alignItems: "center",
                  gap: 8,
                  paddingHorizontal: 10,
                  paddingVertical: 8,
                  borderRadius: corner.item,
                  borderCurve: "continuous",
                  backgroundColor: colors.surface,
                  borderWidth: 1,
                  borderColor: cardEdge(),
                }}
              >
                <Indicator status="error" />
                <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                  <View style={{ flexDirection: "row", alignItems: "center", flexWrap: "wrap", gap: 6 }}>
                    <Text style={{ fontSize: 13.5, fontWeight: "500", color: colors.text }}>
                      {svc().name || svc().id}
                    </Text>
                    <Badge
                      size="sm"
                      variant={serviceBadgeVariant(svc().state)}
                      label={serviceStateLabel(svc().state, svc().pid)}
                    />
                    <If when={svc().restart_count > 0}>
                      <Text style={{ fontSize: 12, color: colors.faint, fontVariant: ["tabular-nums"] }}>
                        {L(`${svc().restart_count} restarts`, `已重启 ${svc().restart_count} 次`)}
                      </Text>
                    </If>
                  </View>
                  <If when={Boolean(svc().last_error)}>
                    <Text style={{ fontSize: 12, color: colors.danger, numberOfLines: 1 }}>
                      {svc().last_error!}
                    </Text>
                  </If>
                </View>
                <Button
                  size="sm"
                  variant="ghost"
                  icon="refresh"
                  label={L("Restart", "重启")}
                  loading={props.serviceActionId === svc().id}
                  testID={`overview-service-restart-${svc().id}`}
                  onPress={() => props.onRestartService(svc())}
                />
              </View>
            )}
          </Each>
        </View>
      </View>
    </If>
  );
}

type NeedsMeEntry =
  | {
      key: string;
      kind: "approval";
      expiresAtMs: number;
      expiresAt: string;
      workspaceId: string;
      workspaceName?: string | null;
      workflowName: string;
      workflowTitle?: string | null;
      actor?: Actor | null;
      origin?: RunOrigin | null;
      traceId: string;
      approval: ApprovalRequestRecord;
    }
  | {
      key: string;
      kind: "input";
      expiresAtMs: number;
      expiresAt: string;
      workspaceId: string;
      workspaceName?: string | null;
      workflowName: string;
      workflowTitle?: string | null;
      actor?: Actor | null;
      origin?: RunOrigin | null;
      traceId: string;
      request: HumanInputRequestRecord;
    };

function parseDeadlineMs(iso?: string | null): number {
  if (!iso) return Number.MAX_SAFE_INTEGER;
  const ms = Date.parse(iso);
  return Number.isFinite(ms) ? ms : Number.MAX_SAFE_INTEGER;
}

/**
 * Triage list of pending Approval Gates and Human Input Steps sorted soonest-deadline first.
 * Each item is an Accordion collapsed by default; expanding embeds ApprovalCard / HumanInputCard + Open run.
 */
export function OverviewNeedsMeSection(props: {
  pendingApprovals: ApprovalRequestRecord[];
  pendingHumanInputs: HumanInputRequestRecord[];
  workflows?: WorkflowSummary[];
  workspaces?: WorkspaceRecord[];
  statsScope?: StatsScope;
  liveRunRecords?: Record<string, RunRecord>;
  runs?: RunRecord[];
}) {
  const openKeys = signal<string[]>([]);
  const nowMs = signal(Date.now());
  const exitRevision = signal(0);
  const triggerRefs = new Map<string, ViewRef>();
  const activeExits = new Map<
    string,
    { entry: NeedsMeEntry; timer: ReturnType<typeof setTimeout> }
  >();
  let headingRef: ViewRef | null = null;
  let lastEntriesByKey = new Map<string, NeedsMeEntry>();
  const scopeKey = () =>
    `${getActiveWorkspaceId()}:${props.statsScope ?? getStatsScope()}`;
  let lastScopeKey = scopeKey();

  const clearExitTimers = () => {
    for (const active of activeExits.values()) clearTimeout(active.timer);
    activeExits.clear();
  };

  const tick = setInterval(() => {
    nowMs.set(Date.now());
  }, 60_000);
  cleanup(() => {
    clearInterval(tick);
    clearExitTimers();
  });

  const workflowTitleByName = computed(() => {
    const map = new Map<string, string>();
    for (const wf of props.workflows ?? getWorkflows()) {
      const title = wf.title?.trim();
      if (title) map.set(wf.name, title);
    }
    return map;
  });

  const resolveWorkflowTitle = (entry: NeedsMeEntry): string => {
    const inline = entry.workflowTitle?.trim();
    if (inline) return inline;
    if (props.workflows || entry.workspaceId === getActiveWorkspaceId()) {
      return workflowTitleByName().get(entry.workflowName) ?? entry.workflowName;
    }
    return entry.workflowName;
  };

  const workspacesList = () => props.workspaces ?? getWorkspaces();
  const effectiveScope = () => props.statsScope ?? getStatsScope();
  const liveRunMap = () => props.liveRunRecords ?? getLiveRunRecords();
  const runsList = () => props.runs ?? getRuns();

  const sortedLiveEntries = computed<NeedsMeEntry[]>(() => {
    const items: NeedsMeEntry[] = [];
    for (const apr of props.pendingApprovals) {
      items.push({
        key: `apr:${apr.approval_id}`,
        kind: "approval",
        expiresAtMs: parseDeadlineMs(apr.expires_at),
        expiresAt: apr.expires_at,
        workspaceId: apr.workspace_id,
        workspaceName: apr.workspace_name,
        workflowName: apr.workflow_name,
        workflowTitle: apr.workflow_title,
        actor: apr.actor,
        origin: apr.origin,
        traceId: apr.trace_id,
        approval: apr,
      });
    }
    for (const req of props.pendingHumanInputs) {
      items.push({
        key: `inp:${req.request_id}`,
        kind: "input",
        expiresAtMs: parseDeadlineMs(req.expires_at),
        expiresAt: req.expires_at,
        workspaceId: req.workspace_id,
        workspaceName: req.workspace_name,
        workflowName: req.workflow_name,
        workflowTitle: req.workflow_title,
        actor: req.actor,
        origin: req.origin,
        traceId: req.trace_id,
        request: req,
      });
    }
    items.sort((a, b) => a.expiresAtMs - b.expiresAtMs || a.key.localeCompare(b.key));
    return items;
  });

  const liveKeySet = computed(() => new Set(sortedLiveEntries().map((e) => e.key)));
  const activeOpenKeys = computed(() => {
    const keys = liveKeySet();
    return openKeys().filter((k) => keys.has(k));
  });

  const renderedEntries = computed<Array<{ entry: NeedsMeEntry; exiting: boolean }>>(() => {
    void exitRevision();
    const currentScopeKey = scopeKey();
    const live = sortedLiveEntries();
    const liveKeys = new Set(live.map((e) => e.key));

    if (currentScopeKey !== lastScopeKey) {
      lastScopeKey = currentScopeKey;
      clearExitTimers();
      lastEntriesByKey = new Map(live.map((e) => [e.key, e]));
      return live.map((entry) => ({ entry, exiting: false }));
    }

    for (const key of liveKeys) {
      const reviving = activeExits.get(key);
      if (reviving) {
        clearTimeout(reviving.timer);
        activeExits.delete(key);
      }
    }

    const exitDurationMs = reduceMotion() ? duration.fade : 360;
    for (const [prevKey, prevEntry] of lastEntriesByKey.entries()) {
      if (liveKeys.has(prevKey) || activeExits.has(prevKey)) continue;
      const timer = setTimeout(() => {
        if (activeExits.delete(prevKey)) {
          exitRevision.update((n) => n + 1);
        }
      }, exitDurationMs);
      activeExits.set(prevKey, { entry: prevEntry, timer });
    }

    lastEntriesByKey = new Map(live.map((e) => [e.key, e]));

    const combined: Array<{ entry: NeedsMeEntry; exiting: boolean }> = live.map((entry) => ({
      entry,
      exiting: false,
    }));
    for (const [key, active] of activeExits.entries()) {
      if (!liveKeys.has(key)) {
        combined.push({ entry: active.entry, exiting: true });
      }
    }
    combined.sort(
      (a, b) =>
        a.entry.expiresAtMs - b.entry.expiresAtMs || a.entry.key.localeCompare(b.entry.key),
    );
    return combined;
  });

  const moveFocusAfterResolve = (resolvedKey: string) => {
    const current = sortedLiveEntries();
    const idx = current.findIndex((e) => e.key === resolvedKey);
    const remaining = current.filter((e) => e.key !== resolvedKey);
    const nextEntry =
      remaining.length === 0
        ? null
        : remaining[Math.min(Math.max(idx, 0), remaining.length - 1)];
    queueMicrotask(() => {
      if (nextEntry) {
        triggerRefs.get(nextEntry.key)?.focus();
      } else {
        headingRef?.focus();
      }
    });
  };

  const totalCount = () => sortedLiveEntries().length;

  return (
    <View testID="overview-needs-me-section" style={{ gap: 8 }}>
      <View
        style={{
          flexDirection: "row",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 8,
        }}
      >
        <View
          ref={(r) => {
            headingRef = r;
          }}
          focusable
          role="header"
          testID="overview-needs-me-heading"
          style={{ flexDirection: "row", alignItems: "center", gap: 8 }}
        >
          <Text style={{ fontSize: 13, fontWeight: "600", color: colors.muted }}>
            {L("Needs me", "待我处理")}
          </Text>
        </View>
        <If
          when={totalCount() > 0}
          else={<Badge size="sm" variant="neutral" label={L("All clear", "暂无待办")} />}
        >
          <Badge
            size="sm"
            variant="warn"
            label={L(`${totalCount()} waiting`, `${totalCount()} 项待处理`)}
          />
        </If>
      </View>

      <If
        when={renderedEntries().length > 0}
        else={
          <View
            style={{
              borderRadius: corner.field,
              borderCurve: "continuous",
              borderWidth: 1,
              borderColor: cardEdge(),
              backgroundColor: alpha(colors.text, 0.02),
              overflow: "hidden",
            }}
          >
            <SettingsItem
              compact
              first
              style={{ paddingVertical: 14, flexDirection: "row", alignItems: "center" }}
            >
              <>
                <Indicator status="done" />
                <Text style={{ fontSize: 13.5, color: colors.muted }}>
                  {L(
                    "No pending approvals or human inputs right now.",
                    "当前没有需要审批或填写人工输入的工作流运行。",
                  )}
                </Text>
              </>
            </SettingsItem>
          </View>
        }
      >
        <Accordion
          multiple
          value={activeOpenKeys()}
          onValueChange={(next) => openKeys.set(next)}
          testID="overview-needs-me-accordion"
          accessibilityLabel={L("Needs me", "待我处理")}
        >
          <Each of={renderedEntries()} key={(item) => item.entry.key}>
            {(item, idx) => {
              const entry = () => item().entry;
              const exiting = () => item().exiting;
              const wfTitle = () => resolveWorkflowTitle(entry());
              const wsName = () =>
                resolveWorkspaceName(
                  entry().workspaceId,
                  entry().workspaceName,
                  workspacesList(),
                );
              const showWsBadge = () =>
                (effectiveScope() === "all" || workspacesList().length > 1) &&
                Boolean(wsName());
              const matchedRun = () =>
                liveRunMap()[entry().traceId] ??
                runsList().find((r) => r.trace_id === entry().traceId);
              const entryActor = () => entry().actor ?? matchedRun()?.actor ?? null;
              const entryOriginKind = () =>
                entry().origin?.kind ?? matchedRun()?.origin?.kind ?? null;
              const entrySource = () => matchedRun()?.source ?? null;
              const showActorBadge = () =>
                isExternalActor(entryActor(), entryOriginKind(), entrySource());
              const detailLabel = () =>
                entry().kind === "approval"
                  ? (entry() as Extract<NeedsMeEntry, { kind: "approval" }>).approval.tool_name
                  : (entry() as Extract<NeedsMeEntry, { kind: "input" }>).request.step_id;
              const deadline = () => formatDeadlineCountdown(entry().expiresAt, nowMs());
              const triggerA11yLabel = () => {
                const parts = [wfTitle(), detailLabel()];
                if (showWsBadge()) parts.push(wsName());
                if (showActorBadge()) {
                  parts.push(
                    formatExternalActorLabel(
                      entryActor(),
                      entryOriginKind(),
                      entrySource(),
                    ),
                  );
                }
                return parts.join(" · ");
              };
              const itemTestID = () => {
                if (exiting()) return undefined;
                return entry().kind === "approval"
                  ? `overview-pending-apr-${(entry() as Extract<NeedsMeEntry, { kind: "approval" }>).approval.approval_id}`
                  : `overview-pending-input-${(entry() as Extract<NeedsMeEntry, { kind: "input" }>).request.request_id}`;
              };
              const triggerTestID = () => {
                if (exiting()) return undefined;
                return entry().kind === "approval"
                  ? `overview-needs-me-trigger-apr-${(entry() as Extract<NeedsMeEntry, { kind: "approval" }>).approval.approval_id}`
                  : `overview-needs-me-trigger-inp-${(entry() as Extract<NeedsMeEntry, { kind: "input" }>).request.request_id}`;
              };

              return (
                <Collapsible
                  open={reduceMotion() ? true : !exiting()}
                  reveal={!reduceMotion()}
                  revealSpring={spring.surface}
                  content={
                    <View
                      style={{
                        pointerEvents: exiting() ? "none" : "auto",
                        opacity: exiting() ? 0 : 1,
                        transitionProperty: "opacity",
                        transitionDuration: reduceMotion() ? duration.fade : duration.settle,
                        transitionTimingFunction: "ease-out",
                      }}
                    >
                      <AccordionItem
                        value={entry().key}
                        first={idx() === 0}
                        testID={itemTestID()}
                      >
                        <AccordionTrigger
                          triggerRef={(r) => {
                            if (!exiting()) {
                              triggerRefs.set(entry().key, r);
                            }
                          }}
                          testID={triggerTestID()}
                          icon={entry().kind === "approval" ? "shield" : "edit"}
                          title={wfTitle()}
                          subtitle={detailLabel()}
                          accessibilityLabel={triggerA11yLabel()}
                          badge={
                            <If when={showWsBadge() || showActorBadge()}>
                              <View
                                style={{
                                  flexDirection: "row",
                                  alignItems: "center",
                                  gap: 6,
                                  flexShrink: 0,
                                }}
                              >
                                <If when={showWsBadge()}>
                                  <WorkspaceBadge
                                    name={wsName()}
                                    testID={
                                      exiting()
                                        ? undefined
                                        : `overview-needs-me-ws-${entry().key}`
                                    }
                                  />
                                </If>
                                <If when={showActorBadge()}>
                                  <ExternalActorBadge
                                    actor={entryActor()}
                                    originKind={entryOriginKind()}
                                    source={entrySource()}
                                    testID={
                                      exiting()
                                        ? undefined
                                        : `overview-needs-me-actor-${entry().key}`
                                    }
                                  />
                                </If>
                              </View>
                            </If>
                          }
                          trailing={
                            <If when={Boolean(deadline())}>
                              <Text
                                testID={
                                  exiting() ? undefined : `overview-needs-me-deadline-${entry().key}`
                                }
                                style={{
                                  fontSize: 12,
                                  color: deadline()?.isFinalHour ? colors.danger : colors.muted,
                                  fontWeight: deadline()?.isFinalHour ? "500" : "400",
                                  fontVariant: ["tabular-nums"],
                                }}
                              >
                                {deadline()!.shortRemaining}
                              </Text>
                            </If>
                          }
                        />
                        <AccordionPanel reveal={!reduceMotion()}>
                          <If when={entry().kind === "approval"}>
                            <ApprovalCard
                              approval={
                                (entry() as Extract<NeedsMeEntry, { kind: "approval" }>).approval
                              }
                              embedded
                              onResolved={() => moveFocusAfterResolve(entry().key)}
                              secondaryAction={
                                <Button
                                  size="sm"
                                  variant="ghost"
                                  label={L("Open run", "打开运行")}
                                  testID={
                                    exiting()
                                      ? undefined
                                      : `overview-apr-open-run-${(entry() as Extract<NeedsMeEntry, { kind: "approval" }>).approval.approval_id}`
                                  }
                                  onPress={() => void openRunDetail(entry().traceId)}
                                />
                              }
                            />
                          </If>
                          <If when={entry().kind === "input"}>
                            <HumanInputCard
                              request={
                                (entry() as Extract<NeedsMeEntry, { kind: "input" }>).request
                              }
                              embedded
                              onResolved={() => moveFocusAfterResolve(entry().key)}
                              secondaryAction={
                                <Button
                                  size="sm"
                                  variant="ghost"
                                  label={L("Open run", "打开运行")}
                                  testID={
                                    exiting()
                                      ? undefined
                                      : `overview-input-open-run-${(entry() as Extract<NeedsMeEntry, { kind: "input" }>).request.request_id}`
                                  }
                                  onPress={() => void openRunDetail(entry().traceId)}
                                />
                              }
                            />
                          </If>
                        </AccordionPanel>
                      </AccordionItem>
                    </View>
                  }
                />
              );
            }}
          </Each>
        </Accordion>
      </If>
    </View>
  );
}
