import { Scroll, signal, Text, View } from "nsh";
import { ScheduleEditorDialog } from "../components/ScheduleEditorDialog";
import { ServiceEditorDialog } from "../components/ServiceEditorDialog";
import { L } from "../lib/i18n";
import { getEditorFontSize } from "../lib/preferences";
import { formatUpcoming, since } from "../lib/time";
import {
  deleteManagedService,
  deleteScheduledJob,
  getActiveWorkspaceId,
  getManagedServices,
  getScheduledJobs,
  getSchedulesYamlDraft,
  getScheduleStatuses,
  getServiceStatuses,
  isSidebarOpen,
  openRunDetail,
  openWorkflowEditor,
  refreshScheduledJobs,
  refreshSchedules,
  refreshServices,
  restartManagedService,
  saveSchedulesYaml,
  setSchedulesYamlDraft,
  setSidebarOpen,
  startManagedService,
  startWorkflowRun,
  stopManagedService,
  toggleManagedService,
  toggleScheduledJob,
  toggleWorkflowSchedule,
  triggerScheduledJob,
} from "../store/appStore";
import type {
  ManagedServiceConfig,
  ManagedServiceStatus,
  RunStatus,
  ScheduledJobConfig,
  ScheduleInputSpec,
  ScheduleStatusItem,
  ServiceRestartPolicy,
  ServiceRunState,
  TokenBudgetStatus,
} from "../store/types";
import {
  alpha,
  Badge,
  type BadgeVariant,
  Button,
  CodeBlock,
  CodeEditor,
  Column,
  colors,
  confirmDestructiveAction,
  IconButton,
  Indicator,
  type IndicatorStatus,
  mono,
  PageBar,
  pushToast,
  Segmented,
  SettingsGroup,
  SettingsItem,
  Switch,
} from "../ui";

function statusToIndicator(status?: RunStatus | null): IndicatorStatus {
  switch (status) {
    case "running":
      return "running";
    case "waiting_approval":
      return "waiting";
    case "completed":
      return "done";
    case "failed":
    case "rejected":
      return "error";
    case "cancelled":
    default:
      return "idle";
  }
}

function statusBadgeVariant(status?: RunStatus | null): BadgeVariant {
  switch (status) {
    case "completed":
      return "info";
    case "waiting_approval":
      return "warn";
    case "failed":
    case "rejected":
      return "danger";
    default:
      return "neutral";
  }
}

function statusLabel(status?: RunStatus | null): string {
  switch (status) {
    case "running":
      return L("Running", "运行中");
    case "waiting_approval":
      return L("Waiting approval", "待审批");
    case "completed":
      return L("Completed", "已完成");
    case "failed":
      return L("Failed", "已失败");
    case "rejected":
      return L("Rejected", "已拒绝");
    case "cancelled":
      return L("Cancelled", "已取消");
    default:
      return L("Pending", "未运行");
  }
}

function jobTargetLabel(job: ScheduledJobConfig): string {
  if (job.target === "bash") return "bash";
  if (job.target === "ts") return `ts:${job.runtime ?? "sandbox"}`;
  return `tool:${job.tool_name ?? "unknown"}`;
}

function jobPreview(job: ScheduledJobConfig): string {
  if (job.target === "bash") {
    if (job.script?.trim()) return `script: ${job.script.trim()}`;
    const firstLine = (job.command ?? "")
      .split(/\r?\n/)
      .map((l) => l.trim())
      .find(Boolean);
    return firstLine ?? "";
  }
  if (job.target === "ts") {
    if (job.script?.trim()) return `script: ${job.script.trim()}`;
    const firstLine = (job.code ?? "")
      .split(/\r?\n/)
      .map((l) => l.trim())
      .find(Boolean);
    return firstLine ?? "";
  }
  return `${job.tool_name ?? ""}(${JSON.stringify(job.args ?? {})})`;
}

function serviceIndicatorStatus(state?: ServiceRunState): IndicatorStatus {
  switch (state) {
    case "running":
      return "done";
    case "starting":
    case "stopping":
      return "running";
    case "crashed":
      return "error";
    case "stopped":
    default:
      return "idle";
  }
}

function serviceBadgeVariant(state?: ServiceRunState): BadgeVariant {
  switch (state) {
    case "running":
      return "info";
    case "starting":
    case "stopping":
      return "warn";
    case "crashed":
      return "danger";
    default:
      return "neutral";
  }
}

function serviceStateLabel(state?: ServiceRunState, pid?: number | null): string {
  switch (state) {
    case "running":
      return pid ? L(`Running · PID ${pid}`, `运行中 · PID ${pid}`) : L("Running", "运行中");
    case "starting":
      return L("Starting", "启动中");
    case "stopping":
      return L("Stopping", "停止中");
    case "crashed":
      return L("Crashed", "异常退出");
    case "stopped":
    default:
      return L("Stopped", "已停止");
  }
}

