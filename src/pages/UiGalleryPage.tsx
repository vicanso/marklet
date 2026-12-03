import { signal, Text, View } from "nsh";
import { ApprovalCard } from "../components/ApprovalCard";
import { L } from "../lib/i18n";
import type { ApprovalRequestRecord } from "../store/types";
import {
  Accordion,
  AccordionItem,
  AccordionPanel,
  AccordionTrigger,
  Badge,
  Button,
  Checkbox,
  colors,
  Count,
  DataTable,
  type DataTableSort,
  Field,
  HoverCard,
  IconButton,
  Indicator,
  Input,
  Kbd,
  Popover,
  pushToast,
  SearchField,
  Section,
  Segmented,
  SelectField,
  SettingsGroup,
  SettingsItem,
  Switch,
  Table,
  TableBody,
  TableCaption,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
  Textarea,
  type UiDataTableColumn,
} from "../ui";

const SAMPLE_APPROVAL: ApprovalRequestRecord = {
  approval_id: "apr_demo_1",
  trace_id: "trc_demo_1",
  session_id: "sess_demo_1",
  workspace_id: "starter",
  workflow_name: "after_sale_qa",
  step_id: "handle_refund",
  tool_name: "crm.issue_refund",
  arguments: { order_id: "ORD-2026001", amount_cents: 29900, reason: "7-day quality guarantee" },
  status: "pending",
  created_at: new Date().toISOString(),
  expires_at: new Date(Date.now() + 300_000).toISOString(),
};

interface GalleryMetricRow {
  workflow: string;
  runs: number;
  latency_ms: number;
  status: string;
}

const SAMPLE_TABLE_ROWS: GalleryMetricRow[] = [
  { workflow: "after_sale_qa", runs: 42, latency_ms: 820, status: "healthy" },
  { workflow: "ops_diagnose", runs: 19, latency_ms: 1410, status: "healthy" },
  { workflow: "policy_lookup", runs: 7, latency_ms: 540, status: "queued" },
];

