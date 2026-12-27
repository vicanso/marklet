import {
  createAnimatedValue,
  type GestureResponderEvent,
  linkedSignal,
  reduceMotion,
  signal,
  Text,
  View,
} from "nsh";
import { ApprovalCard } from "../components/ApprovalCard";
import { L } from "../lib/i18n";
import { getHighContrast, getReduceTransparency } from "../lib/preferences";
import type { ApprovalRequestRecord } from "../store/types";
import {
  Accordion,
  AccordionItem,
  AccordionPanel,
  AccordionTrigger,
  alpha,
  APP_ACTIONS,
  Badge,
  Button,
  Checkbox,
  chromeGlass,
  colors,
  ComboboxField,
  corner,
  Count,
  DataTable,
  type DataTableSort,
  Field,
  follow,
  HoverCard,
  Icon,
  IconButton,
  Indicator,
  Input,
  Kbd,
  LogTerminal,
  menuGlass,
  Popover,
  projectMomentum,
  pushToast,
  rubberband,
  SearchField,
  Section,
  Segmented,
  SelectField,
  SettingsGroup,
  SettingsItem,
  Sheet,
  ShortcutField,
  spring,
  Switch,
  Table,
  TableBody,
  TableCaption,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
  Textarea,
  tints,
  tracking,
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

type MomentumDetentId = "0%" | "50%" | "100%";

const MOMENTUM_PUCK_WIDTH = 56;
const MOMENTUM_TRACK_PAD = 4;
const MOMENTUM_PULL_OVERSHOOT_PT = 120;

interface PointerVelocitySample {
  x: number;
  t: number;
}

function MomentumProjectionSpecimen() {
  const puckX = createAnimatedValue(0);
  const trackSpan = signal(240);
  const activeDetent = signal<MomentumDetentId>("0%");
  const dragging = signal(false);
  const settling = signal(false);
  const lastVelocity = signal(0);
  const projectedX = signal(0);
  const rawOvershoot = signal(0);
  const rubberbandOffset = signal(0);
  const liveOffsetPt = signal(0);

  let currentPuckX = 0;
  let grabStartPageX = 0;
  let grabStartPuckX = 0;
  let springInFlight = false;
  let settleGeneration = 0;
  let samples: PointerVelocitySample[] = [];
  let lastMoveTime = 0;

  const detentRatioOf = (id: MomentumDetentId): number =>
    id === "100%" ? 1 : id === "50%" ? 0.5 : 0;

  const detentsForSpan = (span: number) => [
    { id: "0%" as const, x: 0 },
    { id: "50%" as const, x: Math.round(span * 0.5) },
    { id: "100%" as const, x: span },
  ];

  const applyDragDisplacement = (rawX: number) => {
    const span = trackSpan();
    let nextX = rawX;
    let rawOver = 0;
    let rb = 0;
    if (rawX < 0) {
      rawOver = rawX;
      rb = rubberband(rawX, span);
      nextX = rb;
    } else if (rawX > span) {
      rawOver = rawX - span;
      rb = rubberband(rawX - span, span);
      nextX = span + rb;
    }
    currentPuckX = nextX;
    puckX.set(nextX);
    rawOvershoot.set(Math.round(rawOver));
    rubberbandOffset.set(Math.round(rb));
    liveOffsetPt.set(Math.round(nextX));
  };

  const estimateReleaseVelocity = (endPageX: number, endTimestamp: number): number => {
    if (samples.length === 0) return 0;
    if (endTimestamp - lastMoveTime > 80) return 0;
    const windowStart = endTimestamp - 80;
    let anchor = samples[0]!;
    for (const s of samples) {
      if (s.t >= windowStart) {
        anchor = s;
        break;
      }
      anchor = s;
    }
    const dt = endTimestamp - anchor.t;
    if (dt < 2) return 0;
    const rawVel = ((endPageX - anchor.x) / dt) * 1000;
    return Math.max(-4000, Math.min(4000, rawVel));
  };

  const settleFrom = (fromX: number, velocityPtPerSec: number) => {
    const span = trackSpan();
    const projected = fromX + projectMomentum(velocityPtPerSec);
    const detents = detentsForSpan(span);
    let nearest = detents[0]!;
    let bestDist = Math.abs(projected - nearest.x);
    for (let i = 1; i < detents.length; i += 1) {
      const candidate = detents[i]!;
      const dist = Math.abs(projected - candidate.x);
      if (dist < bestDist) {
        bestDist = dist;
        nearest = candidate;
      }
    }

    settleGeneration += 1;
    const gen = settleGeneration;
    currentPuckX = nearest.x;
    activeDetent.set(nearest.id);
    lastVelocity.set(Math.round(velocityPtPerSec));
    projectedX.set(Math.round(projected));
    rawOvershoot.set(0);
    rubberbandOffset.set(0);

    if (reduceMotion()) {
      springInFlight = false;
      settling.set(false);
      puckX.set(nearest.x);
      liveOffsetPt.set(nearest.x);
      return;
    }

    springInFlight = true;
    settling.set(true);
    liveOffsetPt.set(nearest.x);
    void puckX
      .spring(nearest.x, {
        ...spring.momentum,
        velocity: velocityPtPerSec,
      })
      .then(({ finished }) => {
        if (gen !== settleGeneration) return;
        springInFlight = false;
        if (finished) {
          settling.set(false);
          void puckX.getValue().then((val) => {
            if (gen === settleGeneration && !dragging()) {
              currentPuckX = val;
              liveOffsetPt.set(Math.round(val));
            }
          });
        }
      });
  };

  const recordPointerSample = (e: GestureResponderEvent) => {
    for (const c of e.coalesced ?? []) {
      samples.push({ x: c.pageX, t: c.timestamp });
    }
    samples.push({ x: e.pageX, t: e.timestamp });
    lastMoveTime = e.timestamp;
    const cutoff = e.timestamp - 120;
    while (samples.length > 2 && samples[0]!.t < cutoff) {
      samples.shift();
    }
  };

  const handleResponderGrant = (e: GestureResponderEvent) => {
    settleGeneration += 1;
    const grantGen = settleGeneration;
    dragging.set(true);
    settling.set(false);
    grabStartPageX = e.pageX;
    grabStartPuckX = currentPuckX;
    samples = [{ x: e.pageX, t: e.timestamp }];
    lastMoveTime = e.timestamp;
    if (springInFlight) {
      springInFlight = false;
      void puckX.stop().then(({ value }) => {
        if (grantGen === settleGeneration && dragging()) {
          grabStartPuckX = value;
          currentPuckX = value;
          liveOffsetPt.set(Math.round(value));
        }
      });
    }
    return true;
  };

  const handleResponderMove = (e: GestureResponderEvent) => {
    if (!dragging()) return;
    recordPointerSample(e);
    const vel = estimateReleaseVelocity(e.pageX, e.timestamp);
    lastVelocity.set(Math.round(vel));
    const rawX = grabStartPuckX + (e.pageX - grabStartPageX);
    projectedX.set(Math.round(rawX + projectMomentum(vel)));
    applyDragDisplacement(rawX);
  };

  const handleResponderEnd = (e: GestureResponderEvent) => {
    if (!dragging()) return;
    dragging.set(false);
    if (e.timestamp > lastMoveTime && e.pageX !== samples[samples.length - 1]?.x) {
      samples.push({ x: e.pageX, t: e.timestamp });
      lastMoveTime = e.timestamp;
    }
    const releaseVel = estimateReleaseVelocity(e.pageX, e.timestamp);
    settleFrom(currentPuckX, releaseVel);
  };

  const triggerFlickFromStart = (velocityMultiplier: number) => {
    settleGeneration += 1;
    dragging.set(false);
    springInFlight = false;
    currentPuckX = 0;
    puckX.set(0);
    const vel = Math.round(trackSpan() * velocityMultiplier);
    settleFrom(0, vel);
  };

  const triggerBoundaryPull = (direction: -1 | 1) => {
    settleGeneration += 1;
    dragging.set(false);
    springInFlight = false;
    settling.set(false);
    const span = trackSpan();
    const anchor = direction < 0 ? 0 : span;
    activeDetent.set(direction < 0 ? "0%" : "100%");
    lastVelocity.set(0);
    const rawX = anchor + direction * MOMENTUM_PULL_OVERSHOOT_PT;
    projectedX.set(anchor);
    applyDragDisplacement(rawX);
  };

  const resetToOrigin = () => {
    settleGeneration += 1;
    dragging.set(false);
    springInFlight = false;
    settling.set(false);
    currentPuckX = 0;
    puckX.set(0);
    activeDetent.set("0%");
    lastVelocity.set(0);
    projectedX.set(0);
    rawOvershoot.set(0);
    rubberbandOffset.set(0);
    liveOffsetPt.set(0);
  };

  return (
    <View testID="gallery-momentum" style={{ gap: 12 }}>
      <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8, alignItems: "center" }}>
        <Button
          testID="gallery-momentum-flick-mid"
          size="sm"
          variant="secondary"
          icon="play"
          label={L("Flick → 50%", "轻拂 → 50%")}
          onPress={() => triggerFlickFromStart(1)}
        />
        <Button
          testID="gallery-momentum-flick-end"
          size="sm"
          variant="secondary"
          icon="play"
          label={L("Fast flick → 100%", "快划 → 100%")}
          onPress={() => triggerFlickFromStart(2.1)}
        />
        <Button
          testID="gallery-momentum-pull-left"
          size="sm"
          variant="outline"
          label={L("Pull −120pt", "左拉 −120pt")}
          onPress={() => triggerBoundaryPull(-1)}
        />
        <Button
          testID="gallery-momentum-pull-right"
          size="sm"
          variant="outline"
          label={L("Pull +120pt", "右拉 +120pt")}
          onPress={() => triggerBoundaryPull(1)}
        />
        <Button
          testID="gallery-momentum-release"
          size="sm"
          variant="outline"
          label={L("Release", "松手回弹")}
          onPress={() => settleFrom(currentPuckX, 0)}
        />
        <Button
          testID="gallery-momentum-reset"
          size="sm"
          variant="ghost"
          label={L("Reset 0%", "重置 0%")}
          onPress={resetToOrigin}
        />
      </View>

      {/* Overshoot stage keeps left/right rubber-band compression fully visible without card clipping */}
      <View
        style={{
          paddingHorizontal: 64,
          paddingTop: 10,
          paddingBottom: 8,
          gap: 6,
          borderRadius: corner.field,
          borderCurve: "continuous",
          borderWidth: 1,
          borderColor: colors.line,
          backgroundColor: alpha(colors.text, 0.02),
        }}
      >
        <View
          testID="gallery-momentum-track"
          onLayout={(e) => {
            const nextSpan = Math.max(
              140,
              Math.round(e.bounds.size.width - MOMENTUM_PUCK_WIDTH - MOMENTUM_TRACK_PAD * 2),
            );
            if (nextSpan !== trackSpan()) {
              trackSpan.set(nextSpan);
              if (!dragging() && !springInFlight && rawOvershoot() === 0) {
                const nextX = Math.round(detentRatioOf(activeDetent()) * nextSpan);
                currentPuckX = nextX;
                puckX.set(nextX);
                liveOffsetPt.set(nextX);
              }
            }
          }}
          style={{
            position: "relative",
            height: 38,
            paddingHorizontal: MOMENTUM_TRACK_PAD,
            justifyContent: "center",
            borderRadius: corner.control + 2,
            borderCurve: "continuous",
            backgroundColor: colors.inset,
            borderWidth: 1,
            borderColor: rawOvershoot() !== 0 ? alpha(colors.info, 0.45) : colors.border,
          }}
        >
          {/* Visual snap detent markers at 0%, 50%, 100% */}
          <View
            style={{
              position: "absolute",
              left: MOMENTUM_TRACK_PAD + MOMENTUM_PUCK_WIDTH / 2,
              right: MOMENTUM_TRACK_PAD + MOMENTUM_PUCK_WIDTH / 2,
              top: 0,
              bottom: 0,
              flexDirection: "row",
              alignItems: "center",
              justifyContent: "space-between",
              pointerEvents: "none",
            }}
          >
            {(["0%", "50%", "100%"] as const).map((detent) => (
              <View
                style={{
                  width: 6,
                  height: 6,
                  borderRadius: 3,
                  backgroundColor:
                    activeDetent() === detent ? colors.info : alpha(colors.text, 0.2),
                }}
              />
            ))}
          </View>

          {/* Direct-manipulation draggable / flickable puck */}
          <View
            testID="gallery-momentum-puck"
            role="adjustable"
            accessibilityLabel={L("Momentum puck", "动量滑块")}
            accessibilityValue={{
              min: 0,
              max: 100,
              now: detentRatioOf(activeDetent()) * 100,
              text: activeDetent(),
            }}
            accessibilityActions={[
              { name: "increment", label: L("Next detent", "下一吸附点") },
              { name: "decrement", label: L("Previous detent", "上一吸附点") },
            ]}
            onAccessibilityAction={({ actionName }) => {
              const order: MomentumDetentId[] = ["0%", "50%", "100%"];
              const curIdx = order.indexOf(activeDetent());
              const nextIdx =
                actionName === "increment"
                  ? Math.min(order.length - 1, curIdx + 1)
                  : actionName === "decrement"
                    ? Math.max(0, curIdx - 1)
                    : curIdx;
              if (nextIdx !== curIdx) {
                const targetX = Math.round(detentRatioOf(order[nextIdx]!) * trackSpan());
                settleFrom(targetX, 0);
              }
            }}
            hitSlop={10}
            onStartShouldSetResponder={() => true}
            onMoveShouldSetResponder={() => true}
            onResponderTerminationRequest={() => false}
            onResponderGrant={handleResponderGrant}
            onResponderMove={handleResponderMove}
            onResponderRelease={handleResponderEnd}
            onResponderTerminate={handleResponderEnd}
            style={{
              width: MOMENTUM_PUCK_WIDTH,
              height: 28,
              borderRadius: corner.control,
              borderCurve: "continuous",
              backgroundColor: colors.accentFill,
              flexDirection: "row",
              alignItems: "center",
              justifyContent: "center",
              gap: 4,
              cursor: dragging() ? "grabbing" : "grab",
              transform: [{ translateX: puckX }],
            }}
          >
            <Icon name="grip" size={12} tint={colors.onAccent} />
            <Text
              style={{
                fontSize: 11,
                lineHeight: 14,
                letterSpacing: tracking.count,
                fontWeight: "600",
                color: colors.onAccent,
                fontVariant: ["tabular-nums"],
              }}
            >
              {activeDetent()}
            </Text>
          </View>
        </View>

        <View
          style={{
            flexDirection: "row",
            justifyContent: "space-between",
            paddingHorizontal: MOMENTUM_TRACK_PAD + 14,
          }}
        >
          {(["0%", "50%", "100%"] as const).map((detent) => (
            <Text
              style={{
                fontSize: 11,
                lineHeight: 14,
                letterSpacing: tracking.count,
                fontWeight: activeDetent() === detent ? "600" : "500",
                color: activeDetent() === detent ? colors.info : colors.faint,
                fontVariant: ["tabular-nums"],
              }}
            >
              {detent}
            </Text>
          ))}
        </View>
      </View>

      {/* Live tabular-nums telemetry readout */}
      <View
        testID="gallery-momentum-telemetry"
        style={{
          flexDirection: "row",
          flexWrap: "wrap",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 10,
          paddingHorizontal: 10,
          paddingVertical: 8,
          borderRadius: corner.control,
          borderCurve: "continuous",
          backgroundColor: rawOvershoot() !== 0 ? tints.info : colors.inset,
          borderWidth: 0.5,
          borderColor: colors.line,
        }}
      >
        <View style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", gap: 12 }}>
          <Text
            testID="gallery-momentum-detent"
            style={{
              fontSize: 12,
              letterSpacing: tracking.caption,
              fontWeight: "600",
              color: colors.text,
              fontVariant: ["tabular-nums"],
            }}
          >
            {`${L("Detent", "吸附点")}: ${activeDetent()} (${liveOffsetPt()}pt / ${trackSpan()}pt)`}
          </Text>
          <Text
            testID="gallery-momentum-velocity"
            style={{
              fontSize: 12,
              letterSpacing: tracking.caption,
              color: colors.muted,
              fontVariant: ["tabular-nums"],
            }}
          >
            {`${L("Velocity", "释放速度")}: ${lastVelocity() >= 0 ? "+" : ""}${lastVelocity()} pt/s`}
          </Text>
          <Text
            testID="gallery-momentum-projected"
            style={{
              fontSize: 12,
              letterSpacing: tracking.caption,
              color: colors.muted,
              fontVariant: ["tabular-nums"],
            }}
          >
            {`${L("Projected", "动量投射")}: ${projectedX()}pt`}
          </Text>
          <Text
            testID="gallery-momentum-overshoot"
            style={{
              fontSize: 12,
              letterSpacing: tracking.caption,
              color: rawOvershoot() !== 0 ? colors.info : colors.faint,
              fontVariant: ["tabular-nums"],
            }}
          >
            {`${L("Overshoot", "越界阻尼")}: ${rawOvershoot()}pt → ${rubberbandOffset()}pt`}
          </Text>
        </View>
        <Badge
          testID="gallery-momentum-mode"
          size="sm"
          variant={reduceMotion() ? "neutral" : settling() || rawOvershoot() !== 0 ? "info" : "neutral"}
          label={
            reduceMotion()
              ? L("instant (reduceMotion)", "瞬时定位 (减少动态)")
              : settling()
                ? "spring.momentum · active"
                : "spring.momentum"
          }
        />
      </View>
    </View>
  );
}

