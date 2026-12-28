import { effect, signal, Text, untracked, View } from "nsh";
import { L } from "../../lib/i18n";
import { useWorkbenchStore } from "../../store/workbenchStore";
import {
  Badge,
  Button,
  colors,
  Field,
  IconButton,
  Input,
  SettingsGroup,
  SettingsItem,
  Textarea,
} from "../../ui";

interface EditableActorGroupRow {
  rowId: number;
  name: string;
  membersText: string;
}

let nextActorGroupRowId = 1;

function groupsRecordToRows(groups: Record<string, string[]>): EditableActorGroupRow[] {
  return Object.keys(groups)
    .sort()
    .map((name) => ({
      rowId: nextActorGroupRowId++,
      name,
      membersText: (groups[name] ?? []).join(", "),
    }));
}

function parseMembers(text: string): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const part of text.split(/[\r\n,]+/)) {
    const trimmed = part.trim();
    if (!trimmed || seen.has(trimmed)) continue;
    seen.add(trimmed);
    out.push(trimmed);
  }
  return out;
}

export function ActorGroupsCard() {
  const store = useWorkbenchStore();
  const rows = signal<EditableActorGroupRow[]>(groupsRecordToRows(store.catalog.actorGroups()));
  const newGroupName = signal("");
  const newGroupMembers = signal("");
  const rawMode = signal(false);
  const saving = signal(false);
  const errorMsg = signal<string | null>(null);

  effect(() => {
    const groups = store.catalog.actorGroups();
    untracked(() => {
      rows.set(groupsRecordToRows(groups));
      errorMsg.set(null);
    });
  });

  const handleAddGroup = () => {
    const trimmed = newGroupName().trim();
    if (!trimmed) {
      errorMsg.set(L("Group name is required.", "请输入分组名称。"));
      return;
    }
    if (rows().some((r) => r.name.trim() === trimmed)) {
      errorMsg.set(L(`Group '${trimmed}' already exists.`, `分组 '${trimmed}' 已存在。`));
      return;
    }
    errorMsg.set(null);
    rows.update((prev) => [
      ...prev,
      { rowId: nextActorGroupRowId++, name: trimmed, membersText: newGroupMembers().trim() },
    ]);
    newGroupName.set("");
    newGroupMembers.set("");
  };

  const handleSaveVisual = async () => {
    if (saving()) return;
    errorMsg.set(null);
    const allRows = [...rows()];
    if (newGroupName().trim()) {
      allRows.push({
        rowId: nextActorGroupRowId++,
        name: newGroupName().trim(),
        membersText: newGroupMembers().trim(),
      });
    }
    const groups: Record<string, string[]> = {};
    for (const row of allRows) {
      const gName = row.name.trim();
      if (!gName) continue;
      if (!/^[a-zA-Z0-9_-]+$/.test(gName)) {
        errorMsg.set(
          L(
            `Invalid group name '${gName}'. Use letters, digits, '-' or '_'.`,
            `分组名称 '${gName}' 无效，仅允许字母、数字、'-' 与 '_'。`,
          ),
        );
        return;
      }
      if (Object.prototype.hasOwnProperty.call(groups, gName)) {
        errorMsg.set(L(`Duplicate group '${gName}'.`, `分组名称 '${gName}' 重复。`));
        return;
      }
      groups[gName] = parseMembers(row.membersText);
    }

    saving.set(true);
    try {
      await store.catalog.saveActorsGroups(groups);
      newGroupName.set("");
      newGroupMembers.set("");
    } catch (err) {
      errorMsg.set(err instanceof Error ? err.message : String(err));
    } finally {
      saving.set(false);
    }
  };

  const handleSaveYaml = async () => {
    if (saving()) return;
    errorMsg.set(null);
    saving.set(true);
    try {
      await store.catalog.saveActorsYaml(store.catalog.actorsYamlDraft());
    } catch (err) {
      errorMsg.set(err instanceof Error ? err.message : String(err));
    } finally {
      saving.set(false);
    }
  };

  return (
    <SettingsGroup title={L("Actor Groups (config/actors.yaml)", "执行主体分组 (config/actors.yaml)")}>
      <SettingsItem first>
        <View testID="actors-groups-card" style={{ gap: 10 }}>
          <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
            <View style={{ flex: 1, flexDirection: "row", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
              <Text style={{ fontSize: 12.5, color: colors.muted }}>
                {L(
                  "Define reusable actor groups referenced as group:<name> in workflow allowed_actors.",
                  "定义可在工作流 allowed_actors 中以 group:<组名> 引用的执行主体分组。",
                )}
              </Text>
              <Badge
                size="sm"
                variant="neutral"
                label={L(`${rows().length} group(s)`, `${rows().length} 个分组`)}
              />
            </View>
            <Button
              testID="actors-raw-toggle-btn"
              size="sm"
              variant="outline"
              label={rawMode() ? L("Visual Editor", "可视化编辑") : L("Edit YAML", "编辑 YAML")}
              onPress={() => rawMode.update((v) => !v)}
            />
          </View>

          <If when={store.catalog.actorDiagnostics().length > 0}>
            <View style={{ gap: 4 }}>
              <Each of={store.catalog.actorDiagnostics()} key={(d) => `${d.code}:${d.message}`}>
                {(diag) => (
                  <Text
                    style={{
                      fontSize: 12,
                      color: diag().severity === "error" ? colors.danger : colors.warn,
                    }}
                  >
                    {`[${diag().code}] ${diag().message}`}
                  </Text>
                )}
              </Each>
            </View>
          </If>

          <If
            when={!rawMode()}
            else={
              <View style={{ gap: 8 }}>
                <Textarea
                  testID="actors-yaml-input"
                  value={store.catalog.actorsYamlDraft()}
                  monospace
                  minHeight={160}
                  onChange={(val) => store.catalog.setActorsYamlDraft(val)}
                />
                <View style={{ flexDirection: "row", justifyContent: "flex-end" }}>
                  <Button
                    testID="actors-yaml-save-btn"
                    size="sm"
                    variant="primary"
                    icon="save"
                    loading={saving()}
                    label={L("Save YAML", "保存 YAML")}
                    onPress={() => void handleSaveYaml()}
                  />
                </View>
              </View>
            }
          >
            <View style={{ gap: 8 }}>
              <If when={rows().length === 0}>
                <Text style={{ fontSize: 12.5, color: colors.muted }}>
                  {L(
                    "No actor groups configured yet. Add one below (e.g. support_team -> user:alice, user:bob).",
                    "暂未配置执行主体分组，可在下方添加（例如 support_team -> user:alice, user:bob）。",
                  )}
                </Text>
              </If>

              <Each of={rows()} key={(r) => String(r.rowId)}>
                {(row, idx) => (
                  <View style={{ flexDirection: "row", alignItems: "flex-end", gap: 8 }}>
                    <View style={{ flex: 1, minWidth: 120 }}>
                      <Field label={L("Group", "分组名")}>
                        <Input
                          testID={`actors-group-name-${idx()}`}
                          value={row().name}
                          onChange={(val) =>
                            rows.update((prev) =>
                              prev.map((r) => (r.rowId === row().rowId ? { ...r, name: val } : r)),
                            )
                          }
                        />
                      </Field>
                    </View>
                    <View style={{ flex: 2, minWidth: 180 }}>
                      <Field label={L("Members (comma separated)", "成员（逗号分隔）")}>
                        <Input
                          testID={`actors-group-members-${idx()}`}
                          value={row().membersText}
                          placeholder="user:alice, user:bob"
                          onChange={(val) =>
                            rows.update((prev) =>
                              prev.map((r) =>
                                r.rowId === row().rowId ? { ...r, membersText: val } : r,
                              ),
                            )
                          }
                        />
                      </Field>
                    </View>
                    <IconButton
                      testID={`actors-group-remove-${idx()}`}
                      icon="trash"
                      size="sm"
                      label={L("Remove group", "删除分组")}
                      onPress={() =>
                        rows.update((prev) => prev.filter((r) => r.rowId !== row().rowId))
                      }
                    />
                  </View>
                )}
              </Each>

              <View style={{ flexDirection: "row", alignItems: "flex-end", gap: 8 }}>
                <View style={{ flex: 1, minWidth: 120 }}>
                  <Field label={L("New group", "新增分组")}>
                    <Input
                      testID="actors-new-group-name"
                      value={newGroupName()}
                      placeholder="support_team"
                      onChange={(val) => newGroupName.set(val)}
                    />
                  </Field>
                </View>
                <View style={{ flex: 2, minWidth: 180 }}>
                  <Field label={L("Members", "成员")}>
                    <Input
                      testID="actors-new-group-members"
                      value={newGroupMembers()}
                      placeholder="user:alice, user:bob, webhook:zendesk"
                      onChange={(val) => newGroupMembers.set(val)}
                      onSubmit={handleAddGroup}
                    />
                  </Field>
                </View>
                <Button
                  testID="actors-add-group-btn"
                  size="sm"
                  variant="outline"
                  icon="plus"
                  label={L("Add", "添加")}
                  disabled={!newGroupName().trim()}
                  onPress={handleAddGroup}
                />
              </View>

              <View style={{ flexDirection: "row", justifyContent: "flex-end" }}>
                <Button
                  testID="actors-save-btn"
                  size="sm"
                  variant="primary"
                  icon="save"
                  loading={saving()}
                  label={L("Save Actor Groups", "保存分组配置")}
                  onPress={() => void handleSaveVisual()}
                />
              </View>
            </View>
          </If>

          <If when={Boolean(errorMsg())}>
            <Text testID="actors-save-error" style={{ fontSize: 12.5, color: colors.danger }}>
              {errorMsg()!}
            </Text>
          </If>
        </View>
      </SettingsItem>
    </SettingsGroup>
  );
}
