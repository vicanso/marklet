import { Text, View } from "nsh";
import { L } from "../../lib/i18n";
import type { ConnectionConfig } from "../../store/types";
import { colors, Field, Input, SelectField, Textarea } from "../../ui";

const HTTP_METHODS = [
  { value: "GET", title: "GET" },
  { value: "POST", title: "POST" },
  { value: "PUT", title: "PUT" },
  { value: "PATCH", title: "PATCH" },
  { value: "DELETE", title: "DELETE" },
];

export function ToolSqlBasicFields(props: {
  sqlConnection: string | null;
  query: string;
  sqlConnections: ConnectionConfig[];
  onSqlConnectionChange: (val: string | null) => void;
  onQueryChange: (val: string) => void;
}) {
  const connectionOptions = () => {
    const items = props.sqlConnections.map((c) => ({
      value: c.name,
      title: c.description ? `${c.name} · ${c.description}` : `${c.name} (${c.driver ?? "sql"})`,
    }));
    if (
      props.sqlConnection &&
      !items.some((i) => i.value === props.sqlConnection)
    ) {
      items.unshift({ value: props.sqlConnection, title: props.sqlConnection });
    }
    return items;
  };

  return (
    <View style={{ gap: 10 }}>
      <Field
        label={L("SQL Connection", "SQL 连接")}
        description={L(
          "Select a declared SQL connection from config/connections.yaml.",
          "从 config/connections.yaml 中选择已声明的 SQL 数据库连接。",
        )}
        required
      >
        <If
          when={connectionOptions().length > 0}
          else={
            <Text style={{ fontSize: 12, color: colors.warn }}>
              {L(
                "No SQL connections declared yet. Create one in Tools & Connections → Connections first.",
                "当前暂无 SQL 连接，请先在「工具与连接 → 连接」中新建 SQL 连接。",
              )}
            </Text>
          }
        >
          <SelectField
            testID="tool-sql-connection-select"
            value={props.sqlConnection}
            placeholder={L("Select SQL connection…", "选择 SQL 连接…")}
            items={connectionOptions()}
            onChange={(val) => props.onSqlConnectionChange(val)}
          />
        </If>
      </Field>

      <Field
        label={L("Parameterized SQL Query", "参数化 SQL 查询")}
        description={L(
          "Bind named parameters with :param (e.g. WHERE customer_id = :customer_id). Read-only connections reject writes.",
          "使用 :param 绑定命名参数（例如 WHERE customer_id = :customer_id）；只读连接会自动拦截写入语句。",
        )}
        required
      >
        <Textarea
          testID="tool-sql-query-input"
          value={props.query}
          monospace
          minHeight={96}
          placeholder={"SELECT id, status, total\nFROM orders\nWHERE customer_id = :customer_id\nLIMIT 20"}
          onChange={(val) => props.onQueryChange(val)}
        />
      </Field>
    </View>
  );
}

export function ToolHttpBasicFields(props: {
  httpConnection: string | null;
  httpConnections: ConnectionConfig[];
  method: string | null;
  url: string;
  headersText: string;
  bodyText: string;
  onHttpConnectionChange: (val: string | null) => void;
  onMethodChange: (val: string | null) => void;
  onUrlChange: (val: string) => void;
  onHeadersTextChange: (val: string) => void;
  onBodyTextChange: (val: string) => void;
}) {
  const connectionOptions = () => {
    const items = [
      { value: "__none__", title: L("None (direct URL)", "不使用连接（直接填写完整 URL）") },
      ...props.httpConnections.map((c) => ({
        value: c.name,
        title: c.base_url ? `${c.name} · ${c.base_url}` : c.name,
      })),
    ];
    if (
      props.httpConnection &&
      !props.httpConnections.some((c) => c.name === props.httpConnection)
    ) {
      items.push({ value: props.httpConnection, title: props.httpConnection });
    }
    return items;
  };

  return (
    <View style={{ gap: 12 }}>
      <If when={props.httpConnections.length > 0 || Boolean(props.httpConnection)}>
        <Field
          label={L("HTTP Connection (optional)", "HTTP 连接（可选）")}
          description={L(
            "Inherit base_url, default headers, and allowed methods from a workspace HTTP connection.",
            "继承工作区 HTTP 连接的 base_url、默认请求头与方法白名单，可直接在下方填写相对路径。",
          )}
        >
          <SelectField
            testID="tool-http-connection-select"
            value={props.httpConnection || "__none__"}
            items={connectionOptions()}
            onChange={(val) => props.onHttpConnectionChange(val && val !== "__none__" ? val : null)}
          />
        </Field>
      </If>

      <View style={{ flexDirection: "row", gap: 10 }}>
        <View style={{ width: 120 }}>
          <Field label={L("Method", "请求方法")}>
            <SelectField
              testID="tool-http-method-select"
              value={props.method}
              items={HTTP_METHODS}
              onChange={(val) => props.onMethodChange(val)}
            />
          </Field>
        </View>
        <View style={{ flex: 1 }}>
          <Field
            label={
              props.httpConnection
                ? L("Endpoint Path or URL", "请求路径或 URL")
                : L("Endpoint URL", "请求地址 (URL)")
            }
            required
          >
            <Input
              testID="tool-http-url-input"
              value={props.url}
              placeholder={
                props.httpConnection
                  ? "/orders/{{order_id}}"
                  : "https://api.example.com/v1/orders/{{order_id}}"
              }
              onChange={(val) => props.onUrlChange(val)}
            />
          </Field>
        </View>
      </View>

      <Field label={L("Headers (Header: Value per line)", "请求头（每行一条 Header: Value）")}>
        <Textarea
          value={props.headersText}
          monospace
          minHeight={64}
          placeholder="Authorization: Bearer {{secret.API_TOKEN}}"
          onChange={(val) => props.onHeadersTextChange(val)}
        />
      </Field>

      <Field label={L("Request Body JSON (optional)", "请求体 JSON（可选）")}>
        <Textarea
          value={props.bodyText}
          monospace
          minHeight={68}
          placeholder={'{\n  "query": "{{question}}"\n}'}
          onChange={(val) => props.onBodyTextChange(val)}
        />
      </Field>
    </View>
  );
}
