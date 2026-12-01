import { signal, Text, View } from "nsh";
import { ApprovalCard } from "../components/ApprovalCard";
import { L } from "../lib/i18n";
import type { ApprovalRequestRecord } from "../store/types";
import {
  Badge,
  Button,
  colors,
  Count,
  Field,
  IconButton,
  Indicator,
  Input,
  Kbd,
  pushToast,
  SearchField,
  Section,
  Segmented,
  SelectField,
  SettingsGroup,
  SettingsItem,
  Switch,
  Textarea,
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

export function UiGalleryPage() {
  const inputVal = signal("ORD-2026001");
  const searchVal = signal("");
  const textareaVal = signal('{\n  "order_id": "ORD-2026001"\n}');
  const selectVal = signal<string | null>("after_sale_qa");
  const switchVal = signal(true);
  const segVal = signal<"all" | "waiting" | "running">("all");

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

      <Section title={L("Approval card", "审批卡片")}>
        <ApprovalCard approval={SAMPLE_APPROVAL} />
      </Section>
    </View>
  );
}
