import { Text, View } from "nsh";
import { L } from "../../lib/i18n";
import type {
  ConnectionAccess,
  ConnectionKind,
  IntrospectedTable,
  SqlAdhocConfig,
  SqlDriver,
} from "../../store/types";
import { alpha, cardEdge, colors, corner, Field, Input, Segmented, Switch, tints } from "../../ui";
import type { KnowledgeSourceDraft } from "./connectionHelpers";
import { KnowledgeBasicFields } from "./KnowledgeBasicFields";
import { SqlAdhocSchemaBrowser } from "./SqlAdhocSchemaBrowser";

export function ConnectionKindSpecificFields(props: {
  kind: ConnectionKind;
  access: ConnectionAccess;
  baseUrl: string;
  sqlDriver: SqlDriver;
  sqlUrl: string;
  filesRoot: string;
  requireApprovalWrites: boolean;
  adhoc: SqlAdhocConfig;
  introspectedTables: IntrospectedTable[];
  introspectDialect: string | null;
  introspecting: boolean;
  introspectError: string | null;
  knowledgeSources: KnowledgeSourceDraft[];
  ingestDir: string;
  embeddingModel: string | null;
  onBaseUrlChange: (v: string) => void;
  onSqlDriverChange: (v: SqlDriver) => void;
  onSqlUrlChange: (v: string) => void;
  onFilesRootChange: (v: string) => void;
  onRequireApprovalWritesChange: (v: boolean) => void;
  onAdhocChange: (next: SqlAdhocConfig) => void;
  onIntrospect: () => void;
  onKnowledgeSourcesChange: (next: KnowledgeSourceDraft[]) => void;
  onIngestDirChange: (v: string) => void;
  onEmbeddingModelChange: (v: string | null) => void;
}) {
  return (
    <View style={{ gap: 12 }}>
      <If when={props.kind === "http"}>
        <Field
          label={L("Base URL", "基础地址 (Base URL)")}
          description={L(
            "Prefix prepended to relative HTTP request paths. Use ${SECRET} in headers for auth.",
            "将作为相对路径的前缀拼接；鉴权密钥请配合 ${SECRET} 写在请求头中。",
          )}
          required
        >
          <Input
            testID="conn-base-url-input"
            value={props.baseUrl}
            placeholder="https://api.example.com/v1"
            onChange={props.onBaseUrlChange}
          />
        </Field>
      </If>

      <If when={props.kind === "sql"}>
        <View style={{ gap: 10 }}>
          <Field label={L("SQL Driver", "数据库驱动")}>
            <Segmented
              size="small"
              value={props.sqlDriver}
              options={[
                { value: "sqlite", label: "SQLite", testID: "conn-sql-driver-sqlite" },
                { value: "postgres", label: "Postgres", testID: "conn-sql-driver-postgres" },
                { value: "mysql", label: "MySQL", testID: "conn-sql-driver-mysql" },
              ]}
              onChange={(v) => props.onSqlDriverChange(v as SqlDriver)}
            />
          </Field>
          <Field
            label={L("Database URL / Path", "数据库地址或路径")}
            description={L(
              "SQLite file path (relative to workspace or sqlite://...) or ${DATABASE_URL}.",
              "填写 SQLite 文件路径或 ${DATABASE_URL} 密钥引用，请勿明文填写密码。",
            )}
            required
          >
            <Input
              testID="conn-sql-url-input"
              value={props.sqlUrl}
              placeholder={props.sqlDriver === "sqlite" ? "./data/orders.db" : "${DATABASE_URL}"}
              onChange={props.onSqlUrlChange}
            />
          </Field>

          <View
            style={{
              flexDirection: "row",
              alignItems: "center",
              justifyContent: "space-between",
              padding: 12,
              borderRadius: corner.field,
              borderCurve: "continuous",
              borderWidth: 1,
              borderColor: props.adhoc.enabled ? alpha(colors.accent, 0.4) : cardEdge(),
              backgroundColor: props.adhoc.enabled ? tints.accent : alpha(colors.text, 0.025),
            }}
          >
            <View style={{ flex: 1, paddingRight: 12, gap: 3 }}>
              <Text style={{ fontSize: 13.5, fontWeight: "500", color: colors.text }}>
                {L("Allow ad-hoc SQL", "允许临时 SQL")}
              </Text>
              <Text style={{ fontSize: 12, color: colors.muted }}>
                {L(
                  "Exposes .describe and .query on whitelisted tables/columns (Read-only only). Calling workflows must set allowed_actors.",
                  "仅限只读连接：向 LLM 开放 .describe 与 .query 查询白名单库表；调用工作流必须配置 allowed_actors。",
                )}
              </Text>
              <If when={props.adhoc.enabled && props.access !== "read"}>
                <Text testID="conn-adhoc-readonly-warning" style={{ fontSize: 12, color: colors.danger }}>
                  {L(
                    "Access Mode must be Read-only before saving Ad-hoc SQL.",
                    "保存临时 SQL 前，必须将上方的访问权限设为「只读」。",
                  )}
                </Text>
              </If>
            </View>
            <Switch
              testID="conn-adhoc-enabled-switch"
              checked={props.adhoc.enabled}
              onChange={(checked) =>
                props.onAdhocChange({
                  enabled: checked,
                  tables: props.adhoc.tables ?? {},
                })
              }
            />
          </View>

          <If when={props.adhoc.enabled}>
            <SqlAdhocSchemaBrowser
              adhoc={props.adhoc}
              introspectedTables={props.introspectedTables}
              dialect={props.introspectDialect}
              introspecting={props.introspecting}
              introspectError={props.introspectError}
              onIntrospect={props.onIntrospect}
              onChange={props.onAdhocChange}
            />
          </If>
        </View>
      </If>

      <If when={props.kind === "files"}>
        <Field
          label={L("Root Directory", "根目录路径")}
          description={L(
            "Workspace-relative directory or allowed root for file listing and parsing.",
            "工作区内的相对目录或允许访问的根目录路径。",
          )}
          required
        >
          <Input
            testID="conn-files-root-input"
            value={props.filesRoot}
            placeholder="./data/reports"
            onChange={props.onFilesRootChange}
          />
        </Field>
      </If>

      <If when={props.kind === "knowledge"}>
        <KnowledgeBasicFields
          sources={props.knowledgeSources}
          ingestDir={props.ingestDir}
          embeddingModel={props.embeddingModel}
          onSourcesChange={props.onKnowledgeSourcesChange}
          onIngestDirChange={props.onIngestDirChange}
          onEmbeddingModelChange={props.onEmbeddingModelChange}
        />
      </If>

      <View
        style={{
          flexDirection: "row",
          alignItems: "center",
          justifyContent: "space-between",
          padding: 12,
          borderRadius: corner.field,
          borderCurve: "continuous",
          borderWidth: 1,
          borderColor: cardEdge(),
          backgroundColor: alpha(colors.text, 0.025),
        }}
      >
        <View style={{ flex: 1, paddingRight: 12, gap: 2 }}>
          <Text style={{ fontSize: 13.5, fontWeight: "500", color: colors.text }}>
            {L("Require human approval on writes", "写操作需要人工审批")}
          </Text>
          <Text style={{ fontSize: 12, color: colors.muted }}>
            {L(
              "Recommended safety guard whenever access is set to Read & Write.",
              "当访问权限为「读写」时，强烈建议保持开启以防止误写入。",
            )}
          </Text>
        </View>
        <Switch
          testID="conn-require-approval-writes-switch"
          checked={props.requireApprovalWrites}
          onChange={props.onRequireApprovalWritesChange}
        />
      </View>
    </View>
  );
}
