import { effect, Image, Scroll, signal, Text, untracked, View, type JSX, type ViewStyle } from "nsh";
import { Bar, Grid, Line, Plot, PlotAxis } from "nsh/base/plot";
import { L } from "../../lib/i18n";
import type { PanelUiNode } from "../../store/types";
import {
  Accordion,
  AccordionHeader,
  AccordionItem,
  AccordionPanel,
  AccordionTrigger,
  alpha,
  Badge,
  type BadgeVariant,
  Button,
  type ButtonSize,
  type ButtonVariant,
  Card,
  Checkbox,
  CodeBlock,
  colors,
  DataTable,
  Empty,
  Field,
  Icon,
  IconButton,
  type IconName,
  Indicator,
  type IndicatorStatus,
  Input,
  MarkdownView,
  Meter,
  mono,
  NumberField,
  Segmented,
  SelectField,
  Separator,
  Spinner,
  Switch,
  Textarea,
} from "../../ui";
import { corner, font, space } from "../../ui/tokens";

type InvokeFn = (handlerId: string, value?: unknown) => Promise<void> | void;

const TOKEN_COLORS = colors as unknown as Record<string, string>;

function resolveTokenString(val: unknown): string | undefined {
  if (typeof val !== "string") return undefined;
  if (val.startsWith("$token:")) {
    const key = val.slice("$token:".length);
    if (key === "mono") return mono;
    return TOKEN_COLORS[key] ?? val;
  }
  return val;
}

function resolveStyleValue(val: unknown): unknown {
  if (typeof val === "string") {
    return resolveTokenString(val);
  }
  if (Array.isArray(val)) {
    return val.map((item) => resolveStyleValue(item));
  }
  if (val && typeof val === "object") {
    const out: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(val as Record<string, unknown>)) {
      if (v !== undefined) {
        out[k] = resolveStyleValue(v);
      }
    }
    return out;
  }
  return val;
}

function resolveStyle(raw: unknown): ViewStyle | undefined {
  if (!raw || typeof raw !== "object") return undefined;
  return resolveStyleValue(raw) as ViewStyle;
}

function extractCallbackId(val: unknown): string | null {
  if (val && typeof val === "object" && "__cb" in (val as Record<string, unknown>)) {
    const cb = (val as { __cb?: unknown }).__cb;
    return typeof cb === "string" && cb ? cb : null;
  }
  return null;
}

function callbackFn<T = unknown>(val: unknown, onInvoke: InvokeFn): ((arg: T) => void) | undefined {
  const id = extractCallbackId(val);
  if (!id) return undefined;
  return (arg: T) => onInvoke(id, arg);
}

function zeroArgCallbackFn(val: unknown, onInvoke: InvokeFn): (() => void) | undefined {
  const id = extractCallbackId(val);
  if (!id) return undefined;
  return () => onInvoke(id);
}

function PanelNodeChildren(props: { children: () => PanelUiNode[]; onInvoke: InvokeFn }): JSX.Element {
  return (
    <Each of={props.children()} key={(c) => `${c.kind}:${c.key}`}>
      {(child) => <PanelNodeView node={child} onInvoke={props.onInvoke} />}
    </Each>
  );
}

function StatPanelWidget(props: { node: () => PanelUiNode }): JSX.Element {
  const p = () => props.node().props;
  return (
    <View
      testID={typeof p().testID === "string" ? (p().testID as string) : undefined}
      style={{
        flex: 1,
        minWidth: 110,
        padding: 10,
        gap: 4,
        borderRadius: corner.field,
        borderCurve: "continuous",
        borderWidth: 1,
        borderColor: colors.border,
        backgroundColor: colors.surface,
        ...(resolveStyle(p().style) ?? {}),
      }}
    >
      <Text style={{ fontSize: 11.5, color: colors.muted, numberOfLines: 1 }}>
        {String(p().label ?? "")}
      </Text>
      <Text
        style={{
          fontSize: 18,
          lineHeight: 24,
          letterSpacing: -0.3,
          fontWeight: "600",
          color: colors.text,
          fontVariant: ["tabular-nums"],
          numberOfLines: 1,
        }}
      >
        {String(p().value ?? "—")}
      </Text>
      <If when={Boolean(p().hint ?? p().delta)}>
        <Text style={{ fontSize: 11, color: colors.faint, numberOfLines: 1 }}>
          {String(p().hint ?? p().delta ?? "")}
        </Text>
      </If>
    </View>
  );
}

