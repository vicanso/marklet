import { signal, Text, View } from "nsh";
import { L } from "../../lib/i18n";
import type { EditableWorkflowDoc } from "../../lib/workflowSerializer";
import { useWorkbenchStore } from "../../store/workbenchStore";
import type { ConnectionConfig } from "../../store/types";
import {
  alpha,
  Button,
  cardEdge,
  colors,
  corner,
  Field,
  Input,
  tints,
  ToggleChip,
  ToggleChipGroup,
} from "../../ui";

export function workflowUsesAdhocSqlQuery(
  doc: EditableWorkflowDoc,
  connections: readonly ConnectionConfig[] = [],
): boolean {
  const adhocSqlConns = new Set(
    connections
      .filter((c) => c.kind === "sql" && c.adhoc?.enabled)
      .map((c) => c.name),
  );
  const matchesQuery = (ref?: string | null): boolean => {
    const trimmed = ref?.trim() ?? "";
    if (!trimmed) return false;
    if (trimmed.endsWith(".query")) return true;
    if (trimmed.endsWith(".*")) {
      const connName = trimmed.slice(0, -2);
      return adhocSqlConns.has(connName);
    }
    return false;
  };
  return doc.steps.some((s) => {
    if (s.type === "llm") {
      return Array.isArray(s.tools) && s.tools.some((t) => matchesQuery(t));
    }
    if (s.type === "tool") {
      return (
        matchesQuery(s.tool) ||
        Object.values(s.cases ?? {}).some((target) => matchesQuery(target))
      );
    }
    return false;
  });
}

function normalizeEntries(list: string[] | undefined): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const item of list ?? []) {
    const trimmed = item.trim();
    if (!trimmed || seen.has(trimmed)) continue;
    seen.add(trimmed);
    out.push(trimmed);
  }
  return out;
}

export function WorkflowAllowedActorsField(props: {
  doc: EditableWorkflowDoc;
  onUpdateDoc: (updater: (prev: EditableWorkflowDoc) => EditableWorkflowDoc) => void;
}) {
  const store = useWorkbenchStore();
  const draftActor = signal("");

  const activeEntries = () => normalizeEntries(props.doc.allowed_actors);
  const activeSet = () => new Set(activeEntries());

  const quickPickValues = () => {
    const groupEntries = Object.keys(store.catalog.actorGroups())
      .sort()
      .map((name) => `group:${name}`);
    const builtIns = ["*", "system:*", "system:schedule"];
    const seen = new Set<string>();
    const out: string[] = [];
    for (const v of [...groupEntries, ...builtIns]) {
      if (seen.has(v)) continue;
      seen.add(v);
      out.push(v);
    }
    return out;
  };

  const quickPickSet = () => new Set(quickPickValues());
  const customEntries = () => activeEntries().filter((e) => !quickPickSet().has(e));

  const setEntries = (next: string[]) => {
    const cleaned = normalizeEntries(next);
    props.onUpdateDoc((prev) => ({
      ...prev,
      allowed_actors: cleaned.length > 0 ? cleaned : undefined,
    }));
  };

  const toggleEntry = (value: string, pressed: boolean) => {
    const cur = activeEntries();
    if (pressed) {
      setEntries([...cur, value]);
    } else {
      setEntries(cur.filter((item) => item !== value));
    }
  };

  const handleAddDraft = () => {
    const parts = draftActor()
      .split(/[\s,]+/)
      .map((s) => s.trim())
      .filter(Boolean);
    if (parts.length === 0) return;
    setEntries([...activeEntries(), ...parts]);
    draftActor.set("");
  };

  const missingAdhocActors = () =>
    workflowUsesAdhocSqlQuery(props.doc, store.catalog.connections()) && activeEntries().length === 0;

  return (
    <Field
      label={L("Allowed Actors", "允许执行主体 (allowed_actors)")}
      description={L(
        "Required for workflows calling SQL ad-hoc queries (.query). Supports *, group:<name>, system:*, user:<id>, and exact IDs.",
        "调用临时 SQL (.query) 的工作流必须声明至少一项；支持 *、group:<组名>、system:*、user:<id> 与具体主体 ID。",
      )}
    >
      <View
        testID="wf-allowed-actors-editor"
        style={{
          gap: 8,
          padding: 10,
          borderRadius: corner.field,
          borderCurve: "continuous",
          borderWidth: 1,
          borderColor: missingAdhocActors() ? alpha(colors.danger, 0.35) : cardEdge(),
          backgroundColor: missingAdhocActors() ? tints.danger : alpha(colors.text, 0.02),
        }}
      >
        <If when={missingAdhocActors()}>
          <Text testID="wf-allowed-actors-warning" style={{ fontSize: 12, color: colors.danger }}>
            {L(
              "Workflow uses SQL ad-hoc .query tool(s): configure at least one allowed_actors entry.",
              "当前工作流引用了临时 SQL (.query) 工具：请至少配置一项 allowed_actors。",
            )}
          </Text>
        </If>

        <ToggleChipGroup style={{ flexWrap: "wrap", gap: 6 }}>
          <Each of={quickPickValues()} key={(val) => val}>
            {(val) => (
              <ToggleChip
                testID={`wf-allowed-actor-chip-${val() === "*" ? "all" : val().replace(/[^a-zA-Z0-9_-]/g, "_")}`}
                size="xs"
                monospace
                tone="info"
                pressed={activeSet().has(val())}
                label={val()}
                onChange={(pressed) => toggleEntry(val(), pressed)}
              />
            )}
          </Each>
        </ToggleChipGroup>

        <If when={customEntries().length > 0}>
          <ToggleChipGroup style={{ flexWrap: "wrap", gap: 6 }}>
            <Each of={customEntries()} key={(val) => val}>
              {(val) => (
                <ToggleChip
                  testID={`wf-allowed-actor-custom-${val().replace(/[^a-zA-Z0-9_-]/g, "_")}`}
                  size="xs"
                  monospace
                  tone="accent"
                  pressed
                  trailingIcon="close"
                  label={val()}
                  onChange={() => toggleEntry(val(), false)}
                />
              )}
            </Each>
          </ToggleChipGroup>
        </If>

        <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
          <View style={{ flex: 1 }}>
            <Input
              testID="wf-allowed-actors-input"
              value={draftActor()}
              placeholder="user:alice, group:support_team, system:schedule"
              onChange={(v) => draftActor.set(v)}
              onSubmit={handleAddDraft}
            />
          </View>
          <Button
            testID="wf-allowed-actors-add-btn"
            size="sm"
            variant="outline"
            icon="plus"
            label={L("Add", "添加")}
            disabled={!draftActor().trim()}
            onPress={handleAddDraft}
          />
        </View>
      </View>
    </Field>
  );
}
