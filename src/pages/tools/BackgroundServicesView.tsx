import { List, Text, View } from "nsh";
import { L } from "../../lib/i18n";
import {
  serviceBadgeVariant,
  serviceIndicatorStatus,
  serviceStateLabel,
} from "../../lib/statusFormat";
import { since } from "../../lib/time";
import type {
  ManagedServiceConfig,
  ManagedServiceStatus,
  ServiceRestartPolicy,
} from "../../store/types";
import {
  alpha,
  Badge,
  Button,
  CodeBlock,
  colors,
  Column,
  corner,
  IconButton,
  Indicator,
  mono,
  SettingsGroup,
  SettingsItem,
  Switch,
} from "../../ui";

function restartPolicyLabel(policy?: ServiceRestartPolicy): string {
  switch (policy) {
    case "on_failure":
      return L("Restart on failure", "失败重启");
    case "always":
      return L("Always restart", "始终重启");
    case "never":
    default:
      return L("Manual restart", "不自动重启");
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

export interface BackgroundServicesViewProps {
  services: ManagedServiceConfig[];
  serviceStatuses: ManagedServiceStatus[];
  togglingId: string | null;
  serviceActionId: string | null;
  expandedLogs: Record<string, boolean>;
  onNewService: () => void;
  onEditService: (svc: ManagedServiceConfig) => void;
  onDeleteService: (svc: ManagedServiceConfig) => void;
  onToggleService: (svc: ManagedServiceConfig, nextEnabled: boolean) => void;
  onServiceAction: (serviceId: string, action: "start" | "stop" | "restart") => void;
  onToggleLogs: (serviceId: string) => void;
  onRefreshLogs: () => void;
}

/** Supervised Background Services list ported into Tools & Connections (`config/schedules.yaml`). */
export function BackgroundServicesView(props: BackgroundServicesViewProps) {
  const statusById = (): Record<string, ManagedServiceStatus> => {
    const map: Record<string, ManagedServiceStatus> = {};
    for (const st of props.serviceStatuses) {
      map[st.id] = st;
    }
    return map;
  };

  return (
    <Column max={780}>
      <SettingsGroup
        testID="services-list-group"
        title={L("Background Services", "后台服务")}
        hint={L(
          "Long-running local background services declared in config/schedules.yaml, supervised by Marklet with automatic cleanup on quit.",
          "在 config/schedules.yaml 中声明的本地后台服务，由 Marklet 托管运行并在退出时自动清理进程组或执行自定义停止命令。",
        )}
      >
        <>
          <If when={props.services.length === 0}>
            <SettingsItem first>
              <View
                testID="services-empty-state"
                style={{
                  flexDirection: "row",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 12,
                  flexWrap: "wrap",
                }}
              >
                <Text style={{ fontSize: 13.5, color: colors.faint, flex: 1 }}>
                  {L("No background services configured.", "暂未配置后台服务。")}
                </Text>
                <Button
                  size="sm"
                  variant="secondary"
                  icon="terminal"
                  label={L("Add service", "添加后台服务")}
                  testID="services-empty-add-btn"
                  onPress={props.onNewService}
                />
              </View>
            </SettingsItem>
          </If>

          <Each of={props.services} key={(s) => s.id}>
            {(svc, idx) => {
              const st = () => statusById()[svc().id];
              const curState = () => st()?.state ?? "stopped";
              const isActive = () =>
                curState() === "running" || curState() === "starting" || curState() === "stopping";
              const logsOpen = () => Boolean(props.expandedLogs[svc().id]);
              const recentLogs = () => st()?.recent_logs ?? [];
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

                        <If when={Boolean(servicePreview(svc()))}>
                          <Text
                            style={{
                              fontFamily: mono,
                              fontSize: 12,
                              color: colors.faint,
                              numberOfLines: 1,
                              backgroundColor: alpha(colors.text, 0.03),
                              paddingHorizontal: 6,
                              paddingVertical: 2,
                              borderRadius: corner.key,
                              alignSelf: "flex-start",
                            }}
                          >
                            {servicePreview(svc())}
                          </Text>
                        </If>

                        <If when={Boolean(st()?.last_error)}>
                          <Text style={{ fontSize: 12, color: colors.danger, numberOfLines: 2 }}>
                            {st()!.last_error!}
                          </Text>
                        </If>

                        <Text style={{ fontSize: 12, color: colors.faint, fontVariant: ["tabular-nums"] }}>
                          {[
                            svc().enabled
                              ? L("Auto-start: On", "自动启动：开启")
                              : L("Auto-start: Off", "自动启动：关闭"),
                            st()?.started_at
                              ? L(`Started: ${since(st()!.started_at)}`, `启动：${since(st()!.started_at)}`)
                              : st()?.stopped_at
                                ? L(`Stopped: ${since(st()!.stopped_at)}`, `停止：${since(st()!.stopped_at)}`)
                                : L("Idle", "未运行"),
                            ...(st() && st()!.restart_count > 0
                              ? [L(`Restarts: ${st()!.restart_count}`, `已重启 ${st()!.restart_count} 次`)]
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
                          onPress={() => props.onToggleLogs(svc().id)}
                        />
                        <If
                          when={isActive()}
                          else={
                            <Button
                              size="sm"
                              variant="ghost"
                              icon="play"
                              label={L("Start", "启动")}
                              loading={props.serviceActionId === svc().id}
                              testID={`service-start-${svc().id}`}
                              onPress={() => props.onServiceAction(svc().id, "start")}
                            />
                          }
                        >
                          <>
                            <Button
                              size="sm"
                              variant="ghost"
                              icon="refresh"
                              label={L("Restart", "重启")}
                              loading={props.serviceActionId === svc().id}
                              testID={`service-restart-${svc().id}`}
                              onPress={() => props.onServiceAction(svc().id, "restart")}
                            />
                            <Button
                              size="sm"
                              variant="ghost"
                              tone="danger"
                              icon="stop"
                              label={L("Stop", "停止")}
                              loading={props.serviceActionId === svc().id}
                              testID={`service-stop-${svc().id}`}
                              onPress={() => props.onServiceAction(svc().id, "stop")}
                            />
                          </>
                        </If>
                        <Switch
                          testID={`service-toggle-${svc().id}`}
                          label={L(`Auto-start ${svc().id}`, `自动启动 ${svc().id}`)}
                          checked={svc().enabled}
                          disabled={props.togglingId === `svc:${svc().id}`}
                          onChange={(checked) => props.onToggleService(svc(), checked)}
                        />
                        <IconButton
                          icon="edit"
                          size="sm"
                          label={L("Edit service", "编辑服务")}
                          testID={`service-edit-${svc().id}`}
                          onPress={() => props.onEditService(svc())}
                        />
                        <IconButton
                          icon="trash"
                          size="sm"
                          label={L("Delete service", "删除服务")}
                          testID={`service-delete-${svc().id}`}
                          onPress={() => props.onDeleteService(svc())}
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
                              `Recent output (${recentLogs().length} lines, secrets redacted)`,
                              `最近输出（${recentLogs().length} 行，密钥已自动脱敏）`,
                            )}
                          </Text>
                          <Button
                            size="sm"
                            variant="ghost"
                            icon="refresh"
                            label={L("Refresh", "刷新")}
                            onPress={props.onRefreshLogs}
                          />
                        </View>
                        <If
                          when={recentLogs().length > 0}
                          else={<CodeBlock text={L("No output captured yet.", "暂无输出日志。")} />}
                        >
                          <View
                            style={{
                              borderRadius: corner.field,
                              borderCurve: "continuous",
                              backgroundColor: colors.inset,
                              paddingHorizontal: 12,
                              paddingVertical: 6,
                            }}
                          >
                            <List
                              each={recentLogs()}
                              keyExtractor={(_line, i) => String(i)}
                              initialScrollAtEnd
                              style={{
                                height: Math.min(200, Math.max(48, recentLogs().length * 20 + 12)),
                              }}
                            >
                              {(line) => (
                                <Text style={{ fontFamily: mono, fontSize: 12.5, lineHeight: 20, color: colors.code }}>
                                  {line()}
                                </Text>
                              )}
                            </List>
                          </View>
                        </If>
                      </View>
                    </If>
                  </View>
                </SettingsItem>
              );
            }}
          </Each>
        </>
      </SettingsGroup>
    </Column>
  );
}