function KeyValueListWidget(props: { node: () => PanelUiNode }): JSX.Element {
  const p = () => props.node().props;
  const items = () => {
    const raw = p().items;
    return Array.isArray(raw) ? (raw as Array<{ label?: unknown; value?: unknown; mono?: boolean }>) : [];
  };
  return (
    <View style={{ gap: 2, ...(resolveStyle(p().style) ?? {}) }}>
      <Each of={items()} key={(it, i) => `${String(it.label ?? "")}:${i}`}>
        {(it, idx) => (
          <View
            style={{
              flexDirection: "row",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 10,
              paddingVertical: 5,
              borderTopWidth: idx() === 0 ? 0 : 0.5,
              borderTopColor: colors.line,
            }}
          >
            <Text style={{ fontSize: 12, color: colors.muted, flexShrink: 0 }}>
              {String(it().label ?? "")}
            </Text>
            <Text
              style={{
                flex: 1,
                textAlign: "right",
                fontSize: 12.5,
                color: colors.text,
                fontFamily: it().mono ? mono : undefined,
                numberOfLines: 1,
              }}
            >
              {String(it().value ?? "—")}
            </Text>
          </View>
        )}
      </Each>
    </View>
  );
}

const SERIES_PALETTE = () => [
  "#f2495c",
  "#5794f2",
  "#73bf69",
  "#f2cc0c",
  "#ff9830",
  "#b877d9",
  "#14b8a6",
  "#ec4899",
  "#38bdf8",
  "#a3e635",
  "#fb7185",
  "#818cf8",
  "#22c55e",
  "#f59e0b",
  "#06b6d4",
  "#c084fc",
];

function formatLocalPlotTime(ms: number, includeDate: boolean): string {
  const d = new Date(ms);
  const pad = (n: number) => String(n).padStart(2, "0");
  const hm = `${pad(d.getHours())}:${pad(d.getMinutes())}`;
  return includeDate ? `${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${hm}` : hm;
}

function shouldIncludePlotDate(rows: Array<Record<string, unknown>>, timeKey: string): boolean {
  if (!timeKey || rows.length < 2) return false;
  const first = Number(rows[0]?.[timeKey]);
  const last = Number(rows[rows.length - 1]?.[timeKey]);
  if (!Number.isFinite(first) || !Number.isFinite(last)) return false;
  return Math.abs(last - first) > 24 * 3600 * 1000;
}

interface PlotSeriesConfig {
  key: string;
  label: string;
  color: string;
  total?: number;
}