export function UiGalleryPage() {
  const inputVal = signal("ORD-2026001");
  const searchVal = signal("");
  const textareaVal = signal('{\n  "order_id": "ORD-2026001"\n}');
  const selectVal = signal<string | null>("after_sale_qa");
  const switchVal = signal(true);
  const segVal = signal<"all" | "waiting" | "running">("all");
  const checkPrimary = signal(true);
  const checkSecondary = signal(false);
  const popoverOpen = signal(false);
  const tableSort = signal<DataTableSort | null>(null);
  const showEmptyTable = signal(false);

  const selectAllChecked = () => checkPrimary() && checkSecondary();
  const selectAllIndeterminate = () =>
    (checkPrimary() || checkSecondary()) && !(checkPrimary() && checkSecondary());

  const metricColumns = (): UiDataTableColumn[] => [
    { key: "workflow", title: L("Workflow", "工作流"), width: 180, grow: 1, sortable: true },
    { key: "runs", title: L("Runs", "运行数"), width: 90, sortable: true, numeric: true },
    { key: "latency_ms", title: L("Latency (ms)", "耗时 (ms)"), width: 110, sortable: true, numeric: true },
    { key: "status", title: L("Status", "状态"), width: 100 },
  ];

  const sortedRows = (): GalleryMetricRow[] => {
    if (showEmptyTable()) return [];
    const s = tableSort();
    const rows = [...SAMPLE_TABLE_ROWS];
    if (!s) return rows;
    const dir = s.direction === "descending" ? -1 : 1;
    return rows.sort((a, b) => {
      const av = a[s.key as keyof GalleryMetricRow];
      const bv = b[s.key as keyof GalleryMetricRow];
      if (typeof av === "number" && typeof bv === "number") return (av - bv) * dir;
      return String(av).localeCompare(String(bv)) * dir;
    });
  };

  return (
    <View testID="ui-gallery-root" style={{ gap: 24 }}>
      <Section title={L("Buttons", "按钮")} note="primary / secondary / outline / ghost / danger">
        <View style={{ gap: 12 }}>
          <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
            <Button variant="primary" label={L("Primary", "主要")} onPress={() => {}} />
            <Button variant="secondary" label={L("Secondary", "次要")} onPress={() => {}} />
            <Button variant="outline" label={L("Outline", "描边")} onPress={() => {}} />
            <Button variant="ghost" label={L("Ghost", "幽灵")} onPress={() => {}} />
            <Button variant="danger" label={L("Danger", "危险")} onPress={() => {}} />
          </View>
          <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
            <Button variant="primary" size="sm" icon="play" label={L("Run", "运行")} kbd="⌘↵" onPress={() => {}} />
            <Button variant="secondary" size="sm" loading label={L("Loading", "加载中")} onPress={() => {}} />
            <Button variant="secondary" size="sm" disabled label={L("Disabled", "已禁用")} onPress={() => {}} />
            <Button variant="outline" size="sm" checked label={L("Checked", "已选中")} onPress={() => {}} />
          </View>
        </View>
      </Section>

      <Section title={L("Icon buttons", "图标按钮")}>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
          <IconButton icon="plus" label={L("Add", "添加")} size="sm" onPress={() => {}} />
          <IconButton icon="refresh" label={L("Refresh", "刷新")} onPress={() => {}} />
          <IconButton icon="sidebar" label={L("Toggle sidebar", "切换侧栏")} selected onPress={() => {}} />
          <IconButton icon="play" label={L("Send", "发送")} variant="primary" onPress={() => {}} />
        </View>
      </Section>

      <Section title={L("Badges & indicators", "标签与状态指示")}>
        <View style={{ gap: 12 }}>
          <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
            <Badge label="neutral" variant="neutral" />
            <Badge label="accent" variant="accent" />
            <Badge label="info" variant="info" />
            <Badge label="warn" variant="warn" />
            <Badge label="danger" variant="danger" />
            <Count value={3} />
            <Count value={128} variant="neutral" />
            <Kbd keys="⌘K" />
          </View>
          <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 14, alignItems: "center" }}>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
              <Indicator status="online" />
              <Text style={{ fontSize: 12.5, color: colors.muted }}>{L("online", "在线")}</Text>
            </View>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
              <Indicator status="running" />
              <Text style={{ fontSize: 12.5, color: colors.muted }}>{L("running", "运行中")}</Text>
            </View>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
              <Indicator status="waiting" />
              <Text style={{ fontSize: 12.5, color: colors.muted }}>{L("waiting", "等待中")}</Text>
            </View>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
              <Indicator status="done" />
              <Text style={{ fontSize: 12.5, color: colors.muted }}>{L("done", "完成")}</Text>
            </View>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
              <Indicator status="queued" />
              <Text style={{ fontSize: 12.5, color: colors.muted }}>{L("queued", "排队")}</Text>
            </View>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
              <Indicator status="idle" />
              <Text style={{ fontSize: 12.5, color: colors.muted }}>{L("idle", "空闲")}</Text>
            </View>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
              <Indicator status="error" />
              <Text style={{ fontSize: 12.5, color: colors.muted }}>{L("error", "异常")}</Text>
            </View>
          </View>
        </View>
      </Section>

      <Section title={L("Fields", "表单输入")}>
        <View style={{ gap: 12 }}>
          <Field label={L("Order ID", "订单号")} required description={L("Tested against starter fixture", "基于示例数据验证")}>
            <Input value={inputVal()} onChange={(val) => inputVal.set(val)} />
          </Field>
          <SearchField
            value={searchVal()}
            placeholder={L("Filter tools or sessions…", "筛选工具或会话…")}
            onChange={(val) => searchVal.set(val)}
            onSubmit={() => pushToast({ title: L(`Searched: ${searchVal()}`, `已搜索：${searchVal()}`), tone: "info" })}
            onClear={() => searchVal.set("")}
          />
          <SelectField
            value={selectVal()}
            items={[
              { value: "after_sale_qa", title: "after_sale_qa" },
              { value: "ops_diagnose", title: "ops_diagnose" },
            ]}
            onChange={(v) => selectVal.set(v)}
          />
          <Textarea value={textareaVal()} monospace onChange={(val) => textareaVal.set(val)} />
          <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}>
            <Text style={{ fontSize: 13.5, color: colors.text }}>{L("Auto-expand last step", "自动展开最后一步")}</Text>
            <Switch checked={switchVal()} onChange={(v) => switchVal.set(v)} />
          </View>
        </View>
      </Section>

      <Section title={L("Segmented", "分段控制")}>
        <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 12, alignItems: "center" }}>
          <Segmented
            value={segVal()}
            options={[
              { value: "all", label: L("All", "全部"), count: 6 },
              { value: "waiting", label: L("Waiting", "待审批"), count: 1 },
              { value: "running", label: L("Running", "运行中") },
            ]}
            onChange={(v) => segVal.set(v)}
          />
          <Segmented
            size="small"
            value={segVal()}
            options={[
              { value: "all", label: L("All", "全部") },
              { value: "waiting", label: L("Waiting", "待审批") },
              { value: "running", label: L("Running", "运行中") },
            ]}
            onChange={(v) => segVal.set(v)}
          />
        </View>
      </Section>

      <SettingsGroup title={L("Settings group", "设置分组")} hint={L("Grouped items share subtle hairlines.", "同组设置项之间使用柔和的细线分隔。")}>
        <>
          <SettingsItem first>
            <Text style={{ fontSize: 14, color: colors.text }}>{L("First item row", "第一行设置项")}</Text>
          </SettingsItem>
          <SettingsItem>
            <Text style={{ fontSize: 14, color: colors.text }}>{L("Second item row", "第二行设置项")}</Text>
          </SettingsItem>
        </>
      </SettingsGroup>

      <Section title={L("Checkboxes", "复选框")}>
        <View style={{ gap: 10 }}>
          <Checkbox
            testID="gallery-checkbox-all"
            checked={selectAllChecked()}
            indeterminate={selectAllIndeterminate()}
            label={L("Select all columns", "全选字段")}
            onCheckedChange={(next) => {
              checkPrimary.set(next);
              checkSecondary.set(next);
            }}
          />
          <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 16, paddingLeft: 24 }}>
            <Checkbox
              testID="gallery-checkbox-a"
              checked={checkPrimary()}
              label="order_id"
              size="sm"
              onCheckedChange={(v) => checkPrimary.set(v)}
            />
            <Checkbox
              testID="gallery-checkbox-b"
              checked={checkSecondary()}
              label="refund_amount"
              size="sm"
              onCheckedChange={(v) => checkSecondary.set(v)}
            />
            <Checkbox
              testID="gallery-checkbox-disabled"
              checked
              disabled
              label={L("Locked field", "锁定字段")}
              size="sm"
              onCheckedChange={() => {}}
            />
          </View>
        </View>
      </Section>

      <Section title={L("Popover & hover card", "浮层与悬停卡片")}>
        <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 10, alignItems: "center" }}>
          <Popover
            testID="gallery-popover"
            open={popoverOpen()}
            onOpenChange={(open) => popoverOpen.set(open)}
            trigger={
              <Button
                testID="gallery-popover-trigger"
                variant="outline"
                size="sm"
                icon="info"
                label={L("Source details", "来源详情")}
                expanded={popoverOpen()}
                hasPopup
              />
            }
          >
            <View style={{ gap: 6 }}>
              <Text style={{ fontSize: 13.5, fontWeight: "600", color: colors.text }}>
                {L("Source S1 · SQLite", "来源 S1 · SQLite")}
              </Text>
              <Text style={{ fontSize: 12.5, color: colors.muted }}>
                {L(
                  "Read-only query capped at 200 rows. Press Escape to dismiss.",
                  "只读查询上限 200 行，按 Escape 可关闭浮层。",
                )}
              </Text>
              <View style={{ flexDirection: "row", justifyContent: "flex-end", paddingTop: 4 }}>
                <Button
                  testID="gallery-popover-close"
                  size="sm"
                  variant="ghost"
                  label={L("Close", "关闭")}
                  onPress={() => popoverOpen.set(false)}
                />
              </View>
            </View>
          </Popover>

          <HoverCard
            testID="gallery-hovercard"
            openDelay={100}
            closeDelay={100}
            trigger={
              <Button
                testID="gallery-hovercard-trigger"
                variant="ghost"
                size="sm"
                label={L("Hover preview", "悬停预览")}
              />
            }
          >
            <View style={{ gap: 4 }}>
              <Text style={{ fontSize: 13, fontWeight: "600", color: colors.text }}>
                {L("Chunk #3 · 0.94 RRF", "切片 #3 · 0.94 RRF")}
              </Text>
              <Text style={{ fontSize: 12, color: colors.muted }}>
                {L("7-day unconditional return window applies.", "支持七天无理由退货退款政策。")}
              </Text>
            </View>
          </HoverCard>
        </View>
      </Section>

      <Section title={L("Accordion", "折叠面板")}>
        <Accordion testID="gallery-accordion" defaultValue={["acc-sql"]}>
          <AccordionItem value="acc-sql">
            <AccordionTrigger
              testID="gallery-acc-trigger-sql"
              title={L("Allowlisted SQL tables", "允许访问的 SQL 数据表")}
              subtitle={L("2 tables configured", "已配置 2 张表")}
              icon="server"
              badge={<Badge size="sm" variant="neutral" label="read" />}
            />
            <AccordionPanel testID="gallery-acc-panel-sql">
              <Text style={{ fontSize: 13, color: colors.muted }}>
                {L("orders (id, status, amount_cents) · refunds (id, order_id)", "orders (id, status, amount_cents) · refunds (id, order_id)")}
              </Text>
            </AccordionPanel>
          </AccordionItem>
          <AccordionItem value="acc-kb">
            <AccordionTrigger
              testID="gallery-acc-trigger-kb"
              title={L("Knowledge index status", "知识库索引状态")}
              subtitle={L("BM25 + embeddings", "BM25 + 向量混合检索")}
              icon="document"
            />
            <AccordionPanel testID="gallery-acc-panel-kb">
              <Text style={{ fontSize: 13, color: colors.muted }}>
                {L("14 documents · 68 chunks indexed", "已索引 14 篇文档 · 68 个切片")}
              </Text>
            </AccordionPanel>
          </AccordionItem>
        </Accordion>
      </Section>

      <Section title={L("Data table & simple table", "数据表格")}>
        <View style={{ gap: 14 }}>
          <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}>
            <Text style={{ fontSize: 12.5, color: colors.muted }}>
              {L("Sortable virtualized DataTable", "可排序虚拟化 DataTable")}
            </Text>
            <Button
              testID="gallery-datatable-toggle-empty"
              size="sm"
              variant="ghost"
              label={showEmptyTable() ? L("Show rows", "显示数据") : L("Show empty", "预览空状态")}
              onPress={() => showEmptyTable.update((v) => !v)}
            />
          </View>
          <DataTable
            testID="gallery-datatable"
            columns={metricColumns()}
            data={sortedRows()}
            sort={tableSort()}
            onSortChange={({ sort }) => tableSort.set(sort)}
          />
          <Table testID="gallery-simple-table">
            <TableHeader>
              <TableRow first>
                <TableHead label={L("Check", "断言项")} flex={2} />
                <TableHead label={L("Score", "分值")} numeric width={96} />
                <TableHead label={L("Result", "结果")} align="end" width={100} />
              </TableRow>
            </TableHeader>
            <TableBody>
              <TableRow first>
                <TableCell label="citations_include" flex={2} />
                <TableCell label="1.00" numeric width={96} />
                <TableCell align="end" width={100}>
                  <Badge size="sm" variant="info" label={L("Pass", "通过")} />
                </TableCell>
              </TableRow>
              <TableRow striped>
                <TableCell label="sql_result" flex={2} />
                <TableCell label="0.95" numeric width={96} />
                <TableCell align="end" width={100}>
                  <Badge size="sm" variant="info" label={L("Pass", "通过")} />
                </TableCell>
              </TableRow>
            </TableBody>
            <TableCaption label={L("Deterministic eval summary", "确定性评测摘要")} />
          </Table>
        </View>
      </Section>

      <Section title={L("Approval card", "审批卡片")}>
        <ApprovalCard approval={SAMPLE_APPROVAL} />
      </Section>
    </View>
  );
}