function restartPolicyLabel(policy?: ServiceRestartPolicy): string {
  switch (policy) {
    case "on_failure":
      return L("Restart on failure", "失败重拉");
    case "always":
      return L("Always restart", "始终重拉");
    case "never":
    default:
      return L("Manual restart", "不重拉");
  }
}

function servicePreview(svc: ManagedServiceConfig): string {
  if (svc.script?.trim()) return `script: ${svc.script.trim()}`;
  const firstLine = (svc.command ?? "")
    .split(/\r?\n/)
    .map((l) => l.trim())
    .find(Boolean);
  return firstLine ?? "";
}

function formatJobScheduleSummary(spec: ScheduleInputSpec, statusExpr?: string): string {
  if (statusExpr && statusExpr.trim()) return statusExpr.trim();
  if (typeof spec === "string") return spec;
  if (spec.rules && spec.rules.length > 0) {
    const first = spec.rules[0];
    const parts: string[] = [];
    if (first.days && first.days.length > 0) parts.push(first.days.join(","));
    if (first.window) parts.push(first.window);
    const cadence = first.every ? `every ${first.every.replace(/^every\s+/i, "")}` : (first.cron ?? "");
    if (cadence) parts.push(cadence);
    const base = parts.join(" ");
    return spec.rules.length > 1 ? `${base}; +${spec.rules.length - 1}` : base;
  }
  if (spec.every) return `every ${spec.every.replace(/^every\s+/i, "")}`;
  return spec.cron ?? "";
}