function PanelPlotWidget(props: { node: () => PanelUiNode; kind: "bar" | "line" }): JSX.Element {
  const p = () => props.node().props;
  const hoveredIndex = signal<number | null>(null);
  const data = () => {
    const raw = p().data;
    return Array.isArray(raw) ? (raw as Array<Record<string, unknown>>) : [];
  };
  const xKey = () => String(p().xKey ?? "x");
  const yKey = () => String(p().yKey ?? "y");
  const xTimeKey = () => {
    const raw = p().xTimeKey;
    return typeof raw === "string" ? raw.trim() : "";
  };
  const tooltipTitleKey = () => String(p().tooltipTitleKey ?? xKey());
  const height = () => (typeof p().height === "number" ? (p().height as number) : 140);
  const accent = () => resolveTokenString(p().color) ?? colors.accent;
  const rawSeries = () => {
    const raw = p().series;
    return Array.isArray(raw)
      ? (raw as Array<{ key?: unknown; label?: unknown; color?: unknown; total?: unknown }>)
      : [];
  };
  const hasExplicitSeries = () => rawSeries().length > 0;
  const effectiveSeries = (): PlotSeriesConfig[] => {
    const raw = rawSeries();
    if (raw.length > 0) {
      const palette = SERIES_PALETTE();
      const mapped = raw
        .map((s, idx) => {
          const key = String(s.key ?? "").trim();
          const total =
            typeof s.total === "number" && Number.isFinite(s.total) ? s.total : undefined;
          return {
            key,
            label: String(s.label ?? key),
            color: resolveTokenString(s.color) ?? palette[idx % palette.length],
            total,
          };
        })
        .filter((s) => s.key.length > 0);
      if (mapped.length > 0) return mapped;
    }
    return [{ key: yKey(), label: yKey(), color: accent() }];
  };
  const effectiveType = () =>
    props.node().kind === "Plot" && p().type === "line"
      ? "line"
      : props.node().kind === "Plot" && p().type === "bar"
        ? "bar"
        : props.kind;
  const curve = (): "natural" | "linear" | "stepAfter" => {
    const raw = p().curve;
    if (raw === "natural" || raw === "linear" || raw === "stepAfter") return raw;
    return hasExplicitSeries() ? "linear" : "natural";
  };
  const showDots = () =>
    typeof p().dot === "boolean"
      ? Boolean(p().dot)
      : !hasExplicitSeries() || data().length <= 16;
  const strokeWidth = () =>
    typeof p().strokeWidth === "number" && Number.isFinite(p().strokeWidth)
      ? Math.max(1, p().strokeWidth as number)
      : 2;
  const xTicks = () =>
    typeof p().xTicks === "number" && Number.isFinite(p().xTicks)
      ? Math.max(2, Math.round(p().xTicks as number))
      : 5;
  const showYAxis = () =>
    typeof p().showYAxis === "boolean" ? Boolean(p().showYAxis) : hasExplicitSeries();
  const showLegend = () =>
    typeof p().showLegend === "boolean" ? Boolean(p().showLegend) : hasExplicitSeries();
  const maxY = () => {
    let m = 1;
    const seriesList = effectiveSeries();
    for (const row of data()) {
      for (const s of seriesList) {
        const v = Number(row[s.key] ?? 0);
        if (Number.isFinite(v) && v > m) m = v;
      }
    }
    return m;
  };
  const xTickValues = (): number[] => {
    const len = data().length;
    if (len <= 0) return [];
    if (len === 1) return [0];
    const desired = Math.max(2, Math.min(len, xTicks()));
    const out: number[] = [];
    for (let i = 0; i < desired; i += 1) {
      const idx = Math.round((i * (len - 1)) / (desired - 1));
      if (out.length === 0 || out[out.length - 1] !== idx) {
        out.push(idx);
      }
    }
    return out;
  };
  const hoveredRow = () => {
    const i = hoveredIndex();
    return i !== null ? (data()[i] ?? null) : null;
  };
  const tooltipSeries = (): PlotSeriesConfig[] => {
    const list = effectiveSeries();
    const row = hoveredRow();
    if (!row || list.length <= 6) return list;
    const active = list
      .filter((s) => Number(row[s.key] ?? 0) > 0)
      .sort((a, b) => Number(row[b.key] ?? 0) - Number(row[a.key] ?? 0));
    return active.slice(0, 8);
  };
  const tooltipTitle = () => {
    const row = hoveredRow();
    if (!row) return "";
    const timeKey = xTimeKey();
    if (timeKey) {
      const ms = Number(row[timeKey]);
      if (Number.isFinite(ms)) return formatLocalPlotTime(ms, true);
    }
    return String(row[tooltipTitleKey()] ?? row[xKey()] ?? "");
  };

  return (
    <If
      when={data().length > 0}
      else={
        <Text style={{ fontSize: 12, color: colors.faint }}>
          {L("No chart data", "暂无图表数据")}
        </Text>
      }
    >
      <View style={{ gap: 8 }}>
        <View
          style={{
            paddingTop: 6,
            paddingBottom: 16,
            paddingLeft: showYAxis() ? 32 : 0,
            paddingRight: 4,
          }}
        >
          <Plot
            data={data()}
            xScale={
              effectiveType() === "line"
                ? { type: "linear", domain: [0, Math.max(1, data().length - 1)] }
                : { type: "band", paddingInner: 0.3, paddingOuter: 0.15, maxBandWidth: 32 }
            }
            yScale={{ type: "linear", domain: [0, maxY()] }}
            colorScale={{
              type: "ordinal",
              domain: effectiveSeries().map((s) => s.key),
              range: effectiveSeries().map((s) => s.color),
            }}
            interactive={effectiveType() === "line"}
            crossLineStyle={
              effectiveType() === "line"
                ? { width: 1, backgroundColor: alpha(colors.text, 0.22) }
                : undefined
            }
            onHoverChange={
              effectiveType() === "line"
                ? ({ index }) => hoveredIndex.set(index)
                : undefined
            }
            tooltipPlacement="top"
            tooltipOffset={4}
            tooltipContent={
              effectiveType() === "line" ? (
                <If when={Boolean(hoveredRow())}>
                  <View
                    style={{
                      paddingHorizontal: 8,
                      paddingVertical: 6,
                      gap: 3,
                      borderRadius: corner.badge,
                      borderCurve: "continuous",
                      borderWidth: 1,
                      borderColor: colors.border,
                      backgroundColor: colors.popover,
                      minWidth: 120,
                    }}
                  >
                    <Text
                      style={{
                        fontSize: 11,
                        fontWeight: "600",
                        color: colors.popoverText,
                        fontVariant: ["tabular-nums"],
                      }}
                    >
                      {tooltipTitle()}
                    </Text>
                    <If
                      when={tooltipSeries().length > 0}
                      else={
                        <Text style={{ fontSize: 11, color: colors.muted }}>
                          {L("All 0", "当前时间点均为 0")}
                        </Text>
                      }
                    >
                      <Each of={tooltipSeries()} key={(s) => s.key}>
                        {(s) => (
                          <View
                            style={{
                              flexDirection: "row",
                              alignItems: "center",
                              justifyContent: "space-between",
                              gap: 10,
                            }}
                          >
                            <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
                              <View
                                style={{
                                  width: 6,
                                  height: 6,
                                  borderRadius: 3,
                                  backgroundColor: s().color,
                                }}
                              />
                              <Text style={{ fontSize: 11, color: colors.popoverText }}>
                                {s().label}
                              </Text>
                            </View>
                            <Text
                              style={{
                                fontSize: 11,
                                fontWeight: "600",
                                color: colors.popoverText,
                                fontVariant: ["tabular-nums"],
                              }}
                            >
                              {String(Number(hoveredRow()?.[s().key] ?? 0))}
                            </Text>
                          </View>
                        )}
                      </Each>
                    </If>
                  </View>
                </If>
              ) : undefined
            }
            style={{ height: height() }}
          >
            <Grid ticks={4} style={{ stroke: alpha(colors.text, 0.07), strokeWidth: 1 }} />
            <If when={showYAxis()}>
              <PlotAxis
                placement="left"
                ticks={4}
                format={(val) => (Number.isInteger(val) ? String(val) : val.toFixed(1))}
                labelStyle={{ fontSize: 10.5, color: colors.muted, paddingRight: 6 }}
              />
            </If>
            <If
              when={effectiveType() === "line"}
              else={
                <Bar
                  value={(pt) => Number(pt[yKey()] ?? 0)}
                  color={() => effectiveSeries()[0]?.key ?? yKey()}
                  cornerRadii={3}
                />
              }
            >
              <Each of={effectiveSeries()} key={(s) => s.key}>
                {(s) => (
                  <Line
                    x={(_, idx) => idx}
                    y={(pt) => Number(pt[s().key] ?? 0)}
                    color={() => s().key}
                    curve={curve()}
                    dot={showDots()}
                    dotStyle={{
                      width: 5,
                      height: 5,
                      borderRadius: 3,
                      backgroundColor: s().color,
                    }}
                    hoverDotStyle={{
                      width: 7,
                      height: 7,
                      borderRadius: 4,
                      backgroundColor: s().color,
                      borderWidth: 1.5,
                      borderColor: colors.surface,
                    }}
                    style={{ stroke: s().color, strokeWidth: strokeWidth() }}
                  />
                )}
              </Each>
            </If>
            <PlotAxis
              placement="bottom"
              tickValues={effectiveType() === "line" ? xTickValues() : undefined}
              format={(() => {
                const rows = data();
                const key = xKey();
                const timeKey = xTimeKey();
                const showDate = shouldIncludePlotDate(rows, timeKey);
                return (val: number) => {
                  const row = rows[Math.round(val)];
                  if (!row) return "";
                  if (timeKey) {
                    const ms = Number(row[timeKey]);
                    if (Number.isFinite(ms)) {
                      return formatLocalPlotTime(ms, showDate);
                    }
                  }
                  return String(row[key] ?? "");
                };
              })()}
              labelStyle={{ fontSize: 10.5, color: colors.muted, paddingTop: 4 }}
            />
          </Plot>
        </View>
        <If when={showLegend() && effectiveSeries().length > 0}>
          <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 12, paddingTop: 2 }}>
            <Each of={effectiveSeries()} key={(s) => s.key}>
              {(s) => (
                <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
                  <View
                    style={{
                      width: 12,
                      height: 3,
                      borderRadius: 1.5,
                      backgroundColor: s().color,
                    }}
                  />
                  <Text style={{ fontSize: 11.5, color: colors.text }}>
                    {s().label}
                  </Text>
                  <If when={s().total !== undefined}>
                    <Text
                      style={{
                        fontSize: 11.5,
                        color: colors.muted,
                        fontVariant: ["tabular-nums"],
                      }}
                    >
                      {String(s().total)}
                    </Text>
                  </If>
                </View>
              )}
            </Each>
          </View>
        </If>
      </View>
    </If>
  );
}

