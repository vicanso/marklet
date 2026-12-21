import { effect, reduceMotion, Scroll, signal, Text, untracked, View } from "nsh";
import { L, localizeRevertMode, localizeRevisionKind } from "../lib/i18n";
import { formatLocalClock, since } from "../lib/time";
import {
  closeRevisionsDialog,
  createRevisionSnapshot,
  discardCandidate,
  fetchRevisionDetail,
  getActiveWorkspaceId,
  getRevisions,
  getRevisionsLaunchIntent,
  getSelectedRevisionDetail,
  getStagedRevertCandidate,
  isRevisionsDialogOpen,
  isRevisionsLoading,
  openRunDetail,
  promoteCandidate,
  refreshRevisions,
  stageRevisionRevert,
} from "../store/appStore";
import type {
  CandidateDetail,
  RevertMode,
  RevisionDetail,
  RevisionKind,
  RevisionSummary,
} from "../store/types";
import {
  ActionSurface,
  alpha,
  Badge,
  type BadgeVariant,
  Button,
  cardEdge,
  CodeBlock,
  colors,
  corner,
  duration,
  Empty,
  fill,
  Icon,
  Input,
  ModalDialog,
  mono,
  pushToast,
  Segmented,
  Spinner,
  tints,
} from "../ui";
import { CandidateDiffList, CandidateVerificationSummary } from "./CandidateReviewSection";

function revisionKindBadgeVariant(kind: RevisionKind): BadgeVariant {
  switch (kind) {
    case "manual":
      return "info";
    case "promoted":
      return "accent";
    case "reverted":
      return "warn";
    case "baseline":
    default:
      return "neutral";
  }
}

export interface WorkflowRevisionsDialogProps {
  /** Optional API overrides for deterministic unit tests without a running daemon. */
  actionsOverride?: {
    listRevisions?: (opts: {
      workspaceId: string;
      workflow?: string;
    }) => Promise<RevisionSummary[]>;
    getRevision?: (revisionId: string, workspaceId: string) => Promise<RevisionDetail>;
    createSnapshot?: (opts: {
      workspaceId: string;
      workflow?: string;
      summary?: string;
    }) => Promise<RevisionDetail>;
    stageRevert?: (
      revisionId: string,
      opts: { workspaceId: string; mode: RevertMode },
    ) => Promise<CandidateDetail>;
    promoteCandidate?: (candidateId: string, workspaceId: string) => Promise<RevisionDetail>;
    discardCandidate?: (candidateId: string, workspaceId: string) => Promise<boolean>;
  };
}

