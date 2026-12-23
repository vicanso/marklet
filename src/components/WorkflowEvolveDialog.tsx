import { batch, effect, Scroll, signal, Text, untracked, View } from "nsh";
import { L } from "../lib/i18n";
import { modelReadinessSuffix } from "../lib/workflowI18n";
import { isChatModel, isModelReady } from "../lib/workflowSerializer";
import {
  closeEvolveDialog,
  evolveWorkflow,
  getActiveWorkspaceId,
  getDefaultModel,
  getEvolveLaunchIntent,
  getModels,
  getSecrets,
  getWorkflows,
  getWorkspaces,
  isEvolveDialogOpen,
  selectSection,
  selectWorkspace,
  setSettingsTab,
} from "../store/appStore";
import { apiJson } from "../store/state";
import type {
  EvolveWorkflowResponse,
  ModelConfig,
  SecretInfo,
  WorkflowSummary,
} from "../store/types";
import {
  alpha,
  Badge,
  Button,
  cardEdge,
  Collapsible,
  colors,
  corner,
  DisclosureButton,
  Field,
  Icon,
  IconButton,
  ModalDialog,
  mono,
  pushToast,
  SelectField,
  Textarea,
  tints,
} from "../ui";

export interface WorkflowEvolveDialogProps {
  /** Optional submit override for standalone harnesses without a live daemon. */
  onSubmitOverride?: (payload: {
    workspaceId: string;
    workflowName: string;
    requirement: string;
    seedRunId?: string;
    feedbackId?: string;
    gapQuery?: string;
    sampleInput?: Record<string, unknown>;
    model?: string;
  }) => Promise<EvolveWorkflowResponse | void> | void;
}

