import { cleanup, computed, effect, reduceMotion, signal, Text, View, type ViewRef } from "nsh";
import { ApprovalCard } from "../../components/ApprovalCard";
import { HumanInputCard } from "../../components/HumanInputCard";
import { L } from "../../lib/i18n";
import { serviceBadgeVariant, serviceStateLabel } from "../../lib/statusFormat";
import { formatDeadlineCountdown } from "../../lib/time";
import { getWorkflows, openRunDetail } from "../../store/appStore";
import type {
  ApprovalRequestRecord,
  HumanInputRequestRecord,
  ManagedServiceStatus,
  WorkflowSummary,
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
  tints,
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
      workflowName: string;
      traceId: string;
      approval: ApprovalRequestRecord;
    }
  | {
      key: string;
      kind: "input";
      expiresAtMs: number;
      expiresAt: string;
      workflowName: string;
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
}) {
  const openKeys = signal<string[]>([]);
  const nowMs = signal(Date.now());
  const exitingEntries = signal<Record<string, NeedsMeEntry>>({});
  const triggerRefs = new Map<string, ViewRef>();
  const exitTimers = new Map<string, ReturnType<typeof setTimeout>>();
  let headingRef: ViewRef | null = null;
  let lastEntriesByKey = new Map<string, NeedsMeEntry>();

  const tick = setInterval(() => {
    nowMs.set(Date.now());
  }, 60_000);
  cleanup(() => {
    clearInterval(tick);
    for (const timer of exitTimers.values()) clearTimeout(timer);
    exitTimers.clear();
  });

  const workflowTitleByName = computed(() => {
    const map = new Map<string, string>();
    for (const wf of props.workflows ?? getWorkflows()) {
      const title = wf.title?.trim();
      if (title) map.set(wf.name, title);
    }
    return map;
  });

  const resolveWorkflowTitle = (workflowName: string): string =>
    workflowTitleByName().get(workflowName) ?? workflowName;

  const sortedLiveEntries = computed<NeedsMeEntry[]>(() => {
    const items: NeedsMeEntry[] = [];
    for (const apr of props.pendingApprovals) {
      items.push({
        key: `apr:${apr.approval_id}`,
        kind: "approval",
        expiresAtMs: parseDeadlineMs(apr.expires_at),
        expiresAt: apr.expires_at,
        workflowName: apr.workflow_name,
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
        workflowName: req.workflow_name,
        traceId: req.trace_id,
        request: req,
      });
    }
    items.sort((a, b) => a.expiresAtMs - b.expiresAtMs || a.key.localeCompare(b.key));
    return items;
  });

  effect(() => {
    const live = sortedLiveEntries();
    const liveKeys = new Set(live.map((e) => e.key));

    // Prune closed/removed keys from open Accordion values.
    const currentOpen = openKeys();
    const filteredOpen = currentOpen.filter((k) => liveKeys.has(k));
    if (filteredOpen.length !== currentOpen.length) {
      openKeys.set(filteredOpen);
    }

    // Animate departing items out smoothly unless reduced motion is enabled.
    for (const [prevKey, prevEntry] of lastEntriesByKey.entries()) {
      if (liveKeys.has(prevKey) || exitTimers.has(prevKey)) continue;
      if (reduceMotion()) continue;
      exitingEntries.update((map) => ({ ...map, [prevKey]: prevEntry }));
      const timer = setTimeout(() => {
        exitTimers.delete(prevKey);
        exitingEntries.update((map) => {
          if (!(prevKey in map)) return map;
          const next = { ...map };
          delete next[prevKey];
          return next;
        });
      }, duration.settle);
      exitTimers.set(prevKey, timer);
    }

    lastEntriesByKey = new Map(live.map((e) => [e.key, e]));
  });

  const renderedEntries = computed<Array<{ entry: NeedsMeEntry; exiting: boolean }>>(() => {
    const live = sortedLiveEntries();
    const liveKeySet = new Set(live.map((e) => e.key));
    const combined: Array<{ entry: NeedsMeEntry; exiting: boolean }> = live.map((entry) => ({
      entry,
      exiting: false,
    }));
    for (const [key, entry] of Object.entries(exitingEntries())) {
      if (!liveKeySet.has(key)) {
        combined.push({ entry, exiting: true });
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
          value={openKeys()}
          onValueChange={(next) => openKeys.set(next)}
          testID="overview-needs-me-accordion"
          accessibilityLabel={L("Needs me", "待我处理")}
        >
          <Each of={renderedEntries()} key={(item) => item.entry.key}>
            {(item, idx) => {
              const entry = () => item().entry;
              const exiting = () => item().exiting;
              const wfTitle = () => resolveWorkflowTitle(entry().workflowName);
              const detailLabel = () =>
                entry().kind === "approval"
                  ? (entry() as Extract<NeedsMeEntry, { kind: "approval" }>).approval.tool_name
                  : (entry() as Extract<NeedsMeEntry, { kind: "input" }>).request.step_id;
              const deadline = () => formatDeadlineCountdown(entry().expiresAt, nowMs());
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
                  open={!exiting()}
                  reveal={!reduceMotion()}
                  content={
                    <View
                      style={{
                        opacity: exiting() ? 0 : 1,
                        transitionProperty: reduceMotion() ? "none" : "opacity",
                        transitionDuration: reduceMotion() ? 0 : duration.settle,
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
                          accessibilityLabel={`${wfTitle()} · ${detailLabel()}`}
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
