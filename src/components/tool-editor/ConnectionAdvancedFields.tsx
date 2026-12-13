import { Text, View } from "nsh";
import { L } from "../../lib/i18n";
import type { ConnectionAccess, ConnectionKind } from "../../store/types";
import { alpha, cardEdge, colors, corner, Field, Input, NumberField, Switch, Textarea } from "../../ui";
import {
  DEFAULT_CONN_TIMEOUT_MS,
  DEFAULT_FILES_MAX_BYTES,
  DEFAULT_HTTP_MAX_RESPONSE_BYTES,
  DEFAULT_KNOWLEDGE_CHUNK_MAX_CHARS,
  DEFAULT_KNOWLEDGE_CHUNK_OVERLAP_CHARS,
  DEFAULT_SQL_MAX_ROWS,
  DEFAULT_SQL_STMT_TIMEOUT_MS,
} from "./connectionHelpers";

export function ConnectionAdvancedFields(props: {
  kind: ConnectionKind;
  access: ConnectionAccess;
  timeoutMs: number | null;
  statementTimeoutMs: number | null;
  maxRows: number | null;
  maxResponseBytes: number | null;
  maxFileBytes: number | null;
  headersText: string;
  allowedMethodsText: string;
  includeText: string;
  allowUnapprovedDelete: boolean;
  chunkMaxChars: number | null;
  chunkOverlapChars: number | null;
  onTimeoutMsChange: (v: number | null) => void;
  onStatementTimeoutMsChange: (v: number | null) => void;
  onMaxRowsChange: (v: number | null) => void;
  onMaxResponseBytesChange: (v: number | null) => void;
  onMaxFileBytesChange: (v: number | null) => void;
  onHeadersTextChange: (v: string) => void;
  onAllowedMethodsTextChange: (v: string) => void;
  onIncludeTextChange: (v: string) => void;
  onAllowUnapprovedDeleteChange: (v: boolean) => void;
  onChunkMaxCharsChange: (v: number | null) => void;
  onChunkOverlapCharsChange: (v: number | null) => void;
}) {
  return (
    <View style={{ gap: 12 }}>
      <View style={{ flexDirection: "row", gap: 12, flexWrap: "wrap" }}>
        <Field label={L("Timeout (ms)", "超时时间 (ms)")}>
          <NumberField
            testID="conn-timeout-input"
            allowEmpty
            value={props.timeoutMs}
            min={100}
            step={1000}
            suffix="ms"
            placeholder={String(DEFAULT_CONN_TIMEOUT_MS)}
            onChange={props.onTimeoutMsChange}
          />
        </Field>

        <If when={props.kind === "sql"}>
          <Field label={L("Statement timeout (ms)", "语句超时 (ms)")}>
            <NumberField
              testID="conn-statement-timeout-input"
              allowEmpty
              value={props.statementTimeoutMs}
              min={100}
              step={1000}
              suffix="ms"
              placeholder={String(DEFAULT_SQL_STMT_TIMEOUT_MS)}
              onChange={props.onStatementTimeoutMsChange}
            />
          </Field>
          <Field label={L("Max rows", "最大返回行数")}>
            <NumberField
              testID="conn-max-rows-input"
              allowEmpty
              value={props.maxRows}
              min={1}
              step={50}
              placeholder={String(DEFAULT_SQL_MAX_ROWS)}
              onChange={props.onMaxRowsChange}
            />
          </Field>
        </If>

        <If when={props.kind === "http"}>
          <Field label={L("Max response bytes", "最大响应字节数")}>
            <NumberField
              testID="conn-max-response-bytes-input"
              allowEmpty
              value={props.maxResponseBytes}
              min={1024}
              step={65536}
              placeholder={String(DEFAULT_HTTP_MAX_RESPONSE_BYTES)}
              onChange={props.onMaxResponseBytesChange}
            />
          </Field>
        </If>

        <If when={props.kind === "files"}>
          <Field label={L("Max file bytes", "单文件上限字节数")}>
            <NumberField
              testID="conn-max-file-bytes-input"
              allowEmpty
              value={props.maxFileBytes}
              min={1024}
              step={1048576}
              placeholder={String(DEFAULT_FILES_MAX_BYTES)}
              onChange={props.onMaxFileBytesChange}
            />
          </Field>
        </If>
      </View>

      <If when={props.kind === "http"}>
        <View style={{ gap: 10 }}>
          <Field
            label={L("Headers (Header: Value per line)", "默认请求头（每行 Header: Value）")}
            description={L(
              "Reference workspace secrets as Authorization: Bearer ${TOKEN}.",
              "支持通过 ${TOKEN} 引用工作区密钥。",
            )}
          >
            <Textarea
              testID="conn-headers-input"
              value={props.headersText}
              monospace
              minHeight={64}
              placeholder={"Authorization: Bearer ${API_TOKEN}"}
              onChange={props.onHeadersTextChange}
            />
          </Field>
          <Field
            label={L("Allowed HTTP methods (comma-separated)", "允许的 HTTP 方法（逗号分隔）")}
          >
            <Input
              testID="conn-allowed-methods-input"
              value={props.allowedMethodsText}
              placeholder="GET, HEAD, POST"
              onChange={props.onAllowedMethodsTextChange}
            />
          </Field>
        </View>
      </If>

      <If when={props.kind === "files"}>
        <View style={{ gap: 10 }}>
          <Field label={L("Include globs (one per line)", "包含路径 Glob（每行一条）")}>
            <Textarea
              testID="conn-include-input"
              value={props.includeText}
              monospace
              minHeight={60}
              placeholder={"**/*.csv\n**/*.xlsx\n**/*.md"}
              onChange={props.onIncludeTextChange}
            />
          </Field>
          <If when={props.access === "read_write"}>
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
                  {L("Allow unapproved file deletion", "允许免审批删除文件")}
                </Text>
                <Text style={{ fontSize: 12, color: colors.muted }}>
                  {L(
                    "By default, delete always pauses for human approval even when unapproved writes are enabled.",
                    "默认情况下，即使关闭了写操作审批，delete 仍会暂停等待人工审批。",
                  )}
                </Text>
              </View>
              <Switch
                testID="conn-allow-unapproved-delete-switch"
                checked={props.allowUnapprovedDelete}
                onChange={props.onAllowUnapprovedDeleteChange}
              />
            </View>
          </If>
        </View>
      </If>

      <If when={props.kind === "knowledge"}>
        <View style={{ flexDirection: "row", gap: 12, flexWrap: "wrap" }}>
          <Field
            label={L("Chunk max chars", "分块最大字符数")}
            description={L("Between 200 and 8000 characters.", "取值范围为 200 至 8000 字符。")}
          >
            <NumberField
              testID="conn-kb-chunk-max-chars"
              allowEmpty
              value={props.chunkMaxChars}
              min={200}
              max={8000}
              step={100}
              placeholder={String(DEFAULT_KNOWLEDGE_CHUNK_MAX_CHARS)}
              onChange={props.onChunkMaxCharsChange}
            />
          </Field>
          <Field
            label={L("Chunk overlap chars", "分块重叠字符数")}
            description={L("Overlap between adjacent chunks (< max chars).", "相邻分块的重叠字符数（需小于分块大小）。")}
          >
            <NumberField
              testID="conn-kb-chunk-overlap-chars"
              allowEmpty
              value={props.chunkOverlapChars}
              min={0}
              max={7999}
              step={50}
              placeholder={String(DEFAULT_KNOWLEDGE_CHUNK_OVERLAP_CHARS)}
              onChange={props.onChunkOverlapCharsChange}
            />
          </Field>
        </View>
      </If>
    </View>
  );
}