/** Modal dialog to launch an isolated `builtin.evolve_workflow` optimization run. */
export function WorkflowEvolveDialog(props: WorkflowEvolveDialogProps) {
  const chosenWorkflow = signal<string>("");
  const targetWorkspaceId = signal<string>("");
  const requirement = signal("");
  const seedRunId = signal<string | null>(null);
  const feedbackId = signal<string | null>(null);
  const gapQuery = signal<string | null>(null);
  const userPickedModel = signal<string | null>(null);
  const remoteModels = signal<ModelConfig[] | null>(null);
  const remoteDefaultModel = signal<string | null | undefined>(undefined);
  const remoteSecrets = signal<SecretInfo[] | null>(null);
  const remoteWorkflows = signal<WorkflowSummary[] | null>(null);
  const sampleInputOpen = signal(false);
  const sampleInputJson = signal("");
  const errorMsg = signal<string | null>(null);
  const submitting = signal(false);

  const clearRemoteWorkspaceData = () => {
    remoteModels.set(null);
    remoteDefaultModel.set(undefined);
    remoteSecrets.set(null);
    remoteWorkflows.set(null);
  };

  let lastIntentSeq = -1;

  effect(() => {
    if (!isEvolveDialogOpen()) {
      lastIntentSeq = -1;
      errorMsg.set(null);
      userPickedModel.set(null);
      clearRemoteWorkspaceData();
      return;
    }
    const intent = getEvolveLaunchIntent();
    const seq = intent?.seq ?? 0;
    if (seq === lastIntentSeq) return;
    lastIntentSeq = seq;

    const activeWsId = untracked(getActiveWorkspaceId);
    const wsId = intent?.workspaceId?.trim() || activeWsId;
    const isKnownRemote =
      !props.onSubmitOverride &&
      Boolean(wsId) &&
      wsId !== activeWsId &&
      untracked(getWorkspaces).some((w) => w.id === wsId);
    const list = isKnownRemote ? [] : untracked(getWorkflows);
    const requestedWf = intent?.workflowName?.trim() || list[0]?.name || "";
    targetWorkspaceId.set(wsId);
    chosenWorkflow.set(requestedWf);
    requirement.set(intent?.requirement ?? "");
    seedRunId.set(intent?.seedRunId?.trim() || null);
    feedbackId.set(intent?.feedbackId?.trim() || null);
    gapQuery.set(intent?.gapQuery?.trim() || null);
    userPickedModel.set(null);
    errorMsg.set(null);
    clearRemoteWorkspaceData();

    if (intent?.sampleInput && Object.keys(intent.sampleInput).length > 0) {
      try {
        sampleInputJson.set(JSON.stringify(intent.sampleInput, null, 2));
        sampleInputOpen.set(true);
      } catch {
        sampleInputJson.set("");
        sampleInputOpen.set(false);
      }
    } else {
      sampleInputJson.set("");
      sampleInputOpen.set(false);
    }

    if (isKnownRemote) {
      const encWs = encodeURIComponent(wsId);
      void Promise.all([
        apiJson<{ default?: string | null; models: ModelConfig[] }>(
          "GET",
          `/api/v1/workspaces/${encWs}/models`,
        ).catch(() => null),
        apiJson<{ secrets: SecretInfo[] }>(
          "GET",
          `/api/v1/workspaces/${encWs}/secrets`,
        ).catch(() => null),
        apiJson<{ workflows: WorkflowSummary[] }>(
          "GET",
          `/api/v1/workspaces/${encWs}/workflows`,
        ).catch(() => null),
      ]).then(([modelsRes, secretsRes, workflowsRes]) => {
        if (!untracked(isEvolveDialogOpen) || untracked(targetWorkspaceId) !== wsId) return;
        batch(() => {
          if (modelsRes) {
            remoteModels.set(modelsRes.models ?? []);
            remoteDefaultModel.set(modelsRes.default ?? null);
          }
          if (secretsRes) {
            remoteSecrets.set(secretsRes.secrets ?? []);
          }
          if (workflowsRes) {
            const wfs = workflowsRes.workflows ?? [];
            remoteWorkflows.set(wfs);
            if (!untracked(chosenWorkflow).trim() && wfs[0]?.name) {
              chosenWorkflow.set(wfs[0].name);
            }
          }
        });
      });
    }
  });

  const useRemoteWorkspace = () => {
    const ws = targetWorkspaceId().trim();
    return Boolean(ws && ws !== getActiveWorkspaceId());
  };

  const effectiveModels = () =>
    useRemoteWorkspace() && remoteModels() !== null ? remoteModels()! : getModels();

  const effectiveDefaultModel = () =>
    useRemoteWorkspace() && remoteDefaultModel() !== undefined
      ? (remoteDefaultModel() ?? null)
      : getDefaultModel();

  const effectiveSecrets = () =>
    useRemoteWorkspace() && remoteSecrets() !== null ? remoteSecrets()! : getSecrets();

  const effectiveWorkflows = () =>
    useRemoteWorkspace() && remoteWorkflows() !== null ? remoteWorkflows()! : getWorkflows();

  const workflowOptions = () => {
    const items = effectiveWorkflows().map((w) => {
      const title = w.title?.trim();
      return {
        value: w.name,
        title: title && title !== w.name ? `${title} (${w.name})` : w.name,
      };
    });
    const current = chosenWorkflow().trim();
    if (current && !items.some((it) => it.value === current)) {
      items.unshift({ value: current, title: current });
    }
    return items;
  };

  const selectedWorkflowTitle = () => {
    const current = chosenWorkflow().trim();
    if (!current) return "";
    const found = effectiveWorkflows().find((w) => w.name === current);
    return found?.title?.trim() || current;
  };

  const workspaceDefaultChatModel = (): string | null => {
    const dm = effectiveDefaultModel()?.trim();
    if (!dm) return null;
    const models = effectiveModels();
    if (models.length === 0) return dm;
    const found = models.find((m) => m.name === dm);
    return found && isChatModel(found) ? dm : null;
  };

  const autoSelectedModel = (): string => {
    if (workspaceDefaultChatModel()) return "__default__";
    const chatModels = effectiveModels().filter(isChatModel);
    const secs = effectiveSecrets();
    const wfs = effectiveWorkflows();
    const targetWf = wfs.find((w) => w.name === chosenWorkflow().trim());
    const targetModelName = targetWf?.model?.trim();

    if (targetModelName) {
      const match = chatModels.find((m) => m.name === targetModelName);
      if (match && match.provider !== "mock" && isModelReady(match, secs)) {
        return match.name;
      }
    }
    for (const wf of wfs) {
      const wfModel = wf.model?.trim();
      if (!wfModel) continue;
      const match = chatModels.find((m) => m.name === wfModel);
      if (match && match.provider !== "mock" && isModelReady(match, secs)) {
        return match.name;
      }
    }
    const readyReal = chatModels.find(
      (m) => m.provider !== "mock" && isModelReady(m, secs),
    );
    if (readyReal) return readyReal.name;
    if (targetModelName) {
      const match = chatModels.find((m) => m.name === targetModelName);
      if (match && isModelReady(match, secs)) {
        return match.name;
      }
    }
    if (secs.length === 0) {
      if (targetModelName) {
        const match = chatModels.find(
          (m) => m.name === targetModelName && m.provider !== "mock",
        );
        if (match) return match.name;
      }
      const realChatModels = chatModels.filter((m) => m.provider !== "mock");
      if (realChatModels.length === 1) {
        return realChatModels[0]!.name;
      }
    }
    return "";
  };

  const selectedModelValue = () => userPickedModel() ?? autoSelectedModel();

  const modelOptions = () => {
    const defaultChat = workspaceDefaultChatModel();
    const secs = effectiveSecrets();
    const items = effectiveModels()
      .filter(isChatModel)
      .map((m) => ({
        value: m.name,
        title: `${m.name} · ${modelReadinessSuffix(isModelReady(m, secs), m.provider === "mock")}`,
      }));
    if (defaultChat) {
      items.unshift({
        value: "__default__",
        title: L(`Workspace default (${defaultChat})`, `工作区默认（${defaultChat}）`),
      });
    }
    return items;
  };

  const handleOpenModelSettings = () => {
    const wsId = targetWorkspaceId().trim();
    closeEvolveDialog();
    if (
      wsId &&
      wsId !== getActiveWorkspaceId() &&
      getWorkspaces().some((w) => w.id === wsId)
    ) {
      void selectWorkspace(wsId);
    }
    setSettingsTab("models");
    selectSection("settings");
  };

  const hasSeedContext = () => Boolean(seedRunId() || feedbackId() || gapQuery());

  const handleSubmit = async () => {
    if (submitting()) return;
    const wfName = chosenWorkflow().trim();
    const reqText = requirement().trim();
    if (!wfName) {
      errorMsg.set(L("Select a target workflow first.", "请先选择目标工作流。"));
      return;
    }
    if (!reqText) {
      errorMsg.set(L("Describe what should be improved or fixed.", "请填写优化或修复需求说明。"));
      return;
    }

    let parsedSample: Record<string, unknown> | undefined;
    const rawSample = sampleInputJson().trim();
    if (rawSample) {
      try {
        const obj = JSON.parse(rawSample);
        if (!obj || typeof obj !== "object" || Array.isArray(obj)) {
          errorMsg.set(L("Sample input must be a JSON object.", "示例输入必须是 JSON 对象。"));
          return;
        }
        parsedSample = obj as Record<string, unknown>;
      } catch (err) {
        errorMsg.set(
          err instanceof Error
            ? L(`Invalid sample input JSON: ${err.message}`, `示例输入 JSON 无效：${err.message}`)
            : String(err),
        );
        return;
      }
    }

    errorMsg.set(null);
    submitting.set(true);
    const wsId = targetWorkspaceId() || getActiveWorkspaceId();
    const pickedModel = selectedModelValue().trim();
    const model = pickedModel && pickedModel !== "__default__" ? pickedModel : undefined;

    try {
      if (props.onSubmitOverride) {
        await props.onSubmitOverride({
          workspaceId: wsId,
          workflowName: wfName,
          requirement: reqText,
          seedRunId: seedRunId() ?? undefined,
          feedbackId: feedbackId() ?? undefined,
          gapQuery: gapQuery() ?? undefined,
          sampleInput: parsedSample,
          model,
        });
        closeEvolveDialog();
      } else {
        await evolveWorkflow({
          workspaceId: wsId,
          workflowName: wfName,
          requirement: reqText,
          seedRunId: seedRunId() ?? undefined,
          feedbackId: feedbackId() ?? undefined,
          gapQuery: gapQuery() ?? undefined,
          sampleInput: parsedSample,
          model,
          navigateToRun: true,
        });
      }
    } catch (err) {
      const rawMsg = err instanceof Error ? err.message : String(err);
      const msg = rawMsg.includes("no_model_resolved")
        ? L(
            "No available chat model found. Configure a chat model in Settings › Models or select an optimizer model above.",
            "未找到可用的对话模型，请先前往「设置 › 模型」配置对话模型（或设为默认），或在上方手动选择模型。",
          )
        : rawMsg;
      errorMsg.set(msg);
      pushToast({
        title: L("Failed to start workflow evolution", "启动工作流优化失败"),
        description: msg,
        tone: "danger",
      });
    } finally {
      submitting.set(false);
    }
  };

  return (
    <ModalDialog
      open={isEvolveDialogOpen()}
      testID="workflow-evolve-dialog"
      width={560}
      title={L("Evolve Workflow", "优化工作流")}
      description={L(
        "Stage changes in an isolated Candidate, verify with static checks, tests, and a sandboxed trial, then review diffs before going live.",
        "将在隔离候选副本中修改并执行静态校验、测试与沙盒试跑，经您审批后再切换上线。",
      )}
      onOpenChange={(open) => {
        if (!open) closeEvolveDialog();
      }}
    >
      <Scroll style={{ maxHeight: 540 }}>
        <View style={{ gap: 14 }}>
          {/* Target Workflow Badge + Selector */}
          <Field label={L("Target Workflow", "目标工作流")} required>
            <View style={{ gap: 8 }}>
              <If when={Boolean(chosenWorkflow())}>
                <View
                  testID="evolve-target-workflow-badge"
                  style={{
                    flexDirection: "row",
                    alignItems: "center",
                    gap: 8,
                    paddingHorizontal: 10,
                    paddingVertical: 7,
                    borderRadius: corner.item,
                    borderCurve: "continuous",
                    borderWidth: 1,
                    borderColor: cardEdge(),
                    backgroundColor: colors.inset,
                  }}
                >
                  <Icon name="sparkles" size={14} tint={colors.info} />
                  <Text style={{ fontSize: 13.5, fontWeight: "600", color: colors.text }}>
                    {selectedWorkflowTitle()}
                  </Text>
                  <Badge size="sm" variant="neutral" label={chosenWorkflow()} />
                </View>
              </If>
              <If when={workflowOptions().length > 1 || !chosenWorkflow()}>
                <SelectField
                  testID="evolve-workflow-select"
                  accessibilityLabel={L("Target workflow", "选择目标工作流")}
                  value={chosenWorkflow() || null}
                  items={workflowOptions()}
                  searchable={workflowOptions().length > 5}
                  placeholder={L("Select workflow…", "选择工作流…")}
                  onChange={(val) => {
                    if (val) chosenWorkflow.set(val);
                  }}
                />
              </If>
            </View>
          </Field>

          {/* Seed Context Pills (seed_run_id / feedback_id / gap_query) */}
          <If when={hasSeedContext()}>
            <View testID="evolve-seed-context-pills" style={{ gap: 6 }}>
              <Text style={{ fontSize: 12.5, fontWeight: "500", color: colors.muted }}>
                {L("Seed context", "关联上下文")}
              </Text>
              <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 6 }}>
                <If when={Boolean(seedRunId())}>
                  <View
                    testID="evolve-seed-run-pill"
                    style={{
                      flexDirection: "row",
                      alignItems: "center",
                      gap: 4,
                      paddingLeft: 8,
                      paddingRight: 4,
                      paddingVertical: 3,
                      borderRadius: corner.badge,
                      borderCurve: "continuous",
                      borderWidth: 1,
                      borderColor: alpha(colors.info, 0.35),
                      backgroundColor: tints.info,
                    }}
                  >
                    <Icon name="activity" size={12} tint={colors.info} />
                    <Text style={{ fontFamily: mono, fontSize: 12, color: colors.info }}>
                      {`run:${seedRunId()}`}
                    </Text>
                    <IconButton
                      icon="close"
                      size="sm"
                      label={L("Clear seed run", "清除关联运行")}
                      testID="evolve-clear-seed-run-btn"
                      onPress={() => seedRunId.set(null)}
                    />
                  </View>
                </If>
                <If when={Boolean(feedbackId())}>
                  <View
                    testID="evolve-seed-feedback-pill"
                    style={{
                      flexDirection: "row",
                      alignItems: "center",
                      gap: 4,
                      paddingLeft: 8,
                      paddingRight: 4,
                      paddingVertical: 3,
                      borderRadius: corner.badge,
                      borderCurve: "continuous",
                      borderWidth: 1,
                      borderColor: alpha(colors.warn, 0.35),
                      backgroundColor: tints.warn,
                    }}
                  >
                    <Icon name="thumbs-down" size={12} tint={colors.warn} />
                    <Text style={{ fontFamily: mono, fontSize: 12, color: colors.warn }}>
                      {`feedback:${feedbackId()}`}
                    </Text>
                    <IconButton
                      icon="close"
                      size="sm"
                      label={L("Clear feedback context", "清除关联反馈")}
                      testID="evolve-clear-seed-feedback-btn"
                      onPress={() => feedbackId.set(null)}
                    />
                  </View>
                </If>
                <If when={Boolean(gapQuery())}>
                  <View
                    testID="evolve-seed-gap-pill"
                    style={{
                      flexDirection: "row",
                      alignItems: "center",
                      gap: 4,
                      maxWidth: "100%",
                      paddingLeft: 8,
                      paddingRight: 4,
                      paddingVertical: 3,
                      borderRadius: corner.badge,
                      borderCurve: "continuous",
                      borderWidth: 1,
                      borderColor: alpha(colors.accent, 0.3),
                      backgroundColor: tints.accent,
                    }}
                  >
                    <Icon name="feedback-gap" size={12} tint={colors.accent} />
                    <Text
                      style={{
                        flexShrink: 1,
                        fontSize: 12,
                        color: colors.text,
                        numberOfLines: 1,
                      }}
                    >
                      {L(`Gap: ${gapQuery()}`, `缺口：${gapQuery()}`)}
                    </Text>
                    <IconButton
                      icon="close"
                      size="sm"
                      label={L("Clear gap query", "清除知识缺口问题")}
                      testID="evolve-clear-seed-gap-btn"
                      onPress={() => gapQuery.set(null)}
                    />
                  </View>
                </If>
              </View>
            </View>
          </If>

          {/* Requirement Textarea */}
          <Field
            label={L("Evolution Requirement", "优化目标与需求说明")}
            required
            description={L(
              "Explain the desired behavior change, bug fix, or output contract adjustment.",
              "说明需要修复的问题、期望的流程改动或新增的校验/输出要求。",
            )}
          >
            <Textarea
              testID="evolve-requirement-input"
              accessibilityLabel={L("Evolution requirement", "优化需求说明")}
              minHeight={108}
              value={requirement()}
              placeholder={L(
                "e.g. Fix empty SQL query filter on cancelled orders and cite refund_policy.md in final output…",
                "例如：修复订单查询过滤条件并补充引用 refund_policy.md 的结论说明…",
              )}
              onChange={(val) => {
                requirement.set(val);
                errorMsg.set(null);
              }}
            />
          </Field>

          {/* Model Override Picker */}
          <Field label={L("Optimizer Model (optional)", "优化模型（可选）")}>
            <View style={{ gap: 8 }}>
              <SelectField
                testID="evolve-model-select"
                accessibilityLabel={L("Model override", "选择模型")}
                value={selectedModelValue() || null}
                placeholder={L("Select a configured chat model…", "选择已配置的对话模型…")}
                items={modelOptions()}
                onChange={(val) => {
                  userPickedModel.set(val ?? null);
                  errorMsg.set(null);
                }}
              />
              <If when={!selectedModelValue()}>
                <View
                  testID="evolve-model-setup-banner"
                  style={{
                    flexDirection: "row",
                    alignItems: "center",
                    justifyContent: "space-between",
                    gap: 8,
                    flexWrap: "wrap",
                    padding: 10,
                    borderRadius: corner.item,
                    borderCurve: "continuous",
                    borderWidth: 1,
                    borderColor: alpha(colors.warn, 0.35),
                    backgroundColor: tints.warn,
                  }}
                >
                  <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flex: 1 }}>
                    <Icon name="alert" size={14} tint={colors.warn} />
                    <Text style={{ flex: 1, fontSize: 12, color: colors.text }}>
                      {L(
                        "No ready chat model is configured for this workspace. Configure a model or API key in Settings › Models, or select a model above.",
                        "当前工作区尚未配置可用的对话模型。请前往「设置 › 模型」配置模型与密钥（或设为默认），或在上方手动选择模型。",
                      )}
                    </Text>
                  </View>
                  <Button
                    size="sm"
                    variant="outline"
                    icon="settings"
                    testID="evolve-open-model-settings-btn"
                    label={L("Model settings…", "前往模型设置…")}
                    onPress={handleOpenModelSettings}
                  />
                </View>
              </If>
            </View>
          </Field>

          {/* Optional Sample Input JSON */}
          <View
            style={{
              borderRadius: corner.field,
              borderCurve: "continuous",
              borderWidth: 1,
              borderColor: cardEdge(),
              backgroundColor: colors.inset,
              overflow: "hidden",
            }}
          >
            <DisclosureButton
              expanded={sampleInputOpen()}
              testID="evolve-sample-input-toggle"
              accessibilityLabel={L("Toggle sample trial input", "展开或收起示例试跑输入")}
              onPress={() => sampleInputOpen.update((v) => !v)}
              style={{
                flexDirection: "row",
                alignItems: "center",
                gap: 8,
                paddingHorizontal: 12,
                paddingVertical: 9,
              }}
            >
              <>
                <Icon
                  name={sampleInputOpen() ? "chevron-down" : "chevron"}
                  size={13}
                  tint={colors.faint}
                />
                <Text style={{ flex: 1, fontSize: 12.5, fontWeight: "600", color: colors.muted }}>
                  {L("Sample trial input JSON (optional)", "示例试跑输入 JSON（可选）")}
                </Text>
                <If when={Boolean(sampleInputJson().trim())}>
                  <Badge size="sm" variant="info" label={L("Provided", "已填写")} />
                </If>
              </>
            </DisclosureButton>
            <Collapsible
              open={sampleInputOpen()}
              content={
                <View style={{ paddingHorizontal: 12, paddingBottom: 12, gap: 6 }}>
                  <Text style={{ fontSize: 12, color: colors.faint }}>
                    {L(
                      "Used for sandboxed L3 trial execution when no historical run input is selected.",
                      "当未关联历史运行或缺少必填入参时，用于 L3 沙盒试跑。",
                    )}
                  </Text>
                  <Textarea
                    testID="evolve-sample-input-json"
                    accessibilityLabel={L("Sample trial input JSON", "示例试跑输入 JSON")}
                    monospace
                    minHeight={80}
                    value={sampleInputJson()}
                    placeholder='{"question": "How do refunds work?"}'
                    onChange={(val) => {
                      sampleInputJson.set(val);
                      errorMsg.set(null);
                    }}
                  />
                </View>
              }
            />
          </View>

          <If when={Boolean(errorMsg())}>
            <View
              testID="evolve-dialog-error"
              style={{
                padding: 10,
                borderRadius: corner.item,
                borderWidth: 1,
                borderColor: alpha(colors.danger, 0.35),
                backgroundColor: tints.danger,
              }}
            >
              <Text style={{ fontSize: 12.5, color: colors.danger }}>{errorMsg()!}</Text>
            </View>
          </If>

          <View style={{ flexDirection: "row", justifyContent: "flex-end", gap: 8, paddingTop: 4 }}>
            <Button
              variant="ghost"
              label={L("Cancel", "取消")}
              testID="evolve-cancel-btn"
              disabled={submitting()}
              onPress={() => closeEvolveDialog()}
            />
            <Button
              variant="primary"
              icon="sparkles"
              label={L("Start Evolution", "开始优化")}
              testID="evolve-submit-btn"
              loading={submitting()}
              disabled={!chosenWorkflow().trim() || !requirement().trim() || submitting()}
              onPress={() => void handleSubmit()}
            />
          </View>
        </View>
      </Scroll>
    </ModalDialog>
  );
}