/** Workspace Revisions browser with snapshot creation, diff inspection, and validated Candidate rollback. */
export function WorkflowRevisionsDialog(props: WorkflowRevisionsDialogProps) {
  const scopeMode = signal<"workflow" | "workspace">("workspace");
  const targetWorkflow = signal<string | null>(null);
  const targetWorkspaceId = signal<string>("");
  const selectedRevisionId = signal<string | null>(null);
  const detailLoading = signal(false);

  const snapshotComposerOpen = signal(false);
  const snapshotSummary = signal("");
  const creatingSnapshot = signal(false);

  const revertMode = signal<RevertMode>("undo_revision");
  const stagingRevert = signal(false);
  const promotingRevert = signal(false);
  const discardingRevert = signal(false);
  const actionError = signal<string | null>(null);
  const expandedSnapshotFile = signal<string | null>(null);

  let lastIntentSeq = -1;

  const effectiveFilterWorkflow = (): string | undefined =>
    scopeMode() === "workflow" && targetWorkflow() ? targetWorkflow()! : undefined;

  const loadListAndSelectFirst = async (wsId: string, wfFilter?: string) => {
    actionError.set(null);
    try {
      const list = props.actionsOverride?.listRevisions
        ? await props.actionsOverride.listRevisions({ workspaceId: wsId, workflow: wfFilter })
        : await refreshRevisions({ workspaceId: wsId, workflow: wfFilter, limit: 50 });
      if (props.actionsOverride?.listRevisions) {
        // Keep test override lists visible even without daemon store mutations.
        localOverrideRevisions.set(list);
      } else {
        localOverrideRevisions.set(null);
      }
      const firstId = list[0]?.revision_id ?? null;
      if (firstId) {
        await selectRevision(firstId, wsId);
      } else {
        selectedRevisionId.set(null);
        localOverrideDetail.set(null);
      }
    } catch (err) {
      actionError.set(err instanceof Error ? err.message : String(err));
    }
  };

  const localOverrideRevisions = signal<RevisionSummary[] | null>(null);
  const localOverrideDetail = signal<RevisionDetail | null>(null);
  const localOverrideCandidate = signal<CandidateDetail | null>(null);

  const revisionsList = (): RevisionSummary[] =>
    localOverrideRevisions() ?? getRevisions();

  const currentDetail = (): RevisionDetail | null =>
    localOverrideDetail() ?? getSelectedRevisionDetail();

  const currentStagedCandidate = (): CandidateDetail | null =>
    localOverrideCandidate() ?? getStagedRevertCandidate();

  const selectRevision = async (revisionId: string, wsIdOverride?: string) => {
    const wsId = wsIdOverride || targetWorkspaceId() || getActiveWorkspaceId();
    selectedRevisionId.set(revisionId);
    actionError.set(null);
    expandedSnapshotFile.set(null);
    localOverrideCandidate.set(null);
    detailLoading.set(true);
    try {
      const det = props.actionsOverride?.getRevision
        ? await props.actionsOverride.getRevision(revisionId, wsId)
        : await fetchRevisionDetail(revisionId, wsId);
      if (props.actionsOverride?.getRevision) {
        localOverrideDetail.set(det);
      } else {
        localOverrideDetail.set(null);
      }
      const kind = det.revision.kind;
      revertMode.set(
        kind === "baseline" || kind === "manual" ? "restore_snapshot" : "undo_revision",
      );
    } catch (err) {
      actionError.set(err instanceof Error ? err.message : String(err));
    } finally {
      detailLoading.set(false);
    }
  };

  effect(() => {
    if (!isRevisionsDialogOpen()) {
      lastIntentSeq = -1;
      snapshotComposerOpen.set(false);
      snapshotSummary.set("");
      actionError.set(null);
      localOverrideRevisions.set(null);
      localOverrideDetail.set(null);
      localOverrideCandidate.set(null);
      return;
    }
    const intent = getRevisionsLaunchIntent();
    const seq = intent?.seq ?? 0;
    if (seq === lastIntentSeq) return;
    lastIntentSeq = seq;

    const wsId = intent?.workspaceId?.trim() || untracked(getActiveWorkspaceId);
    const wfName = intent?.workflowName?.trim() || null;
    targetWorkspaceId.set(wsId);
    targetWorkflow.set(wfName);
    scopeMode.set(wfName ? "workflow" : "workspace");
    selectedRevisionId.set(null);
    snapshotComposerOpen.set(false);
    snapshotSummary.set("");
    actionError.set(null);
    void loadListAndSelectFirst(wsId, wfName ?? undefined);
  });

  const handleChangeScope = (nextScope: "workflow" | "workspace") => {
    scopeMode.set(nextScope);
    const wsId = targetWorkspaceId() || getActiveWorkspaceId();
    const wfFilter = nextScope === "workflow" ? targetWorkflow() ?? undefined : undefined;
    void loadListAndSelectFirst(wsId, wfFilter);
  };

  const handleCreateSnapshot = async () => {
    if (creatingSnapshot()) return;
    creatingSnapshot.set(true);
    actionError.set(null);
    const wsId = targetWorkspaceId() || getActiveWorkspaceId();
    const wf = effectiveFilterWorkflow();
    const summary = snapshotSummary().trim() || undefined;
    try {
      const created = props.actionsOverride?.createSnapshot
        ? await props.actionsOverride.createSnapshot({ workspaceId: wsId, workflow: wf, summary })
        : await createRevisionSnapshot({ workspaceId: wsId, workflow: wf, summary });
      snapshotComposerOpen.set(false);
      snapshotSummary.set("");
      if (props.actionsOverride?.createSnapshot) {
        localOverrideRevisions.update((prev) =>
          prev ? [created.revision, ...prev] : [created.revision],
        );
        localOverrideDetail.set(created);
      }
      selectedRevisionId.set(created.revision.revision_id);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      actionError.set(msg);
      pushToast({
        title: L("Failed to create snapshot", "创建快照失败"),
        description: msg,
        tone: "danger",
      });
    } finally {
      creatingSnapshot.set(false);
    }
  };

  const handleStageRevert = async () => {
    const det = currentDetail();
    if (!det || stagingRevert()) return;
    stagingRevert.set(true);
    actionError.set(null);
    const wsId = targetWorkspaceId() || getActiveWorkspaceId();
    const rev = det.revision;
    const effectiveMode: RevertMode =
      rev.kind === "baseline" || rev.kind === "manual" ? "restore_snapshot" : revertMode();
    try {
      const cand = props.actionsOverride?.stageRevert
        ? await props.actionsOverride.stageRevert(rev.revision_id, {
            workspaceId: wsId,
            mode: effectiveMode,
          })
        : await stageRevisionRevert(rev.revision_id, {
            workspaceId: wsId,
            mode: effectiveMode,
          });
      if (props.actionsOverride?.stageRevert) {
        localOverrideCandidate.set(cand);
      }
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      actionError.set(msg);
      pushToast({
        title: L("Could not stage revert candidate", "无法暂存回退候选"),
        description: msg,
        tone: "danger",
      });
    } finally {
      stagingRevert.set(false);
    }
  };

  const handleConfirmRevert = async () => {
    const cand = currentStagedCandidate();
    if (!cand || promotingRevert()) return;
    promotingRevert.set(true);
    actionError.set(null);
    const wsId = targetWorkspaceId() || getActiveWorkspaceId();
    try {
      const rev = props.actionsOverride?.promoteCandidate
        ? await props.actionsOverride.promoteCandidate(cand.candidate_id, wsId)
        : await promoteCandidate(cand.candidate_id, { workspaceId: wsId });
      if (props.actionsOverride?.promoteCandidate) {
        localOverrideCandidate.set(null);
        localOverrideRevisions.update((prev) =>
          prev ? [rev.revision, ...prev] : [rev.revision],
        );
        localOverrideDetail.set(rev);
      }
      selectedRevisionId.set(rev.revision.revision_id);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      actionError.set(msg);
      pushToast({
        title: L("Failed to apply revert", "切换回退版本失败"),
        description: msg,
        tone: "danger",
      });
    } finally {
      promotingRevert.set(false);
    }
  };

  const handleDiscardRevert = async () => {
    const cand = currentStagedCandidate();
    if (!cand || discardingRevert()) return;
    discardingRevert.set(true);
    actionError.set(null);
    const wsId = targetWorkspaceId() || getActiveWorkspaceId();
    try {
      if (props.actionsOverride?.discardCandidate) {
        await props.actionsOverride.discardCandidate(cand.candidate_id, wsId);
        localOverrideCandidate.set(null);
      } else {
        await discardCandidate(cand.candidate_id, wsId);
      }
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      actionError.set(msg);
    } finally {
      discardingRevert.set(false);
    }
  };

  const snapshotFilesList = (): Array<[string, string]> => {
    const det = currentDetail();
    if (!det?.files) return [];
    return Object.entries(det.files).sort(([a], [b]) => a.localeCompare(b));
  };

  return (
    <ModalDialog
      open={isRevisionsDialogOpen()}
      testID="workflow-revisions-dialog"
      width={920}
      title={L("Workspace Revisions", "修订历史与版本回退")}
      description={L(
        "Inspect immutable workspace snapshots and validate rollbacks inside an isolated Candidate before switching live.",
        "查看不可变工作区修订快照，并在切换上线前于隔离候选副本中完成校验与回退。",
      )}
      onOpenChange={(open) => {
        if (!open) closeRevisionsDialog();
      }}
    >
      <View style={{ gap: 12 }}>
        {/* Top Filter + Snapshot Toolbar */}
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 10,
            flexWrap: "wrap",
          }}
        >
          <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
            <If
              when={Boolean(targetWorkflow())}
              else={
                <Badge
                  size="sm"
                  variant="neutral"
                  label={L("Whole workspace", "整个工作区")}
                />
              }
            >
              <Segmented
                size="small"
                value={scopeMode()}
                accessibilityLabel={L("Filter revisions scope", "筛选修订范围")}
                options={[
                  {
                    value: "workflow",
                    label: targetWorkflow() ?? "",
                    testID: "revisions-scope-workflow",
                  },
                  {
                    value: "workspace",
                    label: L("All workspace", "全部工作区"),
                    testID: "revisions-scope-workspace",
                  },
                ]}
                onChange={(val) => handleChangeScope(val as "workflow" | "workspace")}
              />
            </If>
          </View>

          <Button
            size="sm"
            variant="outline"
            icon="bookmark"
            label={L("Snapshot", "创建快照")}
            testID="revisions-snapshot-btn"
            onPress={() => snapshotComposerOpen.update((v) => !v)}
          />
        </View>

        {/* Inline Snapshot Bar */}
        <If when={snapshotComposerOpen()}>
          <View
            testID="revisions-snapshot-bar"
            style={{
              flexDirection: "row",
              alignItems: "center",
              gap: 8,
              padding: 10,
              borderRadius: corner.field,
              borderCurve: "continuous",
              borderWidth: 1,
              borderColor: cardEdge(),
              backgroundColor: colors.inset,
            }}
          >
            <Input
              testID="revisions-snapshot-summary-input"
              value={snapshotSummary()}
              placeholder={L(
                "Optional snapshot label (e.g. Before refactor)…",
                "可选快照说明（如：重构前备份）…",
              )}
              onChange={(val) => snapshotSummary.set(val)}
              onSubmit={() => void handleCreateSnapshot()}
              style={{ flex: 1 }}
            />
            <Button
              size="sm"
              variant="ghost"
              label={L("Cancel", "取消")}
              disabled={creatingSnapshot()}
              onPress={() => snapshotComposerOpen.set(false)}
            />
            <Button
              size="sm"
              variant="primary"
              icon="check"
              label={L("Save Snapshot", "保存快照")}
              testID="revisions-snapshot-confirm-btn"
              loading={creatingSnapshot()}
              onPress={() => void handleCreateSnapshot()}
            />
          </View>
        </If>

        <If when={Boolean(actionError())}>
          <View
            testID="revisions-error-banner"
            style={{
              padding: 10,
              borderRadius: corner.item,
              borderWidth: 1,
              borderColor: alpha(colors.danger, 0.35),
              backgroundColor: tints.danger,
              flexDirection: "row",
              alignItems: "center",
              gap: 8,
            }}
          >
            <Icon name="alert" size={14} tint={colors.danger} />
            <Text style={{ flex: 1, fontSize: 12.5, color: colors.danger }}>{actionError()!}</Text>
          </View>
        </If>

        {/* Master-Detail Area */}
        <View
          style={{
            flexDirection: "row",
            gap: 12,
            height: 440,
            minHeight: 360,
          }}
        >
          {/* Left: RevisionSummary List */}
          <View
            style={{
              width: 280,
              flexShrink: 0,
              borderRadius: corner.field,
              borderCurve: "continuous",
              borderWidth: 1,
              borderColor: cardEdge(),
              backgroundColor: colors.inset,
              overflow: "hidden",
            }}
          >
            <If
              when={!isRevisionsLoading() || revisionsList().length > 0}
              else={
                <View style={{ flex: 1, alignItems: "center", justifyContent: "center", gap: 8 }}>
                  <Spinner size={16} tint={colors.muted} />
                  <Text style={{ fontSize: 12.5, color: colors.muted }}>
                    {L("Loading revisions…", "加载修订历史…")}
                  </Text>
                </View>
              }
            >
              <If
                when={revisionsList().length > 0}
                else={
                  <Empty
                    icon="history"
                    title={L("No revisions yet", "暂无修订记录")}
                    description={L(
                      "Create a manual snapshot or promote an evolved Candidate to track revisions.",
                      "可先创建手动快照，或完成一次优化切换后在此追踪版本历史。",
                    )}
                    style={{ flex: 1, paddingVertical: 24 }}
                  />
                }
              >
                <Scroll style={{ flex: 1 }} contentStyle={{ padding: 6, gap: 4 }}>
                  <Each of={revisionsList()} key={(rev) => rev.revision_id}>
                    {(rev) => {
                      const selected = () => selectedRevisionId() === rev().revision_id;
                      return (
                        <ActionSurface
                          testID={`revision-row-${rev().revision_id}`}
                          selected={selected()}
                          accessibilityLabel={`${localizeRevisionKind(rev().kind)} ${rev().summary || rev().revision_id}`}
                          onPress={() => void selectRevision(rev().revision_id)}
                          hoverStyle={{
                            backgroundColor: selected()
                              ? alpha(colors.text, fill.selected)
                              : alpha(colors.text, fill.ghostHover),
                          }}
                          style={{
                            paddingHorizontal: 10,
                            paddingVertical: 8,
                            borderRadius: corner.item,
                            borderCurve: "continuous",
                            borderWidth: 1,
                            borderColor: selected()
                              ? alpha(colors.accent, 0.35)
                              : "transparent",
                            backgroundColor: selected()
                              ? alpha(colors.text, fill.selected)
                              : "transparent",
                            gap: 4,
                            transitionProperty: reduceMotion()
                              ? "none"
                              : "background-color, border-color",
                            transitionDuration: duration.quick,
                          }}
                        >
                          <>
                            <View
                              style={{
                                flexDirection: "row",
                                alignItems: "center",
                                gap: 6,
                                flexWrap: "wrap",
                              }}
                            >
                              <Badge
                                size="sm"
                                variant={revisionKindBadgeVariant(rev().kind)}
                                label={localizeRevisionKind(rev().kind)}
                              />
                              <If when={Boolean(rev().target_workflow)}>
                                <Badge size="sm" variant="neutral" label={rev().target_workflow!} />
                              </If>
                            </View>
                            <Text
                              style={{
                                fontSize: 13,
                                fontWeight: selected() ? "600" : "500",
                                color: colors.text,
                                numberOfLines: 2,
                              }}
                            >
                              {rev().summary || rev().revision_id}
                            </Text>
                            <View
                              style={{
                                flexDirection: "row",
                                alignItems: "center",
                                justifyContent: "space-between",
                                gap: 6,
                              }}
                            >
                              <Text
                                style={{
                                  fontSize: 11.5,
                                  color: colors.faint,
                                  fontVariant: ["tabular-nums"],
                                }}
                              >
                                {L(
                                  `${rev().changed_files.length} file${rev().changed_files.length === 1 ? "" : "s"}`,
                                  `${rev().changed_files.length} 个文件`,
                                )}
                              </Text>
                              <Text
                                style={{
                                  fontSize: 11.5,
                                  color: colors.faint,
                                  fontVariant: ["tabular-nums"],
                                }}
                              >
                                {since(rev().created_at)}
                              </Text>
                            </View>
                          </>
                        </ActionSurface>
                      );
                    }}
                  </Each>
                </Scroll>
              </If>
            </If>
          </View>

          {/* Right: RevisionDetail or Staged Revert Candidate Review */}
          <View
            style={{
              flex: 1,
              minWidth: 0,
              borderRadius: corner.field,
              borderCurve: "continuous",
              borderWidth: 1,
              borderColor: cardEdge(),
              backgroundColor: colors.background,
              overflow: "hidden",
            }}
          >
            <If
              when={Boolean(currentStagedCandidate())}
              else={
                <If
                  when={!detailLoading()}
                  else={
                    <View style={{ flex: 1, alignItems: "center", justifyContent: "center", gap: 8 }}>
                      <Spinner size={16} tint={colors.muted} />
                      <Text style={{ fontSize: 12.5, color: colors.muted }}>
                        {L("Loading revision detail…", "加载修订详情…")}
                      </Text>
                    </View>
                  }
                >
                  <If
                    when={Boolean(currentDetail())}
                    else={
                      <Empty
                        icon="document"
                        title={L("Select a revision", "选择一条修订记录")}
                        description={L(
                          "View file diffs and stage a validated rollback Candidate.",
                          "查看变更差异，并通过候选校验流程安全回退。",
                        )}
                        style={{ flex: 1 }}
                      />
                    }
                  >
                    {() => {
                      const det = () => currentDetail()!;
                      const rev = () => det().revision;
                      const allowsModeChoice = () =>
                        rev().kind === "promoted" || rev().kind === "reverted";

                      return (
                        <Scroll style={{ flex: 1 }} contentStyle={{ padding: 14, gap: 14 }}>
                          {/* Revision Header */}
                          <View style={{ gap: 8 }}>
                            <View
                              style={{
                                flexDirection: "row",
                                alignItems: "center",
                                justifyContent: "space-between",
                                gap: 8,
                                flexWrap: "wrap",
                              }}
                            >
                              <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
                                <Badge
                                  variant={revisionKindBadgeVariant(rev().kind)}
                                  label={localizeRevisionKind(rev().kind)}
                                />
                                <If when={Boolean(rev().target_workflow)}>
                                  <Badge variant="neutral" label={rev().target_workflow!} />
                                </If>
                                <Badge
                                  size="sm"
                                  variant={rev().verification_passed ? "info" : "danger"}
                                  label={
                                    rev().verification_passed
                                      ? L("Verified", "已通过校验")
                                      : L("Unverified", "未通过校验")
                                  }
                                />
                              </View>
                              <Text
                                style={{
                                  fontFamily: mono,
                                  fontSize: 11.5,
                                  color: colors.faint,
                                }}
                              >
                                {rev().revision_id}
                              </Text>
                            </View>

                            <Text style={{ fontSize: 14, fontWeight: "600", color: colors.text }}>
                              {rev().summary || L("Workspace revision", "工作区修订记录")}
                            </Text>

                            <View
                              style={{
                                flexDirection: "row",
                                alignItems: "center",
                                justifyContent: "space-between",
                                gap: 8,
                                flexWrap: "wrap",
                              }}
                            >
                              <Text
                                style={{
                                  fontSize: 12,
                                  color: colors.muted,
                                  fontVariant: ["tabular-nums"],
                                }}
                              >
                                {formatLocalClock(rev().created_at, true)}
                              </Text>

                              <View style={{ flexDirection: "row", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                                <If when={Boolean(rev().source_trace_id)}>
                                  <Button
                                    size="sm"
                                    variant="ghost"
                                    icon="activity"
                                    label={L("Open run", "查看运行")}
                                    testID="revision-open-run-btn"
                                    onPress={() => {
                                      const tid = rev().source_trace_id!;
                                      closeRevisionsDialog();
                                      void openRunDetail(tid);
                                    }}
                                  />
                                </If>
                                <If when={allowsModeChoice()}>
                                  <Segmented
                                    size="small"
                                    value={revertMode()}
                                    accessibilityLabel={L("Revert mode", "回退方式")}
                                    options={[
                                      {
                                        value: "undo_revision",
                                        label: localizeRevertMode("undo_revision"),
                                        testID: "revision-mode-undo",
                                      },
                                      {
                                        value: "restore_snapshot",
                                        label: localizeRevertMode("restore_snapshot"),
                                        testID: "revision-mode-restore",
                                      },
                                    ]}
                                    onChange={(val) => revertMode.set(val as RevertMode)}
                                  />
                                </If>
                                <Button
                                  size="sm"
                                  variant="primary"
                                  icon="recover"
                                  label={L("Revert", "回退")}
                                  testID="revision-revert-btn"
                                  loading={stagingRevert()}
                                  onPress={() => void handleStageRevert()}
                                />
                              </View>
                            </View>
                          </View>

                          <If when={Boolean(det().verification)}>
                            <CandidateVerificationSummary
                              verification={det().verification}
                              targetWorkflow={rev().target_workflow ?? undefined}
                              testIDPrefix="revision-detail-verify"
                            />
                          </If>

                          <If
                            when={det().diffs.length > 0}
                            else={
                              <If when={snapshotFilesList().length > 0}>
                                <View testID="revision-snapshot-files" style={{ gap: 6 }}>
                                  <Text style={{ fontSize: 12.5, fontWeight: "600", color: colors.muted }}>
                                    {L("Captured snapshot files", "快照包含的文件")}
                                  </Text>
                                  <Each of={snapshotFilesList()} key={([p]) => p}>
                                    {(entry) => {
                                      const isOpen = () => expandedSnapshotFile() === entry()[0];
                                      return (
                                        <View
                                          style={{
                                            borderRadius: corner.item,
                                            borderWidth: 1,
                                            borderColor: cardEdge(),
                                            backgroundColor: colors.surface,
                                            overflow: "hidden",
                                          }}
                                        >
                                          <ActionSurface
                                            testID={`revision-snapshot-file-${entry()[0]}`}
                                            onPress={() =>
                                              expandedSnapshotFile.set(isOpen() ? null : entry()[0])
                                            }
                                            style={{
                                              flexDirection: "row",
                                              alignItems: "center",
                                              gap: 8,
                                              paddingHorizontal: 10,
                                              paddingVertical: 7,
                                            }}
                                          >
                                            <>
                                              <Icon
                                                name={isOpen() ? "chevron-down" : "chevron"}
                                                size={12}
                                                tint={colors.faint}
                                              />
                                              <Text
                                                style={{
                                                  flex: 1,
                                                  fontFamily: mono,
                                                  fontSize: 12,
                                                  color: colors.text,
                                                }}
                                              >
                                                {entry()[0]}
                                              </Text>
                                            </>
                                          </ActionSurface>
                                          <If when={isOpen()}>
                                            <View style={{ padding: 8, borderTopWidth: 1, borderTopColor: cardEdge() }}>
                                              <CodeBlock text={entry()[1]} />
                                            </View>
                                          </If>
                                        </View>
                                      );
                                    }}
                                  </Each>
                                </View>
                              </If>
                            }
                          >
                            <CandidateDiffList diffs={det().diffs} testIDPrefix="revision-diff" />
                          </If>
                        </Scroll>
                      );
                    }}
                  </If>
                </If>
              }
            >
              {() => {
                const cand = () => currentStagedCandidate()!;
                const blocked = () => Boolean(cand().verification && !cand().verification!.passed);
                return (
                  <View testID="revert-candidate-review" style={{ flex: 1 }}>
                    <Scroll style={{ flex: 1 }} contentStyle={{ padding: 14, gap: 12 }}>
                      <View
                        style={{
                          padding: 12,
                          borderRadius: corner.item,
                          borderCurve: "continuous",
                          borderWidth: 1,
                          borderColor: alpha(colors.info, 0.35),
                          backgroundColor: tints.info,
                          gap: 4,
                        }}
                      >
                        <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
                          <Badge size="sm" variant="info" label={L("Revert Candidate", "回退候选")} />
                          <If when={Boolean(cand().target_workflow)}>
                            <Badge size="sm" variant="neutral" label={cand().target_workflow} />
                          </If>
                          <Text style={{ fontFamily: mono, fontSize: 11.5, color: colors.faint }}>
                            {cand().candidate_id}
                          </Text>
                        </View>
                        <Text style={{ fontSize: 13, color: colors.text }}>
                          {cand().summary || L("Validated rollback candidate ready for review.", "已生成回退候选并完成校验，确认后将切换生效。")}
                        </Text>
                      </View>

                      <CandidateVerificationSummary
                        verification={cand().verification}
                        targetWorkflow={cand().target_workflow}
                        testIDPrefix="revert-verify"
                      />

                      <CandidateDiffList diffs={cand().diffs} testIDPrefix="revert-diff" />
                    </Scroll>

                    <View
                      style={{
                        flexDirection: "row",
                        alignItems: "center",
                        justifyContent: "flex-end",
                        gap: 8,
                        paddingHorizontal: 14,
                        paddingVertical: 10,
                        borderTopWidth: 1,
                        borderTopColor: cardEdge(),
                        backgroundColor: colors.surface,
                      }}
                    >
                      <Button
                        size="sm"
                        variant="outline"
                        label={L("Discard", "放弃")}
                        testID="revert-discard-btn"
                        loading={discardingRevert()}
                        disabled={promotingRevert() || discardingRevert()}
                        onPress={() => void handleDiscardRevert()}
                      />
                      <Button
                        size="sm"
                        variant="primary"
                        icon="check"
                        label={L("Confirm Revert", "确认切换")}
                        testID="revert-confirm-btn"
                        loading={promotingRevert()}
                        disabled={blocked() || promotingRevert() || discardingRevert()}
                        onPress={() => void handleConfirmRevert()}
                      />
                    </View>
                  </View>
                );
              }}
            </If>
          </View>
        </View>
      </View>
    </ModalDialog>
  );
}