function formatBudgetTokens(n: number): string {
  if (!Number.isFinite(n) || n <= 0) return "0";
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(2)}M`;
  if (n >= 10_000) return `${(n / 1000).toFixed(1)}K`;
  return n.toLocaleString("en-US");
}

function budgetBadgeLabel(st: TokenBudgetStatus): string {
  if (st.exceeded) {
    return st.max_tokens
      ? L(
          `Budget tripped · ${formatBudgetTokens(st.used_tokens)}/${formatBudgetTokens(st.max_tokens)}`,
          `预算已熔断 · ${formatBudgetTokens(st.used_tokens)}/${formatBudgetTokens(st.max_tokens)}`,
        )
      : L("Budget tripped", "预算已熔断");
  }
  if (st.max_tokens) {
    const pct = st.utilization_pct ?? Math.min(100, Math.round((st.used_tokens / st.max_tokens) * 100));
    return L(
      `Budget ${formatBudgetTokens(st.used_tokens)}/${formatBudgetTokens(st.max_tokens)} (${pct}%)`,
      `预算 ${formatBudgetTokens(st.used_tokens)}/${formatBudgetTokens(st.max_tokens)} (${pct}%)`,
    );
  }
  if (st.max_run_tokens) {
    return L(
      `Run cap ${formatBudgetTokens(st.max_run_tokens)}`,
      `单次上限 ${formatBudgetTokens(st.max_run_tokens)}`,
    );
  }
  return L(`Window ${st.window}`, `窗口 ${st.window}`);
}

function budgetBadgeVariant(st: TokenBudgetStatus): BadgeVariant {
  if (st.exceeded) return "danger";
  if ((st.utilization_pct ?? 0) >= 80) return "warn";
  return "neutral";
}

export function SchedulesPage() {
  const tab = signal<"tasks" | "yaml">("tasks");
  const filter = signal<"all" | "services" | "jobs" | "workflows">("all");
  const dialogOpen = signal(false);
  const editingJob = signal<ScheduledJobConfig | null>(null);
  const serviceDialogOpen = signal(false);
  const editingService = signal<ManagedServiceConfig | null>(null);
  const togglingId = signal<string | null>(null);
  const runningId = signal<string | null>(null);
  const serviceActionId = signal<string | null>(null);
  const expandedServiceLogs = signal<Record<string, boolean>>({});
  const savingYaml = signal(false);

  const jobStatusesById = (): Record<string, ScheduleStatusItem> => {
    const map: Record<string, ScheduleStatusItem> = {};
    for (const s of getScheduleStatuses()) {
      if ((s.kind ?? "workflow") === "job") {
        const key = s.item_id ?? (s.workflow_name.startsWith("job:") ? s.workflow_name.slice(4) : s.workflow_name);
        map[key] = s;
      }
    }
    return map;
  };

  const serviceStatusById = (): Record<string, ManagedServiceStatus> => {
    const map: Record<string, ManagedServiceStatus> = {};
    for (const st of getServiceStatuses()) {
      map[st.id] = st;
    }
    return map;
  };

  const workflowSchedules = (): ScheduleStatusItem[] =>
    getScheduleStatuses().filter((s) => (s.kind ?? "workflow") === "workflow");

  const openNewJob = () => {
    editingJob.set(null);
    dialogOpen.set(true);
  };

  const openEditJob = (job: ScheduledJobConfig) => {
    editingJob.set(job);
    dialogOpen.set(true);
  };

  const openNewService = () => {
    editingService.set(null);
    serviceDialogOpen.set(true);
  };

  const openEditService = (svc: ManagedServiceConfig) => {
    editingService.set(svc);
    serviceDialogOpen.set(true);
  };

  const toggleLogsPanel = (serviceId: string) => {
    const nextOpen = !expandedServiceLogs()[serviceId];
    expandedServiceLogs.update((prev) => ({ ...prev, [serviceId]: nextOpen }));
    if (nextOpen) {
      void refreshServices();
    }
  };

  const handleToggleService = async (svc: ManagedServiceConfig, nextEnabled: boolean) => {
    togglingId.set(`svc:${svc.id}`);
    try {
      await toggleManagedService(svc.id, nextEnabled);
    } catch (err) {
      pushToast({
        title: L("Failed to toggle service auto-start", "切换随启开关失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      togglingId.set(null);
    }
  };

  const handleServiceAction = async (
    serviceId: string,
    action: "start" | "stop" | "restart",
  ) => {
    if (serviceActionId()) return;
    serviceActionId.set(serviceId);
    try {
      if (action === "start") {
        await startManagedService(serviceId);
      } else if (action === "stop") {
        await stopManagedService(serviceId);
      } else {
        await restartManagedService(serviceId);
      }
    } catch (err) {
      pushToast({
        title: L(`Service ${action} failed`, `服务操作失败`),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      serviceActionId.set(null);
    }
  };

  const handleDeleteService = async (svc: ManagedServiceConfig) => {
    const confirmed = await confirmDestructiveAction({
      title: L(`Delete service "${svc.id}"?`, `删除随启服务“${svc.id}”？`),
      description: L(
        "Stops any running process for this service immediately and removes it from config/schedules.yaml.",
        "将立即停止该服务的运行进程组，并从 config/schedules.yaml 中移除配置。",
      ),
      confirmLabel: L("Delete", "删除"),
    });
    if (!confirmed) return;
    try {
      await deleteManagedService(svc.id);
    } catch (err) {
      pushToast({
        title: L("Failed to delete service", "删除服务失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    }
  };

  const handleToggleJob = async (job: ScheduledJobConfig, enabled: boolean) => {
    togglingId.set(job.id);
    try {
      await toggleScheduledJob(job.id, enabled);
    } catch (err) {
      pushToast({
        title: L("Failed to toggle schedule", "切换定时开关失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      togglingId.set(null);
    }
  };

  const handleDeleteJob = async (job: ScheduledJobConfig) => {
    const confirmed = await confirmDestructiveAction({
      title: L(`Delete scheduled task "${job.id}"?`, `删除定时任务“${job.id}”？`),
      description: L(
        "Removes this task from config/schedules.yaml. Past run logs remain searchable in Runs.",
        "将从 config/schedules.yaml 中移除该任务，历史运行日志仍会保留在「运行记录」中。",
      ),
      confirmLabel: L("Delete", "删除"),
    });
    if (!confirmed) return;
    try {
      await deleteScheduledJob(job.id);
    } catch (err) {
      pushToast({
        title: L("Failed to delete scheduled task", "删除定时任务失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    }
  };

  const handleTriggerJob = async (job: ScheduledJobConfig) => {
    if (runningId()) return;
    runningId.set(job.id);
    try {
      await triggerScheduledJob(getActiveWorkspaceId(), job.id);
      pushToast({
        title: L(`Triggered "${job.name || job.id}"`, `已触发执行“${job.name || job.id}”`),
        description: L("Click Last log or open Runs to inspect stdout/stderr.", "可点击「查看日志」或在运行记录中查看输出。"),
        tone: "info",
      });
    } catch (err) {
      pushToast({
        title: L(`Failed to trigger "${job.id}"`, `触发执行“${job.id}”失败`),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      runningId.set(null);
    }
  };

  const handleToggleWorkflow = async (sched: ScheduleStatusItem, enabled: boolean) => {
    const key = `wf:${sched.workflow_name}`;
    togglingId.set(key);
    try {
      await toggleWorkflowSchedule(sched.workspace_id, sched.workflow_name, enabled);
    } catch (err) {
      pushToast({
        title: L("Failed to toggle workflow schedule", "切换定时工作流开关失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      togglingId.set(null);
    }
  };

  const handleTriggerWorkflow = async (sched: ScheduleStatusItem) => {
    const key = `wf:${sched.workflow_name}`;
    if (runningId()) return;
    runningId.set(key);
    try {
      await startWorkflowRun({
        workspaceId: sched.workspace_id,
        workflowName: sched.workflow_name,
        input: sched.default_input ? { ...sched.default_input } : {},
        source: "studio",
        switchToSessions: false,
      });
      await refreshSchedules(sched.workspace_id);
      pushToast({
        title: L(`Triggered workflow "${sched.workflow_name}"`, `已触发工作流“${sched.workflow_name}”`),
        tone: "info",
      });
    } catch (err) {
      pushToast({
        title: L(`Failed to trigger workflow`, `触发工作流失败`),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      runningId.set(null);
    }
  };

  const handleSaveYaml = async () => {
    if (savingYaml()) return;
    savingYaml.set(true);
    try {
      await saveSchedulesYaml(getSchedulesYamlDraft());
    } catch (err) {
      pushToast({
        title: L("Invalid schedules.yaml", "schedules.yaml 配置无效"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      savingYaml.set(false);
    }
  };

  return (
    <View style={{ flex: 1 }}>
      <PageBar
        title={L("Tasks & Services", "任务与服务")}
        sidebarOpen={isSidebarOpen()}
        onOpenSidebar={() => setSidebarOpen(true)}
      >
        <>
          <Segmented
            size="small"
            value={tab()}
            options={[
              { value: "tasks", label: L("Tasks", "任务与服务"), testID: "schedules-tab-tasks" },
              { value: "yaml", label: "schedules.yaml", testID: "schedules-tab-yaml" },
            ]}
            onChange={(next) => tab.set(next)}
          />
          <If
            when={tab() === "yaml"}
            else={
              <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                <IconButton
                  icon="refresh"
                  label={L("Refresh tasks & services", "刷新任务与服务状态")}
                  onPress={() => void Promise.all([refreshScheduledJobs(), refreshSchedules(), refreshServices()])}
                />
                <Button
                  size="sm"
                  variant="outline"
                  icon="terminal"
                  label={L("New service", "新建随启服务")}
                  testID="schedules-add-service-btn"
                  onPress={openNewService}
                />
                <Button
                  size="sm"
                  variant="primary"
                  icon="plus"
                  label={L("New scheduled task", "新建定时任务")}
                  testID="schedules-add-btn"
                  onPress={openNewJob}
                />
              </View>
            }
          >
            <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
              <Button
                size="sm"
                variant="outline"
                icon="refresh"
                label={L("Reload", "重新加载")}
                onPress={() => void refreshScheduledJobs()}
              />
              <Button
                size="sm"
                variant="primary"
                icon="save"
                label={L("Save", "保存")}
                loading={savingYaml()}
                testID="schedules-yaml-save-btn"
                onPress={() => void handleSaveYaml()}
              />
            </View>
          </If>
        </>
      </PageBar>

      <If
        when={tab() === "tasks"}
        else={
          <CodeEditor
            flex
            testID="schedules-yaml-editor"
            language="yaml"
            fontSize={getEditorFontSize()}
            value={getSchedulesYamlDraft()}
            onChange={(val) => setSchedulesYamlDraft(val)}
          />
        }
      >
        <Scroll style={{ flex: 1 }}>
          <Column max={820}>
            <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
              <Segmented
                size="small"
                value={filter()}
                options={[
                  {
                    value: "all",
                    label: L("All", "全部"),
                    count: getManagedServices().length + getScheduledJobs().length + workflowSchedules().length,
                    testID: "schedules-filter-all",
                  },
                  {
                    value: "services",
                    label: L("App Lifecycle", "随启随停"),
                    count: getManagedServices().length,
                    testID: "schedules-filter-services",
                  },
                  {
                    value: "jobs",
                    label: L("Scheduled Scripts", "定时脚本"),
                    count: getScheduledJobs().length,
                    testID: "schedules-filter-jobs",
                  },
                  {
                    value: "workflows",
                    label: L("Workflows", "定时工作流"),
                    count: workflowSchedules().length,
                    testID: "schedules-filter-workflows",
                  },
                ]}
                onChange={(next) => filter.set(next)}
              />
              <Text style={{ fontSize: 12.5, color: colors.faint }}>
                {L("Configured in config/schedules.yaml", "统一声明在 config/schedules.yaml")}
              </Text>
            </View>

            <If when={filter() === "all" || filter() === "services"}>
              <SettingsGroup
                title={L("App Lifecycle Services", "随应用启停 · 常驻脚本")}
                hint={L(
                  "Background scripts started automatically with Marklet and terminated (process group + optional stop hook) when quitting.",
                  "随 Marklet 启动自动拉起常驻，退出应用时自动清理整组进程（或执行自定义停止命令）。",
                )}
              >
                <>
                  <If when={getManagedServices().length === 0}>
                    <SettingsItem first>
                      <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
                        <Text style={{ fontSize: 13.5, color: colors.faint }}>
                          {L("No app-lifecycle background services configured.", "暂未配置随应用启停的常驻脚本。")}
                        </Text>
                        <Button
                          size="sm"
                          variant="outline"
                          icon="terminal"
                          label={L("Add service", "添加随启服务")}
                          onPress={openNewService}
                        />
                      </View>
                    </SettingsItem>
                  </If>

                  <Each of={getManagedServices()} key={(s) => s.id}>
                    {(svc, idx) => {
                      const st = () => serviceStatusById()[svc().id];
                      const curState = () => st()?.state ?? "stopped";
                      const isActive = () =>
                        curState() === "running" || curState() === "starting" || curState() === "stopping";
                      const logsOpen = () => Boolean(expandedServiceLogs()[svc().id]);
                      const logsText = () => (st()?.recent_logs ?? []).join("\n");
                      return (
                        <SettingsItem first={idx() === 0} testID={`service-row-${svc().id}`}>
                          <View style={{ gap: 10 }}>
                            <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
                              <Indicator status={serviceIndicatorStatus(curState())} />
                              <View style={{ flex: 1, minWidth: 0, gap: 3 }}>
                                <View style={{ flexDirection: "row", alignItems: "center", flexWrap: "wrap", gap: 6 }}>
                                  <Text style={{ fontSize: 14.5, fontWeight: "500", color: colors.text }}>
                                    {svc().name || svc().id}
                                  </Text>
                                  <If when={Boolean(svc().name && svc().name !== svc().id)}>
                                    <Text style={{ fontFamily: mono, fontSize: 12.5, color: colors.faint }}>
                                      {svc().id}
                                    </Text>
                                  </If>
                                  <Badge
                                    size="sm"
                                    variant={serviceBadgeVariant(curState())}
                                    label={serviceStateLabel(curState(), st()?.pid)}
                                  />
                                  <Badge
                                    size="sm"
                                    variant="neutral"
                                    label={restartPolicyLabel(svc().restart_policy)}
                                  />
                                  <If when={Boolean(svc().stop_command?.trim())}>
                                    <Badge size="sm" variant="neutral" label={L("Stop hook", "自定义停止")} />
                                  </If>
                                </View>

                                <If when={Boolean(svc().description)}>
                                  <Text style={{ fontSize: 13, color: colors.muted, numberOfLines: 1 }}>
                                    {svc().description!}
                                  </Text>
                                </If>

                                <Text
                                  style={{
                                    fontFamily: mono,
                                    fontSize: 12,
                                    color: colors.faint,
                                    numberOfLines: 1,
                                    backgroundColor: alpha(colors.text, 0.03),
                                    paddingHorizontal: 6,
                                    paddingVertical: 2,
                                    borderRadius: 4,
                                    alignSelf: "flex-start",
                                  }}
                                >
                                  {servicePreview(svc())}
                                </Text>

                                <If when={Boolean(st()?.last_error)}>
                                  <Text style={{ fontSize: 12, color: colors.danger, numberOfLines: 2 }}>
                                    {st()!.last_error!}
                                  </Text>
                                </If>

                                <Text style={{ fontSize: 12, color: colors.faint, fontVariant: ["tabular-nums"] }}>
                                  {[
                                    svc().enabled
                                      ? L("Auto-start: On", "随启：开启")
                                      : L("Auto-start: Off", "随启：关闭"),
                                    st()?.started_at
                                      ? L(`Started: ${since(st()!.started_at)}`, `启动：${since(st()!.started_at)}`)
                                      : st()?.stopped_at
                                        ? L(`Stopped: ${since(st()!.stopped_at)}`, `停止：${since(st()!.stopped_at)}`)
                                        : L("Idle", "未运行"),
                                    ...(st() && st()!.restart_count > 0
                                      ? [L(`Restarts: ${st()!.restart_count}`, `已重拉 ${st()!.restart_count} 次`)]
                                      : []),
                                  ].join(" · ")}
                                </Text>
                              </View>

                              <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexShrink: 0 }}>
                                <Button
                                  size="sm"
                                  variant="outline"
                                  icon="terminal"
                                  label={L("Logs", "日志")}
                                  testID={`service-logs-btn-${svc().id}`}
                                  onPress={() => toggleLogsPanel(svc().id)}
                                />
                                <If
                                  when={isActive()}
                                  else={
                                    <Button
                                      size="sm"
                                      variant="ghost"
                                      icon="play"
                                      label={L("Start", "启动")}
                                      loading={serviceActionId() === svc().id}
                                      testID={`service-start-${svc().id}`}
                                      onPress={() => void handleServiceAction(svc().id, "start")}
                                    />
                                  }
                                >
                                  <>
                                    <Button
                                      size="sm"
                                      variant="ghost"
                                      icon="refresh"
                                      label={L("Restart", "重启")}
                                      loading={serviceActionId() === svc().id}
                                      testID={`service-restart-${svc().id}`}
                                      onPress={() => void handleServiceAction(svc().id, "restart")}
                                    />
                                    <Button
                                      size="sm"
                                      variant="ghost"
                                      tone="danger"
                                      icon="stop"
                                      label={L("Stop", "停止")}
                                      loading={serviceActionId() === svc().id}
                                      testID={`service-stop-${svc().id}`}
                                      onPress={() => void handleServiceAction(svc().id, "stop")}
                                    />
                                  </>
                                </If>
                                <Switch
                                  testID={`service-toggle-${svc().id}`}
                                  label={L(`Auto-start ${svc().id}`, `随启 ${svc().id}`)}
                                  checked={svc().enabled}
                                  disabled={togglingId() === `svc:${svc().id}`}
                                  onChange={(checked) => void handleToggleService(svc(), checked)}
                                />
                                <IconButton
                                  icon="edit"
                                  size="sm"
                                  label={L("Edit service", "编辑服务")}
                                  testID={`service-edit-${svc().id}`}
                                  onPress={() => openEditService(svc())}
                                />
                                <IconButton
                                  icon="trash"
                                  size="sm"
                                  label={L("Delete service", "删除服务")}
                                  testID={`service-delete-${svc().id}`}
                                  onPress={() => void handleDeleteService(svc())}
                                />
                              </View>
                            </View>

                            <If when={logsOpen()}>
                              <View
                                testID={`service-logs-panel-${svc().id}`}
                                style={{ gap: 6, paddingLeft: 18 }}
                              >
                                <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}>
                                  <Text style={{ fontSize: 12, color: colors.muted }}>
                                    {L(
                                      `Recent output (${(st()?.recent_logs ?? []).length} lines, secrets redacted)`,
                                      `最近输出（${(st()?.recent_logs ?? []).length} 行，密钥已自动脱敏）`,
                                    )}
                                  </Text>
                                  <Button
                                    size="sm"
                                    variant="ghost"
                                    icon="refresh"
                                    label={L("Refresh", "刷新")}
                                    onPress={() => void refreshServices()}
                                  />
                                </View>
                                <CodeBlock
                                  text={logsText() || L("No output captured yet.", "暂无输出日志。")}
                                />
                              </View>
                            </If>
                          </View>
                        </SettingsItem>
                      );
                    }}
                  </Each>
                </>
              </SettingsGroup>
            </If>

            <If when={filter() === "all" || filter() === "jobs"}>
              <SettingsGroup
                title={L("Scheduled Scripts & Tools", "脚本与工具定时任务")}
                hint={L(
                  "Periodic or Cron jobs stored in config/schedules.yaml for Shell scripts, TypeScript scripts, or registered tools.",
                  "保存在 config/schedules.yaml 中的固定间隔或 Cron 任务，直接执行 Shell 脚本、TypeScript 脚本或已注册工具。",
                )}
              >
                <>
                  <If when={getScheduledJobs().length === 0}>
                    <SettingsItem first>
                      <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
                        <Text style={{ fontSize: 13.5, color: colors.faint }}>
                          {L("No scheduled scripts configured yet.", "暂未配置脚本定时任务。")}
                        </Text>
                        <Button
                          size="sm"
                          variant="outline"
                          icon="plus"
                          label={L("Create first task", "新建第一个任务")}
                          onPress={openNewJob}
                        />
                      </View>
                    </SettingsItem>
                  </If>

                  <Each of={getScheduledJobs()} key={(j) => j.id}>
                    {(job, idx) => {
                      const st = () => jobStatusesById()[job().id];
                      return (
                        <SettingsItem first={idx() === 0} testID={`schedule-job-row-${job().id}`}>
                          <View style={{ gap: 8 }}>
                            <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
                              <Indicator
                                status={
                                  job().enabled
                                    ? st()?.last_run_status
                                      ? statusToIndicator(st()!.last_run_status)
                                      : "online"
                                    : "idle"
                                }
                              />
                              <View style={{ flex: 1, minWidth: 0, gap: 3 }}>
                                <View style={{ flexDirection: "row", alignItems: "center", flexWrap: "wrap", gap: 6 }}>
                                  <Text style={{ fontSize: 14.5, fontWeight: "500", color: colors.text }}>
                                    {job().name || job().id}
                                  </Text>
                                  <If when={Boolean(job().name && job().name !== job().id)}>
                                    <Text style={{ fontFamily: mono, fontSize: 12.5, color: colors.faint }}>
                                      {job().id}
                                    </Text>
                                  </If>
                                  <Badge size="sm" variant="neutral" label={jobTargetLabel(job())} />
                                  <Badge size="sm" variant="info" label={formatJobScheduleSummary(job().schedule, st()?.expression)} />
                                  <If when={job().enabled && Boolean(st()?.in_silent_window)}>
                                    <Badge
                                      size="sm"
                                      variant="neutral"
                                      label={L("Silent window", "静默时段")}
                                    />
                                  </If>
                                  <If when={job().enabled && !st()?.in_silent_window && Boolean(st()?.active_rule_label)}>
                                    <Badge
                                      size="sm"
                                      variant="neutral"
                                      label={L(`Active: ${st()!.active_rule_label!}`, `命中：${st()!.active_rule_label!}`)}
                                    />
                                  </If>
                                  <If when={job().allow_overlap}>
                                    <Badge size="sm" variant="neutral" label={L("Overlap", "可并发")} />
                                  </If>
                                  <If when={Boolean(st()?.last_run_status)}>
                                    <Badge
                                      size="sm"
                                      variant={statusBadgeVariant(st()!.last_run_status)}
                                      label={statusLabel(st()!.last_run_status)}
                                    />
                                  </If>
                                </View>

                                <If when={Boolean(job().description)}>
                                  <Text style={{ fontSize: 13, color: colors.muted, numberOfLines: 1 }}>
                                    {job().description!}
                                  </Text>
                                </If>

                                <Text
                                  style={{
                                    fontFamily: mono,
                                    fontSize: 12,
                                    color: colors.faint,
                                    numberOfLines: 1,
                                    backgroundColor: alpha(colors.text, 0.03),
                                    paddingHorizontal: 6,
                                    paddingVertical: 2,
                                    borderRadius: 4,
                                    alignSelf: "flex-start",
                                  }}
                                >
                                  {jobPreview(job())}
                                </Text>

                                <Text style={{ fontSize: 12, color: colors.faint, fontVariant: ["tabular-nums"] }}>
                                  {[
                                    st()?.last_run_at
                                      ? L(
                                          `Last: ${since(st()!.last_run_at)}`,
                                          `上次：${since(st()!.last_run_at)}`,
                                        )
                                      : L("Never run", "尚未运行"),
                                    L(
                                      `Next: ${formatUpcoming(st()?.next_run_at, job().enabled)}`,
                                      `下次：${formatUpcoming(st()?.next_run_at, job().enabled)}`,
                                    ),
                                  ].join(" · ")}
                                </Text>
                              </View>

                              <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexShrink: 0 }}>
                                <If when={Boolean(st()?.last_trace_id)}>
                                  <Button
                                    size="sm"
                                    variant="outline"
                                    icon="activity"
                                    label={L("Last log", "查看日志")}
                                    testID={`schedule-log-${job().id}`}
                                    onPress={() => void openRunDetail(st()!.last_trace_id!)}
                                  />
                                </If>
                                <Button
                                  size="sm"
                                  variant="ghost"
                                  icon="play"
                                  label={L("Run", "立即运行")}
                                  loading={runningId() === job().id}
                                  testID={`schedule-run-${job().id}`}
                                  onPress={() => void handleTriggerJob(job())}
                                />
                                <Switch
                                  testID={`schedule-toggle-${job().id}`}
                                  label={L(`Toggle ${job().id}`, `启停 ${job().id}`)}
                                  checked={job().enabled}
                                  disabled={togglingId() === job().id}
                                  onChange={(checked) => void handleToggleJob(job(), checked)}
                                />
                                <IconButton
                                  icon="edit"
                                  size="sm"
                                  label={L("Edit task", "编辑任务")}
                                  testID={`schedule-edit-${job().id}`}
                                  onPress={() => openEditJob(job())}
                                />
                                <IconButton
                                  icon="trash"
                                  size="sm"
                                  label={L("Delete task", "删除任务")}
                                  testID={`schedule-delete-${job().id}`}
                                  onPress={() => void handleDeleteJob(job())}
                                />
                              </View>
                            </View>
                          </View>
                        </SettingsItem>
                      );
                    }}
                  </Each>
                </>
              </SettingsGroup>
            </If>

            <If when={filter() === "all" || filter() === "workflows"}>
              <SettingsGroup
                title={L("Scheduled Workflows", "定时工作流")}
                hint={L(
                  "AI workflows declaring `schedule` in their Markdown frontmatter. Configure inside Workflow Visual Builder.",
                  "在工作流 Markdown Frontmatter 中开启 `schedule` 的 AI 工作流，可在工作流编辑器中修改其触发策略。",
                )}
              >
                <>
                  <If when={workflowSchedules().length === 0}>
                    <SettingsItem first>
                      <Text style={{ fontSize: 13.5, color: colors.faint }}>
                        {L(
                          "No workflows with `schedule` enabled.",
                          "当前暂无开启定时的工作流；可在工作流可视化编辑器中一键开启。",
                        )}
                      </Text>
                    </SettingsItem>
                  </If>

                  <Each of={workflowSchedules()} key={(s) => `${s.workspace_id}:${s.workflow_name}`}>
                    {(sched, idx) => {
                      const budget = () => sched().token_budget_status ?? null;
                      const tripped = () => Boolean(budget()?.enabled && budget()?.exceeded);
                      return (
                        <SettingsItem first={idx() === 0} testID={`schedule-workflow-row-${sched().workflow_name}`}>
                          <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
                            <Indicator
                              status={
                                tripped()
                                  ? "error"
                                  : sched().enabled
                                    ? sched().last_run_status
                                      ? statusToIndicator(sched().last_run_status)
                                      : "online"
                                    : "idle"
                              }
                            />
                            <View style={{ flex: 1, minWidth: 0, gap: 3 }}>
                              <View style={{ flexDirection: "row", alignItems: "center", flexWrap: "wrap", gap: 6 }}>
                                <Text style={{ fontSize: 14.5, fontWeight: "500", color: colors.text }}>
                                  {sched().display_name ?? sched().workflow_name}
                                </Text>
                                <Badge size="sm" variant="neutral" label="workflow" />
                                <Badge size="sm" variant="info" label={sched().expression} />
                                <If when={sched().enabled && Boolean(sched().in_silent_window)}>
                                  <Badge
                                    size="sm"
                                    variant="neutral"
                                    label={L("Silent window", "静默时段")}
                                  />
                                </If>
                                <If when={sched().enabled && !sched().in_silent_window && Boolean(sched().active_rule_label)}>
                                  <Badge
                                    size="sm"
                                    variant="neutral"
                                    label={L(`Active: ${sched().active_rule_label!}`, `命中：${sched().active_rule_label!}`)}
                                  />
                                </If>
                                <If when={Boolean(sched().last_run_status)}>
                                  <Badge
                                    size="sm"
                                    variant={statusBadgeVariant(sched().last_run_status)}
                                    label={statusLabel(sched().last_run_status)}
                                  />
                                </If>
                                <If when={Boolean(budget()?.enabled)}>
                                  <Badge
                                    size="sm"
                                    variant={budgetBadgeVariant(budget()!)}
                                    label={budgetBadgeLabel(budget()!)}
                                  />
                                </If>
                              </View>
                              <If when={tripped() || Boolean(sched().last_skip_reason)}>
                                <Text
                                  testID={`schedule-budget-alert-${sched().workflow_name}`}
                                  style={{ fontSize: 12, color: colors.danger, numberOfLines: 2 }}
                                >
                                  {sched().last_skip_reason
                                    ? sched().last_skip_reason!
                                    : budget()?.resets_at
                                      ? L(
                                          `Circuit breaker tripped — resets ${formatUpcoming(budget()!.resets_at, true)}`,
                                          `已触发 Token 熔断 — 预计恢复：${formatUpcoming(budget()!.resets_at, true)}`,
                                        )
                                      : L(
                                          "Circuit breaker tripped — rolling token window limit reached.",
                                          "已触发 Token 熔断 — 滚动窗口额度已耗尽。",
                                        )}
                                </Text>
                              </If>
                              <Text style={{ fontSize: 12, color: colors.faint, fontVariant: ["tabular-nums"] }}>
                                {[
                                  sched().last_run_at
                                    ? L(
                                        `Last: ${since(sched().last_run_at)}`,
                                        `上次：${since(sched().last_run_at)}`,
                                      )
                                    : L("No scheduled runs yet", "尚未触发过定时运行"),
                                  L(
                                    `Next: ${formatUpcoming(sched().next_run_at, sched().enabled)}`,
                                    `下次：${formatUpcoming(sched().next_run_at, sched().enabled)}`,
                                  ),
                                  ...(tripped() && budget()?.resets_at
                                    ? [
                                        L(
                                          `Resets: ${formatUpcoming(budget()!.resets_at, true)}`,
                                          `恢复：${formatUpcoming(budget()!.resets_at, true)}`,
                                        ),
                                      ]
                                    : []),
                                ].join(" · ")}
                              </Text>
                            </View>

                            <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexShrink: 0 }}>
                              <If when={Boolean(sched().last_trace_id)}>
                                <Button
                                  size="sm"
                                  variant="outline"
                                  icon="activity"
                                  label={L("Last log", "查看日志")}
                                  onPress={() => void openRunDetail(sched().last_trace_id!)}
                                />
                              </If>
                              <Button
                                size="sm"
                                variant="ghost"
                                icon="play"
                                label={L("Run", "立即运行")}
                                loading={runningId() === `wf:${sched().workflow_name}`}
                                testID={`schedule-workflow-run-${sched().workflow_name}`}
                                onPress={() => void handleTriggerWorkflow(sched())}
                              />
                              <Switch
                                testID={`schedule-workflow-toggle-${sched().workflow_name}`}
                                label={L(`Toggle schedule for ${sched().workflow_name}`, `启停定时工作流 ${sched().workflow_name}`)}
                                checked={sched().enabled}
                                disabled={togglingId() === `wf:${sched().workflow_name}`}
                                onChange={(checked) => void handleToggleWorkflow(sched(), checked)}
                              />
                              <IconButton
                                icon="edit"
                                size="sm"
                                label={L("Edit workflow", "编辑工作流")}
                                onPress={() => void openWorkflowEditor(sched().workflow_name)}
                              />
                            </View>
                          </View>
                        </SettingsItem>
                      );
                    }}
                  </Each>
                </>
              </SettingsGroup>
            </If>
          </Column>
        </Scroll>
      </If>

      <ScheduleEditorDialog
        open={dialogOpen()}
        initial={editingJob()}
        onOpenChange={(open) => dialogOpen.set(open)}
      />

      <ServiceEditorDialog
        open={serviceDialogOpen()}
        initial={editingService()}
        onOpenChange={(open) => serviceDialogOpen.set(open)}
      />
    </View>
  );
}