export function UiGalleryPage() {
  const inputVal = signal("ORD-2026001");
  const searchVal = signal("");
  const textareaVal = signal('{\n  "order_id": "ORD-2026001"\n}');
  const selectVal = signal<string | null>("after_sale_qa");
  const comboVal = signal("Asia/Shanghai");
  const shortcutVal = signal("mod+shift+k");
  const switchVal = signal(true);
  const segVal = signal<"all" | "waiting" | "running">("all");
  const checkPrimary = signal(true);
  const checkSecondary = signal(false);
  const popoverOpen = signal(false);
  const tableSort = signal<DataTableSort | null>(null);
  const showEmptyTable = signal(false);
  const reducedTransparency = linkedSignal(() => getReduceTransparency());
  const springTarget = signal(false);
  const sheetOpen = signal(false);

  const pressTrack = follow(() => (springTarget() ? 1 : 0), spring.press);
  const controlTrack = follow(() => (springTarget() ? 1 : 0), spring.control);
  const surfaceTrack = follow(() => (springTarget() ? 1 : 0), spring.surface);
  const momentumTrack = follow(() => (springTarget() ? 1 : 0), spring.momentum);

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
            <Kbd action={APP_ACTIONS.commandPalette} fallbackKeystroke="mod+k" />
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
            placeholder={L("Filter tools or items…", "筛选工具或组件…")}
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
          <Field label={L("Combobox (Timezone)", "组合框（时区）")}>
            <ComboboxField
              freeText
              cleanable
              monospace
              testID="gallery-combobox"
              inputTestID="gallery-combobox-input"
              value={comboVal()}
              items={[
                { value: "UTC", title: "UTC" },
                { value: "Asia/Shanghai", title: "Asia/Shanghai" },
                { value: "Asia/Tokyo", title: "Asia/Tokyo" },
                { value: "America/Los_Angeles", title: "America/Los_Angeles" },
              ]}
              onChange={(v) => comboVal.set(v)}
            />
          </Field>
          <Textarea value={textareaVal()} monospace onChange={(val) => textareaVal.set(val)} />
          <Field label={L("Keyboard shortcut", "快捷键录制")} description={L("Click to capture any chord cleanly via ShortcutInput.", "点击即可直接录制组合键（基于 ShortcutInput）。")}>
            <ShortcutField
              testID="gallery-shortcut-field"
              value={shortcutVal()}
              onChange={(v) => shortcutVal.set(v)}
            />
          </Field>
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

      <Section
        title={L("Material tiers", "分级材质")}
        note={L("Canvas / Heavy chrome / Light glass", "画布 / 重半透明栏 / 轻浮层玻璃")}
      >
        <View testID="gallery-materials" style={{ gap: 12 }}>
          <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}>
            <Text style={{ fontSize: 13, letterSpacing: tracking.meta, color: colors.muted }}>
              {L("Preview Reduced Transparency fallback", "预览降低透明度（实色）降级")}
            </Text>
            <Switch
              testID="gallery-reduced-transparency-switch"
              label={L("Reduced transparency", "降低透明度")}
              checked={reducedTransparency()}
              onChange={(v) => reducedTransparency.set(v)}
            />
          </View>
          <View
            style={{
              position: "relative",
              borderRadius: corner.field,
              borderCurve: "continuous",
              borderWidth: 1,
              borderColor: colors.border,
              backgroundColor: colors.inset,
              overflow: "hidden",
              padding: 14,
              gap: 10,
            }}
          >
            <Text
              style={{
                fontSize: 12.5,
                lineHeight: 19,
                letterSpacing: tracking.meta,
                color: colors.muted,
              }}
            >
              {"RUN #4081 · CRM_REFUND · VERIFIED · 842ms · POLICY_CHECK_OK · WORKFLOW_STAGE_2 · "}
              {L(
                "Background content passes beneath translucent chrome without obstructing structure.",
                "正文内容从半透明栏下方经过，材质重量区分布局与浮层层级。",
              )}
            </Text>
            <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 10 }}>
              <View
                style={{
                  flex: 1,
                  minWidth: 150,
                  padding: 12,
                  gap: 4,
                  borderRadius: corner.control,
                  borderCurve: "continuous",
                  borderWidth: 1,
                  borderColor: colors.line,
                  backgroundColor: colors.background,
                }}
              >
                <Text style={{ fontSize: 12, letterSpacing: tracking.caption, fontWeight: "600", color: colors.text }}>
                  {L("Canvas (Opaque)", "实色画布")}
                </Text>
                <Text style={{ fontSize: 12, letterSpacing: tracking.caption, color: colors.muted }}>
                  background
                </Text>
              </View>
              <View
                style={{
                  flex: 1,
                  minWidth: 150,
                  padding: 12,
                  gap: 4,
                  borderRadius: corner.control,
                  borderCurve: "continuous",
                  borderWidth: 1,
                  borderColor: alpha(colors.text, 0.1),
                  ...chromeGlass(colors.sidebar, { opaque: reducedTransparency() }),
                }}
              >
                <Text style={{ fontSize: 12, letterSpacing: tracking.caption, fontWeight: "600", color: colors.text }}>
                  {L("Heavy Chrome", "重半透明结构层")}
                </Text>
                <Text style={{ fontSize: 12, letterSpacing: tracking.caption, color: colors.muted }}>
                  {reducedTransparency() || getReduceTransparency() || getHighContrast()
                    ? L("opaque fallback", "实色降级")
                    : "blur(24px) saturate(180%)"}
                </Text>
              </View>
              <View
                style={{
                  flex: 1,
                  minWidth: 150,
                  padding: 12,
                  gap: 4,
                  ...menuGlass(colors.popover, corner.control, { opaque: reducedTransparency() }),
                }}
              >
                <Text style={{ fontSize: 12, letterSpacing: tracking.caption, fontWeight: "600", color: colors.popoverText }}>
                  {L("Light Glass", "轻浮层玻璃")}
                </Text>
                <Text style={{ fontSize: 12, letterSpacing: tracking.caption, color: colors.muted }}>
                  {reducedTransparency() || getReduceTransparency() || getHighContrast()
                    ? L("opaque + crisp border", "实色 + 清晰描边")
                    : "blur(20px) + specular"}
                </Text>
              </View>
            </View>
          </View>
        </View>
      </Section>

      <Section
        title={L("Optical typography", "光学字距与行高")}
        note="size / leading / tracking"
      >
        <View testID="gallery-typography" style={{ gap: 10 }}>
          {(
            [
              { role: "display", label: L("Run headline", "运行标题"), size: 20, line: 26, track: tracking.display, weight: "600" as const },
              { role: "title", label: L("Page bar & dialog title", "顶栏与弹窗标题"), size: 16, line: 22, track: tracking.title, weight: "600" as const },
              { role: "section", label: L("Section title", "分组标题"), size: 15, line: 21, track: tracking.section, weight: "600" as const },
              { role: "body", label: L("Primary workflow row & prose", "主正文与列表行"), size: 14, line: 21, track: tracking.body, weight: "400" as const },
              { role: "meta", label: L("Secondary description & timestamp", "次级说明与时间"), size: 13, line: 19, track: tracking.meta, weight: "400" as const },
              { role: "caption", label: L("Caption / Badge / Eyebrow", "角标 / 标签 / 栏头"), size: 12, line: 16, track: tracking.caption, weight: "500" as const },
              { role: "count", label: "42 · 99+", size: 11, line: 14, track: tracking.count, weight: "600" as const },
            ] as const
          ).map((spec) => (
            <View
              style={{
                flexDirection: "row",
                alignItems: "center",
                justifyContent: "space-between",
                gap: 12,
                paddingVertical: 4,
              }}
            >
              <Text
                style={{
                  flex: 1,
                  minWidth: 0,
                  numberOfLines: 1,
                  fontSize: spec.size,
                  lineHeight: spec.line,
                  letterSpacing: spec.track,
                  fontWeight: spec.weight,
                  color: colors.text,
                  ...(spec.role === "count" ? { fontVariant: ["tabular-nums"] } : {}),
                }}
              >
                {spec.label}
              </Text>
              <Text style={{ fontSize: 12, letterSpacing: tracking.caption, color: colors.faint, fontVariant: ["tabular-nums"] }}>
                {`${spec.role}: ${spec.size} / ${spec.line} / ${spec.track >= 0 ? "+" : ""}${spec.track}pt`}
              </Text>
            </View>
          ))}
        </View>
      </Section>

      <Section
        title={L("Interruptible springs & sheet", "可打断弹簧与侧拉抽屉")}
        note="damping ratio ζ · response T"
      >
        <View testID="gallery-springs" style={{ gap: 12 }}>
          <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8, alignItems: "center" }}>
            <Button
              testID="gallery-spring-toggle"
              size="sm"
              variant="secondary"
              icon="play"
              label={springTarget() ? L("Retarget ←", "反向重定向 ←") : L("Animate →", "触发弹簧 →")}
              onPress={() => springTarget.update((v) => !v)}
            />
            <Button
              testID="gallery-sheet-trigger"
              size="sm"
              variant="outline"
              label={L("Preview Sheet", "预览玻璃抽屉")}
              onPress={() => sheetOpen.set(true)}
            />
          </View>
          <View style={{ gap: 8 }}>
            {(
              [
                { name: "spring.press (1.0, 0.16s)", track: pressTrack },
                { name: "spring.control (1.0, 0.25s)", track: controlTrack },
                { name: "spring.surface (1.0, 0.35s)", track: surfaceTrack },
                { name: "spring.momentum (0.82, 0.32s)", track: momentumTrack },
              ] as const
            ).map((row) => (
              <View style={{ gap: 4 }}>
                <Text style={{ fontSize: 12, letterSpacing: tracking.caption, color: colors.muted, fontVariant: ["tabular-nums"] }}>
                  {row.name}
                </Text>
                <View
                  style={{
                    height: 28,
                    padding: 3,
                    justifyContent: "center",
                    borderRadius: corner.control,
                    borderCurve: "continuous",
                    backgroundColor: colors.inset,
                    borderWidth: 0.5,
                    borderColor: colors.line,
                  }}
                >
                  <View
                    style={{
                      width: 44,
                      height: 20,
                      borderRadius: corner.icon,
                      borderCurve: "continuous",
                      backgroundColor: colors.accentFill,
                      transform: [
                        {
                          translateX: row.track.interpolate({
                            inputRange: [0, 1],
                            outputRange: [0, 180],
                          }),
                        },
                      ],
                    }}
                  />
                </View>
              </View>
            ))}
          </View>
        </View>
        <Sheet
          testID="gallery-sheet"
          open={sheetOpen()}
          side="right"
          width={380}
          title={L("Glass inspection sheet", "玻璃侧拉检验面板")}
          description={L("Symmetric right-edge enter & exit with dimmed backdrop.", "右侧对称进出路径配压暗背景，可随时按 Escape 关闭。")}
          onOpenChange={(open) => sheetOpen.set(open)}
          footer={
            <View style={{ flexDirection: "row", justifyContent: "flex-end" }}>
              <Button size="sm" variant="primary" label={L("Done", "完成")} onPress={() => sheetOpen.set(false)} />
            </View>
          }
        >
          <Text style={{ fontSize: 14, lineHeight: 21, letterSpacing: tracking.body, color: colors.text }}>
            {L(
              "Floating sheets carry light elevated glass (`menuGlass`) while structural bars stay heavier.",
              "浮层抽屉使用轻浮层玻璃（menuGlass），而侧边栏与顶栏维持较厚结构半透明材质。",
            )}
          </Text>
        </Sheet>
      </Section>

      <Section
        title={L("Service Log Terminal", "服务终端日志")}
        note="LogTerminal · Terminal readOnly · ANSI scrollback"
      >
        <LogTerminal
          testID="gallery-log-terminal"
          lines={[
            "\x1b[32m✓\x1b[0m [daemon] starter-workspace ready (port 8787)",
            "\x1b[36mℹ\x1b[0m [mcp] registered 4 workspace tools",
            "\x1b[33m!\x1b[0m [cache] warming vector index (128 docs)",
          ]}
        />
      </Section>

      <Section
        title={L("Momentum projection & rubber-banding", "动量投射与边界橡皮筋")}
        note="projectMomentum · rubberband · spring.momentum"
      >
        <MomentumProjectionSpecimen />
      </Section>
    </View>
  );
}
