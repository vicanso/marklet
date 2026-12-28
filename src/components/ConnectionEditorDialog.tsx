import { effect, Scroll, signal, Text, View } from "nsh";
import { L } from "../lib/i18n";
import { useWorkbenchStore } from "../store/workbenchStore";
import type {
  ConnectionAccess,
  ConnectionConfig,
  ConnectionKind,
  ConnectionTestResult,
  IntrospectedTable,
  SqlAdhocConfig,
  SqlDriver,
} from "../store/types";
import {
  AdvancedSection,
  Badge,
  Button,
  colors,
  corner,
  Field,
  Input,
  ModalDialog,
  mono,
  Segmented,
  tints,
} from "../ui";
import { ConnectionAdvancedFields } from "./tool-editor/ConnectionAdvancedFields";
import { ConnectionKindSpecificFields } from "./tool-editor/ConnectionBasicFields";
import {
  cloneSqlAdhocConfig,
  countConnectionAdvancedConfig,
  DEFAULT_CONN_TIMEOUT_MS,
  DEFAULT_FILES_MAX_BYTES,
  DEFAULT_HTTP_MAX_RESPONSE_BYTES,
  DEFAULT_KNOWLEDGE_CHUNK_MAX_CHARS,
  DEFAULT_KNOWLEDGE_CHUNK_OVERLAP_CHARS,
  DEFAULT_SQL_MAX_ROWS,
  DEFAULT_SQL_STMT_TIMEOUT_MS,
  formatConnectionHeaders,
  type KnowledgeSourceDraft,
  knowledgeSourcesToDrafts,
  validateConnectionDraft,
} from "./tool-editor/connectionHelpers";
import { runSqlSchemaIntrospection } from "./tool-editor/sqlIntrospectHelper";