function usePanelTextDraft(node: () => PanelUiNode, onInvoke: InvokeFn) {
  const p = () => node().props ?? {};
  const remoteValue = () => String(p().value ?? "");
  const draft = signal(untracked(remoteValue));
  const inFlight = signal(0);

  effect(() => {
    const nextRemote = remoteValue();
    if (inFlight() === 0) {
      draft.set(nextRemote);
    }
  });

  const handleChange = (val: string) => {
    draft.set(val);
    const cbId = extractCallbackId(p().onChange);
    if (!cbId) return;
    inFlight.update((n) => n + 1);
    Promise.resolve(onInvoke(cbId, val)).finally(() => {
      inFlight.update((n) => Math.max(0, n - 1));
    });
  };

  return { p, draft, handleChange };
}

function PanelInputWidget(props: { node: () => PanelUiNode; onInvoke: InvokeFn }): JSX.Element {
  const { p, draft, handleChange } = usePanelTextDraft(props.node, props.onInvoke);
  return (
    <Input
      testID={typeof p().testID === "string" ? (p().testID as string) : undefined}
      value={draft()}
      placeholder={typeof p().placeholder === "string" ? (p().placeholder as string) : undefined}
      masked={Boolean(p().masked)}
      readonly={Boolean(p().readonly)}
      style={resolveStyle(p().style)}
      onChange={handleChange}
      onSubmit={zeroArgCallbackFn(p().onSubmit, props.onInvoke)}
    />
  );
}

