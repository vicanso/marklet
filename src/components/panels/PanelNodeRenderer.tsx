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

function PanelPlotWidget(props: { node: () => PanelUiNode; kind: "bar" | "line" }): JSX.Element {
  const p = () => props.node().props;
  const data = () => {
    const raw = p().data;
    return Array.isArray(raw) ? (raw as Array<Record<string, unknown>>) : [];
  };
  const xKey = () => String(p().xKey ?? "x");
  const yKey = () => String(p().yKey ?? "y");
  const height = () => (typeof p().height === "number" ? (p().height as number) : 140);
  const accent = () => resolveTokenString(p().color) ?? colors.accent;
  const maxY = () => {
    let m = 1;
    for (const row of data()) {
      const v = Number(row[yKey()] ?? 0);
      if (Number.isFinite(v) && v > m) m = v;
    }
    return m;
  };
  const effectiveType = () =>
    props.node().kind === "Plot" && p().type === "line"
      ? "line"
      : props.node().kind === "Plot" && p().type === "bar"
        ? "bar"
        : props.kind;

  return (
    <If
      when={data().length > 0}
      else={
        <Text style={{ fontSize: 12, color: colors.faint }}>
          {L("No chart data", "暂无图表数据")}
        </Text>
      }
    >
      <View style={{ paddingTop: 6, paddingBottom: 16 }}>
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
            domain: ["series"],
            range: [accent()],
          }}
          style={{ height: height() }}
        >
          <Grid ticks={3} style={{ stroke: alpha(colors.text, 0.07), strokeWidth: 1 }} />
          <If
            when={effectiveType() === "line"}
            else={
              <Bar
                value={(pt) => Number(pt[yKey()] ?? 0)}
                color={() => "series"}
                cornerRadii={3}
              />
            }
          >
            <Line
              x={(_, idx) => idx}
              y={(pt) => Number(pt[yKey()] ?? 0)}
              color={() => "series"}
              dot
            />
          </If>
          <PlotAxis
            placement="bottom"
            format={(_, idx) => String(data()[Math.round(idx)]?.[xKey()] ?? "")}
            labelStyle={{ fontSize: 10.5, color: colors.muted, paddingTop: 4 }}
          />
        </Plot>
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
            fill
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