export function ConnectionEditorDialog(props: {
  open: boolean;
  initial: ConnectionConfig | null;
  onOpenChange: (open: boolean) => void;
}) {
  const store = useWorkbenchStore();
  const kind = signal<ConnectionKind>("http");
  const name = signal("");
  const description = signal("");
  const access = signal<ConnectionAccess>("read");
  const requireApprovalWrites = signal(true);
  const allowUnapprovedDelete = signal(false);

  const baseUrl = signal("");
  const sqlDriver = signal<SqlDriver>("sqlite");
  const sqlUrl = signal("");
  const filesRoot = signal("");
  const knowledgeSources = signal<KnowledgeSourceDraft[]>([
    { path: "./knowledge", includeText: "**/*.md" },
  ]);
  const ingestDir = signal("");
  const embeddingModel = signal<string | null>(null);

  const timeoutMs = signal<number | null>(DEFAULT_CONN_TIMEOUT_MS);
  const statementTimeoutMs = signal<number | null>(DEFAULT_SQL_STMT_TIMEOUT_MS);
  const maxRows = signal<number | null>(DEFAULT_SQL_MAX_ROWS);
  const maxResponseBytes = signal<number | null>(DEFAULT_HTTP_MAX_RESPONSE_BYTES);
  const maxFileBytes = signal<number | null>(DEFAULT_FILES_MAX_BYTES);
  const headersText = signal("");
  const allowedMethodsText = signal("");
  const includeText = signal("");
  const chunkMaxChars = signal<number | null>(DEFAULT_KNOWLEDGE_CHUNK_MAX_CHARS);
  const chunkOverlapChars = signal<number | null>(DEFAULT_KNOWLEDGE_CHUNK_OVERLAP_CHARS);

  const savedOriginalName = signal<string | undefined>(undefined);
  const adhoc = signal<SqlAdhocConfig>({ enabled: false, tables: {} });
  const introspectedTables = signal<IntrospectedTable[]>([]);
  const introspectDialect = signal<string | null>(null);
  const introspecting = signal(false);
  const introspectError = signal<string | null>(null);
  const errorMsg = signal<string | null>(null);
  const saving = signal(false);
  const testing = signal(false);
  const testResult = signal<ConnectionTestResult | null>(null);

  effect(() => {
    if (!props.open) return;
    const init = props.initial;
    errorMsg.set(null);
    testResult.set(null);
    introspectedTables.set([]);
    introspectDialect.set(null);
    introspectError.set(null);
    if (init) {
      savedOriginalName.set(init.name);
      kind.set(init.kind);
      name.set(init.name);
      description.set(init.description ?? "");
      access.set(init.access ?? "read");
      requireApprovalWrites.set(init.require_approval_writes ?? true);
      allowUnapprovedDelete.set(init.allow_unapproved_delete ?? false);
      baseUrl.set(init.base_url ?? "");
      sqlDriver.set(init.driver ?? "sqlite");
      sqlUrl.set(init.url ?? "");
      filesRoot.set(init.root ?? "");
      knowledgeSources.set(knowledgeSourcesToDrafts(init.sources));
      ingestDir.set(init.ingest_dir ?? "");
      embeddingModel.set(init.embedding_model ?? null);
      timeoutMs.set(init.timeout_ms ?? DEFAULT_CONN_TIMEOUT_MS);
      statementTimeoutMs.set(init.statement_timeout_ms ?? DEFAULT_SQL_STMT_TIMEOUT_MS);
      maxRows.set(init.max_rows ?? DEFAULT_SQL_MAX_ROWS);
      maxResponseBytes.set(init.max_response_bytes ?? DEFAULT_HTTP_MAX_RESPONSE_BYTES);
      maxFileBytes.set(init.max_file_bytes ?? DEFAULT_FILES_MAX_BYTES);
      headersText.set(formatConnectionHeaders(init.headers));
      allowedMethodsText.set((init.allowed_methods ?? []).join(", "));
      includeText.set((init.include ?? []).join("\n"));
      chunkMaxChars.set(init.chunk?.max_chars ?? DEFAULT_KNOWLEDGE_CHUNK_MAX_CHARS);
      chunkOverlapChars.set(init.chunk?.overlap_chars ?? DEFAULT_KNOWLEDGE_CHUNK_OVERLAP_CHARS);
      adhoc.set(cloneSqlAdhocConfig(init.adhoc));
    } else {
      savedOriginalName.set(undefined);
      kind.set("http");
      name.set("");
      description.set("");
      access.set("read");
      requireApprovalWrites.set(true);
      allowUnapprovedDelete.set(false);
      baseUrl.set("");
      sqlDriver.set("sqlite");
      sqlUrl.set("");
      filesRoot.set("");
      knowledgeSources.set([{ path: "./knowledge", includeText: "**/*.md" }]);
      ingestDir.set("");
      embeddingModel.set(null);
      timeoutMs.set(DEFAULT_CONN_TIMEOUT_MS);
      statementTimeoutMs.set(DEFAULT_SQL_STMT_TIMEOUT_MS);
      maxRows.set(DEFAULT_SQL_MAX_ROWS);
      maxResponseBytes.set(DEFAULT_HTTP_MAX_RESPONSE_BYTES);
      maxFileBytes.set(DEFAULT_FILES_MAX_BYTES);
      headersText.set("");
      allowedMethodsText.set("");
      includeText.set("");
      chunkMaxChars.set(DEFAULT_KNOWLEDGE_CHUNK_MAX_CHARS);
      chunkOverlapChars.set(DEFAULT_KNOWLEDGE_CHUNK_OVERLAP_CHARS);
      adhoc.set({ enabled: false, tables: {} });
    }
  });

  const validateCurrentDraft = () =>
    validateConnectionDraft({
      kind: kind(),
      name: name(),
      description: description(),
      access: access(),
      requireApprovalWrites: requireApprovalWrites(),
      allowUnapprovedDelete: allowUnapprovedDelete(),
      baseUrl: baseUrl(),
      sqlDriver: sqlDriver(),
      sqlUrl: sqlUrl(),
      filesRoot: filesRoot(),
      timeoutMs: timeoutMs(),
      statementTimeoutMs: statementTimeoutMs(),
      maxRows: maxRows(),
      maxResponseBytes: maxResponseBytes(),
      maxFileBytes: maxFileBytes(),
      headersText: headersText(),
      allowedMethodsText: allowedMethodsText(),
      includeText: includeText(),
      adhoc: kind() === "sql" ? adhoc() : undefined,
      knowledgeSources: knowledgeSources(),
      ingestDir: ingestDir(),
      embeddingModel: embeddingModel(),
      chunkMaxChars: chunkMaxChars(),
      chunkOverlapChars: chunkOverlapChars(),
    });

  const handleSave = async () => {
    if (saving()) return;
    errorMsg.set(null);
    const { payload, error } = validateCurrentDraft();
    if (!payload) {
      errorMsg.set(error ?? L("Invalid connection configuration.", "连接配置无效。"));
      return;
    }
    saving.set(true);
    try {
      await store.catalog.upsertConnection(payload, savedOriginalName());
      savedOriginalName.set(payload.name);
      props.onOpenChange(false);
    } catch (err) {
      errorMsg.set(err instanceof Error ? err.message : String(err));
    } finally {
      saving.set(false);
    }
  };

  const handleTest = async () => {
    if (testing() || saving()) return;
    errorMsg.set(null);
    testResult.set(null);
    const { payload, error } = validateCurrentDraft();
    if (!payload) {
      errorMsg.set(error ?? L("Fix required fields before testing.", "请先完善必填项再测试连接。"));
      return;
    }
    testing.set(true);
    try {
      await store.catalog.upsertConnection(payload, savedOriginalName());
      savedOriginalName.set(payload.name);
      const res = await store.catalog.testWorkspaceConnection(payload.name);
      testResult.set(res);
    } catch (err) {
      testResult.set({
        ok: false,
        connection: payload.name,
        message: err instanceof Error ? err.message : String(err),
      });
    } finally {
      testing.set(false);
    }
  };

  const handleIntrospect = async () => {
    if (introspecting() || saving() || testing()) return;
    errorMsg.set(null);
    introspectError.set(null);
    introspecting.set(true);
    try {
      const init = props.initial;
      const res = await runSqlSchemaIntrospection(store, {
        name: name(),
        description: description(),
        access: access(),
        requireApprovalWrites: requireApprovalWrites(),
        sqlDriver: sqlDriver(),
        sqlUrl: sqlUrl(),
        timeoutMs: timeoutMs(),
        statementTimeoutMs: statementTimeoutMs(),
        maxRows: maxRows(),
        maxResponseBytes: maxResponseBytes(),
        maxFileBytes: maxFileBytes(),
        savedOriginalName: savedOriginalName(),
        initialKind: init?.kind,
        initialDriver: init?.driver,
        initialUrl: init?.url,
        initialAdhoc: init?.adhoc ?? undefined,
        onSavedName: (savedName) => savedOriginalName.set(savedName),
      });
      introspectedTables.set(res.tables ?? []);
      introspectDialect.set(res.dialect ?? null);
    } catch (err) {
      introspectError.set(err instanceof Error ? err.message : String(err));
    } finally {
      introspecting.set(false);
    }
  };

  const advancedCount = () =>
    countConnectionAdvancedConfig({
      kind: kind(),
      timeoutMs: timeoutMs(),
      statementTimeoutMs: statementTimeoutMs(),
      maxRows: maxRows(),
      maxResponseBytes: maxResponseBytes(),
      maxFileBytes: maxFileBytes(),
      headersText: headersText(),
      allowedMethodsText: allowedMethodsText(),
      includeText: includeText(),
      allowUnapprovedDelete: allowUnapprovedDelete(),
      chunkMaxChars: chunkMaxChars(),
      chunkOverlapChars: chunkOverlapChars(),
    });

  return (
    <ModalDialog
      open={props.open}
      testID="conn-editor-dialog"
      width={620}
      title={
        props.initial
          ? L(`Edit Connection: ${props.initial.name}`, `编辑连接：${props.initial.name}`)
          : L("New Connection", "新建连接")
      }
      description={L(
        "Declare an HTTP, SQL, Files, or Knowledge Base connection in config/connections.yaml for workflows and TS tools.",
        "在 config/connections.yaml 中声明 HTTP、SQL、文件或知识库连接，供工作流与 TypeScript 工具调用。",
      )}
      onOpenChange={(open) => props.onOpenChange(open)}
    >
      <View style={{ gap: 14 }}>
        <Segmented
          size="small"
          value={kind()}
          options={[
            { value: "http", label: "HTTP", testID: "conn-kind-http" },
            { value: "sql", label: "SQL", testID: "conn-kind-sql" },
            { value: "files", label: L("Files", "文件"), testID: "conn-kind-files" },
            { value: "knowledge", label: L("Knowledge", "知识库"), testID: "conn-kind-knowledge" },
          ]}
          onChange={(v) => kind.set(v as ConnectionKind)}
        />

        <Scroll style={{ maxHeight: 470 }}>
          <View style={{ gap: 12, paddingRight: 4 }}>
            <View style={{ flexDirection: "row", gap: 10 }}>
              <View style={{ flex: 1 }}>
                <Field
                  label={L("Connection Name", "连接名称")}
                  description={L("Lowercase letters, digits, underscores.", "小写字母开头，支持数字与下划线。")}
                  required
                >
                  <Input
                    testID="conn-name-input"
                    value={name()}
                    placeholder="orders_db"
                    onChange={(v) => name.set(v)}
                  />
                </Field>
              </View>
              <View style={{ flex: 1 }}>
                <Field label={L("Access Mode", "访问权限")}>
                  <Segmented
                    size="small"
                    fill
                    value={access()}
                    options={[
                      { value: "read", label: L("Read-only", "只读"), testID: "conn-access-read" },
                      {
                        value: "read_write",
                        label: L("Read & Write", "读写"),
                        testID: "conn-access-read_write",
                      },
                    ]}
                    onChange={(v) => access.set(v as ConnectionAccess)}
                  />
                </Field>
              </View>
            </View>

            <Field label={L("Description", "说明")}>
              <Input
                testID="conn-desc-input"
                value={description()}
                placeholder={L(
                  "What external system or dataset this connection exposes",
                  "简要说明该连接对应的外部系统或数据集用途",
                )}
                onChange={(v) => description.set(v)}
              />
            </Field>

            <ConnectionKindSpecificFields
              kind={kind()}
              access={access()}
              baseUrl={baseUrl()}
              sqlDriver={sqlDriver()}
              sqlUrl={sqlUrl()}
              filesRoot={filesRoot()}
              requireApprovalWrites={requireApprovalWrites()}
              adhoc={adhoc()}
              introspectedTables={introspectedTables()}
              introspectDialect={introspectDialect()}
              introspecting={introspecting()}
              introspectError={introspectError()}
              knowledgeSources={knowledgeSources()}
              ingestDir={ingestDir()}
              embeddingModel={embeddingModel()}
              onBaseUrlChange={(v) => baseUrl.set(v)}
              onSqlDriverChange={(v) => sqlDriver.set(v)}
              onSqlUrlChange={(v) => sqlUrl.set(v)}
              onFilesRootChange={(v) => filesRoot.set(v)}
              onRequireApprovalWritesChange={(v) => requireApprovalWrites.set(v)}
              onAdhocChange={(next) => adhoc.set(next)}
              onIntrospect={handleIntrospect}
              onKnowledgeSourcesChange={(next) => knowledgeSources.set(next)}
              onIngestDirChange={(v) => ingestDir.set(v)}
              onEmbeddingModelChange={(v) => embeddingModel.set(v)}
            />

            {/* Advanced Tier */}
            <AdvancedSection
              testID="conn-advanced-section"
              configuredCount={advancedCount()}
              resetKey={`${props.open ? 1 : 0}:${props.initial?.name ?? "__new__"}`}
            >
              <ConnectionAdvancedFields
                kind={kind()}
                access={access()}
                timeoutMs={timeoutMs()}
                statementTimeoutMs={statementTimeoutMs()}
                maxRows={maxRows()}
                maxResponseBytes={maxResponseBytes()}
                maxFileBytes={maxFileBytes()}
                headersText={headersText()}
                allowedMethodsText={allowedMethodsText()}
                includeText={includeText()}
                allowUnapprovedDelete={allowUnapprovedDelete()}
                chunkMaxChars={chunkMaxChars()}
                chunkOverlapChars={chunkOverlapChars()}
                onTimeoutMsChange={(v) => timeoutMs.set(v)}
                onStatementTimeoutMsChange={(v) => statementTimeoutMs.set(v)}
                onMaxRowsChange={(v) => maxRows.set(v)}
                onMaxResponseBytesChange={(v) => maxResponseBytes.set(v)}
                onMaxFileBytesChange={(v) => maxFileBytes.set(v)}
                onHeadersTextChange={(v) => headersText.set(v)}
                onAllowedMethodsTextChange={(v) => allowedMethodsText.set(v)}
                onIncludeTextChange={(v) => includeText.set(v)}
                onAllowUnapprovedDeleteChange={(v) => allowUnapprovedDelete.set(v)}
                onChunkMaxCharsChange={(v) => chunkMaxChars.set(v)}
                onChunkOverlapCharsChange={(v) => chunkOverlapChars.set(v)}
              />
            </AdvancedSection>

            <If when={Boolean(testResult())}>
              <View
                testID="conn-test-result"
                style={{
                  gap: 4,
                  padding: 10,
                  borderRadius: corner.field,
                  borderCurve: "continuous",
                  backgroundColor: testResult()!.ok ? tints.up : tints.danger,
                }}
              >
                <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                  <Badge
                    label={testResult()!.ok ? L("Connected", "连接成功") : L("Failed", "连接失败")}
                    variant={testResult()!.ok ? "info" : "danger"}
                  />
                  <If when={testResult()!.latency_ms !== undefined}>
                    <Text style={{ fontFamily: mono, fontSize: 11.5, color: colors.muted }}>
                      {`${testResult()!.latency_ms} ms`}
                    </Text>
                  </If>
                </View>
                <Text style={{ fontSize: 12.5, color: colors.text }}>
                  {testResult()!.message ||
                    (testResult()!.status
                      ? `HTTP ${testResult()!.status}`
                      : testResult()!.driver
                        ? `${testResult()!.driver} ready`
                        : testResult()!.root
                          ? `${testResult()!.root} ready`
                          : L("Connection test completed.", "连接测试完成。"))}
                </Text>
              </View>
            </If>
          </View>
        </Scroll>

        <If when={Boolean(errorMsg())}>
          <Text testID="conn-editor-error" style={{ fontSize: 12.5, color: colors.danger }}>
            {errorMsg()!}
          </Text>
        </If>

        <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
          <Button
            variant="secondary"
            icon="play"
            label={L("Test connection", "测试连接")}
            loading={testing()}
            testID="conn-test-btn"
            onPress={() => void handleTest()}
          />
          <View style={{ flexDirection: "row", gap: 8 }}>
            <Button
              variant="ghost"
              label={L("Cancel", "取消")}
              testID="conn-cancel-btn"
              onPress={() => props.onOpenChange(false)}
            />
            <Button
              variant="primary"
              icon="save"
              label={L("Save Connection", "保存连接")}
              loading={saving()}
              testID="conn-save-btn"
              onPress={() => void handleSave()}
            />
          </View>
        </View>
      </View>
    </ModalDialog>
  );
}