function PanelTextareaWidget(props: { node: () => PanelUiNode; onInvoke: InvokeFn }): JSX.Element {
  const { p, draft, handleChange } = usePanelTextDraft(props.node, props.onInvoke);
  return (
    <Textarea
      testID={typeof p().testID === "string" ? (p().testID as string) : undefined}
      value={draft()}
      placeholder={typeof p().placeholder === "string" ? (p().placeholder as string) : undefined}
      monospace={Boolean(p().monospace)}
      minHeight={typeof p().minHeight === "number" ? (p().minHeight as number) : undefined}
      readonly={Boolean(p().readonly)}
      style={resolveStyle(p().style)}
      onChange={handleChange}
    />
  );
}

function PanelNodeView(props: { node: () => PanelUiNode; onInvoke: InvokeFn }): JSX.Element {
  const n = props.node;
  const kind = () => n().kind;
  const p = () => n().props ?? {};
  const testId = () => (typeof p().testID === "string" ? (p().testID as string) : undefined);

  if (kind() === "#text") {
    return <Text>{n().text ?? ""}</Text>;
  }

  switch (kind()) {
    case "View":
      return (
        <View
          testID={testId()}
          class={typeof p().class === "string" ? (p().class as string) : undefined}
          style={resolveStyle(p().style)}
          onPress={zeroArgCallbackFn(p().onPress, props.onInvoke)}
        >
          <PanelNodeChildren children={() => n().children ?? []} onInvoke={props.onInvoke} />
        </View>
      );

    case "Text":
      return (
        <View selectable={Boolean(p().selectable)} style={{ minWidth: 0 }}>
          <Text
            testID={testId()}
            class={typeof p().class === "string" ? (p().class as string) : undefined}
            style={resolveStyle(p().style) as Record<string, unknown> | undefined}
          >
            {(n().children ?? [])
              .map((c) => (c.kind === "#text" ? (c.text ?? "") : ""))
              .join("")}
          </Text>
        </View>
      );

    case "Scroll":
      return (
        <Scroll
          testID={testId()}
          class={typeof p().class === "string" ? (p().class as string) : undefined}
          style={{ flex: 1, minHeight: 0, ...(resolveStyle(p().style) ?? {}) }}
          contentStyle={resolveStyle(p().contentContainerStyle ?? p().contentStyle)}
        >
          <PanelNodeChildren children={() => n().children ?? []} onInvoke={props.onInvoke} />
        </Scroll>
      );

    case "Image":
      return (
        <Image
          testID={testId()}
          src={String(p().src ?? p().source ?? "")}
          style={resolveStyle(p().style)}
        />
      );

    case "Card":
      return (
        <Card
          title={typeof p().title === "string" ? (p().title as string) : undefined}
          flush={Boolean(p().flush)}
          style={resolveStyle(p().style)}
        >
          <PanelNodeChildren children={() => n().children ?? []} onInvoke={props.onInvoke} />
        </Card>
      );

    case "Stat":
      return <StatPanelWidget node={n} />;

    case "Meter":
      return (
        <Meter
          value={Number(p().value ?? 0)}
          tone={(p().tone as "accent" | "info" | "warn" | "danger" | "up" | undefined) ?? "accent"}
          marker={typeof p().marker === "number" ? (p().marker as number) : undefined}
          accessibilityLabel={
            typeof p().accessibilityLabel === "string"
              ? (p().accessibilityLabel as string)
              : undefined
          }
        />
      );

    case "Button":
      return (
        <Button
          testID={testId()}
          label={String(p().label ?? "Action")}
          variant={(p().variant as ButtonVariant | undefined) ?? "secondary"}
          size={(p().size as ButtonSize | undefined) ?? "md"}
          icon={typeof p().icon === "string" ? (p().icon as IconName) : undefined}
          loading={Boolean(p().loading)}
          disabled={Boolean(p().disabled)}
          grow={Boolean(p().grow)}
          onPress={zeroArgCallbackFn(p().onPress, props.onInvoke)}
        />
      );

    case "IconButton":
      return (
        <IconButton
          testID={testId()}
          icon={(p().icon as IconName | undefined) ?? "play"}
          label={String(p().label ?? p().icon ?? "Action")}
          variant={p().variant === "primary" ? "primary" : "ghost"}
          size={(p().size as ButtonSize | undefined) ?? "sm"}
          selected={Boolean(p().selected)}
          disabled={Boolean(p().disabled)}
          onPress={zeroArgCallbackFn(p().onPress, props.onInvoke)}
        />
      );

    case "Badge":
      return (
        <Badge
          testID={testId()}
          label={String(p().label ?? "")}
          variant={(p().variant as BadgeVariant | undefined) ?? "neutral"}
          size={p().size === "sm" ? "sm" : undefined}
        />
      );

    case "Indicator":
      return <Indicator status={(p().status as IndicatorStatus | undefined) ?? "idle"} />;

    case "Field":
      return (
        <Field
          label={String(p().label ?? "")}
          required={Boolean(p().required)}
          description={typeof p().description === "string" ? (p().description as string) : undefined}
          error={typeof p().error === "string" ? (p().error as string) : undefined}
        >
          <PanelNodeChildren children={() => n().children ?? []} onInvoke={props.onInvoke} />
        </Field>
      );

    case "Input":
      return <PanelInputWidget node={n} onInvoke={props.onInvoke} />;

    case "Textarea":
      return <PanelTextareaWidget node={n} onInvoke={props.onInvoke} />;

    case "NumberField":
      return (
        <NumberField
          testID={testId()}
          value={Number(p().value ?? 0)}
          min={typeof p().min === "number" ? (p().min as number) : undefined}
          max={typeof p().max === "number" ? (p().max as number) : undefined}
          step={typeof p().step === "number" ? (p().step as number) : undefined}
          suffix={typeof p().suffix === "string" ? (p().suffix as string) : undefined}
          disabled={Boolean(p().disabled)}
          onChange={callbackFn<number>(p().onChange, props.onInvoke) ?? (() => {})}
        />
      );

    case "SelectField": {
      const items = () => {
        const raw = p().items;
        if (!Array.isArray(raw)) return [];
        return (raw as Array<{ value?: unknown; title?: unknown; label?: unknown }>).map((it) => ({
          value: String(it.value ?? ""),
          title: String(it.title ?? it.label ?? it.value ?? ""),
        }));
      };
      return (
        <SelectField
          testID={testId()}
          value={typeof p().value === "string" ? (p().value as string) : null}
          items={items()}
          placeholder={typeof p().placeholder === "string" ? (p().placeholder as string) : undefined}
          searchable={Boolean(p().searchable)}
          style={resolveStyle(p().style)}
          onChange={callbackFn<string | null>(p().onChange, props.onInvoke) ?? (() => {})}
        />
      );
    }

    case "Segmented":
    case "Tabs": {
      const options = () => {
        const raw = p().options;
        if (!Array.isArray(raw)) return [];
        return (raw as Array<{ value?: unknown; id?: unknown; label?: unknown; testID?: unknown }>).map(
          (o) => ({
            value: String(o.value ?? o.id ?? ""),
            label: String(o.label ?? o.value ?? ""),
            testID: typeof o.testID === "string" ? o.testID : undefined,
          }),
        );
      };
      return (
        <View style={{ gap: 8 }}>
          <Segmented
            value={String(p().value ?? options()[0]?.value ?? "")}
            options={options()}
            size={p().size === "small" ? "small" : "regular"}
            fill={p().fill !== undefined ? Boolean(p().fill) : true}
            onChange={callbackFn<string>(p().onChange, props.onInvoke) ?? (() => {})}
          />
          <If when={(n().children ?? []).length > 0}>
            <PanelNodeChildren children={() => n().children ?? []} onInvoke={props.onInvoke} />
          </If>
        </View>
      );
    }

    case "Switch":
      return (
        <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 10 }}>
          <If when={typeof p().label === "string"}>
            <Text style={{ fontSize: 13, color: colors.text, flex: 1 }}>{String(p().label)}</Text>
          </If>
          <Switch
            testID={testId()}
            checked={Boolean(p().checked)}
            disabled={Boolean(p().disabled)}
            label={typeof p().label === "string" ? (p().label as string) : undefined}
            onChange={callbackFn<boolean>(p().onChange, props.onInvoke) ?? (() => {})}
          />
        </View>
      );

    case "Checkbox":
      return (
        <Checkbox
          testID={testId()}
          checked={Boolean(p().checked)}
          label={typeof p().label === "string" ? (p().label as string) : undefined}
          description={typeof p().description === "string" ? (p().description as string) : undefined}
          disabled={Boolean(p().disabled)}
          onChange={callbackFn<boolean>(p().onChange, props.onInvoke)}
        />
      );

    case "Table":
    case "DataTable": {
      const cols = () => {
        const raw = p().columns;
        if (!Array.isArray(raw)) return [];
        return (
          raw as Array<{
            key?: unknown;
            title?: unknown;
            numeric?: boolean;
            width?: number;
            grow?: number;
            minWidth?: number;
          }>
        ).map((c) => ({
          key: String(c.key ?? ""),
          title: String(c.title ?? c.key ?? ""),
          numeric: Boolean(c.numeric),
          width: typeof c.width === "number" ? c.width : undefined,
          grow: typeof c.grow === "number" ? c.grow : undefined,
          minWidth: typeof c.minWidth === "number" ? c.minWidth : undefined,
        }));
      };
      const rows = () => {
        const raw = p().data;
        return Array.isArray(raw) ? (raw as Array<Record<string, unknown>>) : [];
      };
      const onRowPressCb = callbackFn<{ row: number }>(p().onRowPress, props.onInvoke);
      return (
        <DataTable
          testID={testId()}
          columns={cols()}
          data={rows()}
          height={typeof p().height === "number" ? (p().height as number) : undefined}
          stripe={p().stripe !== false}
          onRowPress={onRowPressCb}
        />
      );
    }

    case "KeyValueList":
      return <KeyValueListWidget node={n} />;

    case "Accordion": {
      const items = () => {
        const raw = p().items;
        return Array.isArray(raw)
          ? (raw as Array<{ key?: unknown; title?: unknown; subtitle?: unknown; content?: unknown }>)
          : [];
      };
      return (
        <Accordion multiple={Boolean(p().multiple)}>
          <Each of={items()} key={(it, i) => String(it.key ?? i)}>
            {(it) => (
              <AccordionItem value={String(it().key ?? it().title ?? "")}>
                <AccordionHeader>
                  <AccordionTrigger
                    title={String(it().title ?? "")}
                    subtitle={typeof it().subtitle === "string" ? (it().subtitle as string) : undefined}
                  />
                </AccordionHeader>
                <AccordionPanel>
                  <Text style={{ fontSize: 12.5, color: colors.text }}>
                    {typeof it().content === "string" ? (it().content as string) : ""}
                  </Text>
                </AccordionPanel>
              </AccordionItem>
            )}
          </Each>
        </Accordion>
      );
    }

    case "TextView":
    case "MarkdownView":
      return <MarkdownView markdown={String(p().markdown ?? "")} />;

    case "CodeBlock":
      return (
        <CodeBlock
          text={String(p().text ?? "")}
          style={resolveStyle(p().style)}
        />
      );

    case "Plot":
    case "BarChart":
      return <PanelPlotWidget node={n} kind="bar" />;

    case "LineChart":
      return <PanelPlotWidget node={n} kind="line" />;

    case "Empty":
      return (
        <Empty
          icon={typeof p().icon === "string" ? (p().icon as IconName) : "panel-right"}
          title={String(p().title ?? L("Nothing here", "暂无内容"))}
          description={typeof p().description === "string" ? (p().description as string) : undefined}
          style={{ paddingVertical: 24, ...(resolveStyle(p().style) ?? {}) }}
        />
      );

    case "Spinner":
      return (
        <Spinner
          size={typeof p().size === "number" ? (p().size as number) : 16}
          tint={resolveTokenString(p().tint) ?? colors.accent}
        />
      );

    case "Separator":
      return (
        <View style={{ paddingVertical: 2 }}>
          <Separator />
        </View>
      );

    case "Icon":
      return (
        <Icon
          name={(p().name as IconName | undefined) ?? "sparkles"}
          size={typeof p().size === "number" ? (p().size as number) : 16}
          tint={resolveTokenString(p().tint) ?? colors.muted}
        />
      );

    default:
      return (
        <View
          style={{
            padding: space.md,
            borderRadius: corner.field,
            borderWidth: 1,
            borderColor: colors.line,
            backgroundColor: colors.inset,
          }}
        >
          <Text style={{ fontSize: font.xs, color: colors.muted }}>
            {`Unsupported panel tag <${kind()}>`}
          </Text>
        </View>
      );
  }
}

/** Renders the host NSH UI tree emitted by a sandboxed Workspace Panel VM, preserving keyed child identity. */
export function PanelNodeRenderer(props: {
  root: () => PanelUiNode | null;
  onInvoke: InvokeFn;
}): JSX.Element {
  return (
    <If
      when={Boolean(props.root())}
      else={
        <View style={{ paddingVertical: 20, alignItems: "center" }}>
          <Spinner size={16} tint={colors.muted} />
        </View>
      }
    >
      <PanelNodeView node={() => props.root()!} onInvoke={props.onInvoke} />
    </If>
  );
}
